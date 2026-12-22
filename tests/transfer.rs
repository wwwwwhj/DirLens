use dir_lens::storage::{import_original, initialize, resolve_picked_dir, schedule_migration};
use rusqlite::Connection;
use std::{fs, path::PathBuf};

#[test]
#[ignore = "需要两个不同本地卷上的临时空目录"]
fn round_trip_and_failed_import() {
    let empty = |key| {
        let path = PathBuf::from(std::env::var_os(key).unwrap());
        assert!(path.is_absolute() && path.read_dir().unwrap().next().is_none());
        path
    };
    let local = empty("CPUI_TEST_LOCAL");
    let other = empty("CPUI_TEST_OTHER");
    let volume = |path: &PathBuf| {
        path.canonicalize()
            .unwrap()
            .ancestors()
            .last()
            .unwrap()
            .to_owned()
    };
    assert_ne!(volume(&local), volume(&other));
    let config = local.join("测试数据");
    let copy = local.join("导入副本");
    let start = || initialize(config.clone(), &[], true, false).unwrap();
    let initial = start();
    let db = "analysis/inventory.sqlite3";
    let sql = "CREATE TABLE records(value TEXT); INSERT INTO records VALUES('迁移保留');";
    fs::create_dir_all(config.join("analysis")).unwrap();
    fs::write(config.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
    fs::write(other.join("保留.txt"), b"keep").unwrap();
    fs::write(config.join(db), b"broken").unwrap();
    drop(initial);
    assert!(import_original(&config, &copy).is_err());
    assert!(!copy.exists());
    assert_eq!(fs::read(config.join(db)).unwrap(), b"broken");
    fs::write(config.join(db), b"").unwrap();
    Connection::open(config.join(db))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    let initial = start();
    let (target, _) = resolve_picked_dir(&other, &config, &config, 0).unwrap();
    schedule_migration(&config, &config, Some(target.clone()), 0, true).unwrap();
    drop(initial);
    assert!(import_original(&config, &copy).is_err());
    assert!(!copy.exists());
    for path in [&target, &config] {
        let live = start();
        assert!(live.error.is_none(), "{:?}", live.error);
        assert_eq!(&live.data_dir, path);
        let conn = Connection::open(path.join(db)).unwrap();
        let query = |sql| {
            conn.query_row(sql, [], |row| row.get::<_, String>(0))
                .unwrap()
        };
        assert_eq!(query("PRAGMA quick_check"), "ok");
        assert_eq!(query("SELECT value FROM records"), "迁移保留");
        assert_eq!(
            fs::read_to_string(path.join("settings.json")).unwrap(),
            r#"{"theme":"dark"}"#
        );
        drop(conn);
        if path == &target {
            schedule_migration(&config, &target, None, 0, true).unwrap();
        }
    }
    assert_eq!(fs::read(other.join("保留.txt")).unwrap(), b"keep");
    assert!(!target.exists());
    import_original(&config, &copy).unwrap();
    assert!(copy.join(db).is_file());
}
