use crate::{
    model::{Error, Result, now},
    report::local_folder,
    settings::{read_json, write_json},
    software::path_matches,
};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use windows::{
    Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDiskFreeSpaceExW},
    core::PCWSTR,
};

const STORAGE_FILE: &str = "storage.json";
const APP_LOCK_FILE: &str = "app.lock";
const DATA_LOCK_FILE: &str = "data.lock";
const LEGACY_LOCK_FILE: &str = "session.lock";
const DATA_MARKER_FILE: &str = ".dir-lens-data";
const DEFAULT_SUBDIR: &str = "DirLensData";
const FREE_MARGIN_BYTES: u64 = 64 * 1024 * 1024;
static BACKUP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct StorageConfig {
    pub data_dir: Option<String>,
    pub pending_data_dir: Option<String>,
    pub pending_copy: bool,
    pub cleanup_dir: Option<String>,
    pub legacy_checked: bool,
}

pub struct StoragePaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub is_default_data_dir: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub _app_lock: Arc<File>,
    pub _data_lock: Arc<File>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDirProposal {
    pub target_path: String,
    pub current_path: String,
    pub required_bytes: String,
    pub free_bytes: String,
    pub is_default: bool,
}

fn acquire_lock(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    for attempt in 0..25 {
        match OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(path)
        {
            Ok(file) => return Ok(file),
            Err(err)
                if attempt < 24
                    && (err.kind() == ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(32 | 33))) =>
            {
                thread::sleep(Duration::from_millis(120));
            }
            Err(err) => {
                return Err(Error::new(
                    "app_lock",
                    format!("本地目录无法独占，请检查是否已经打开应用 ({err})"),
                ));
            }
        }
    }
    unreachable!("lock loop returns on final attempt")
}

pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    path_matches(left, right, false)
}

fn trim_trailing_separators(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return PathBuf::new();
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() == 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return PathBuf::from(format!("{}:\\", bytes[0] as char));
    }
    if bytes.len() == 2 && bytes[1] == b':' {
        return PathBuf::from(format!("{}:\\", bytes[0] as char));
    }
    let stripped = trimmed.trim_end_matches(['\\', '/']);
    if stripped.len() == 2 && stripped.as_bytes()[1] == b':' {
        PathBuf::from(format!("{stripped}\\"))
    } else {
        PathBuf::from(stripped)
    }
}

fn drive_root(path: &Path) -> Option<[u16; 4]> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    Some([letter as u16, b':' as u16, b'\\' as u16, 0])
}

fn drive_free_bytes(path: &Path) -> Result<u64> {
    let Some(root) = drive_root(path) else {
        return Err(Error::new("storage_path", "请选择带本机盘符的目录"));
    };
    let mut available = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut available), None, None) }
        .map_err(|e| Error::new("storage_path", format!("无法读取目标磁盘可用空间 ({e})")))?;
    Ok(available)
}

fn is_reparse_point(path: &Path) -> Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    Ok(meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
}

fn probe_writable(dir: &Path) -> Result<()> {
    let probe = dir.join(format!(
        ".dir-lens-probe-{}-{}.tmp",
        now(),
        BACKUP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe)
        .map_err(|e| Error::new("storage_path", format!("目标目录不可写 ({e})")))?;
    file.write_all(b"ok")?;
    drop(file);
    let _ = fs::remove_file(probe);
    Ok(())
}

fn is_dir_empty_or_marked(dir: &Path) -> Result<bool> {
    if dir.join(DATA_MARKER_FILE).is_file() {
        return Ok(true);
    }
    Ok(fs::read_dir(dir)?.next().is_none())
}

pub fn validate_target(
    target: &Path,
    config_dir: &Path,
    current_data_dir: &Path,
    required_bytes: u64,
    allow_existing_db: bool,
) -> Result<u64> {
    let target = trim_trailing_separators(target);
    if target.as_os_str().is_empty() || !target.is_absolute() || !local_folder(&target) {
        return Err(Error::new(
            "storage_path",
            "数据目录必须位于本机固定盘或可移动驱动器，不能使用网络位置",
        ));
    }
    if target.parent().is_none() {
        return Err(Error::new(
            "storage_path",
            "不能直接将驱动器根目录作为数据目录",
        ));
    }
    if same_path(&target, current_data_dir) {
        return Err(Error::new("storage_path", "目标目录与当前数据目录相同"));
    }
    let returning_default = same_path(&target, config_dir);
    if !returning_default
        && (path_matches(&target, current_data_dir, true)
            || path_matches(current_data_dir, &target, true)
            || path_matches(&target, config_dir, true)
            || path_matches(config_dir, &target, true))
    {
        return Err(Error::new(
            "storage_path",
            "目标目录不能位于当前数据目录或配置目录之内，也不能包含它们",
        ));
    }
    let mut nearest_existing = None;
    for ancestor in target.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Err(Error::new(
                    "storage_path",
                    "目标路径或其上级目录包含符号链接或联接点，为避免跨盘异常已拒绝",
                ));
            }
            if nearest_existing.is_none() {
                if !meta.is_dir() {
                    return Err(Error::new("storage_path", "目标路径不是有效目录"));
                }
                nearest_existing = Some(ancestor.to_path_buf());
            }
        }
    }
    let existing = nearest_existing
        .ok_or_else(|| Error::new("storage_path", "找不到目标路径所在的上级目录"))?;
    let canonical = fs::canonicalize(&existing)?;
    if !local_folder(&canonical) {
        return Err(Error::new(
            "storage_path",
            "目标目录实际解析到非本机位置，已拒绝",
        ));
    }
    if target.exists() && !returning_default {
        if !target.is_dir() || is_reparse_point(&target)? {
            return Err(Error::new("storage_path", "目标路径不是普通目录"));
        }
        if !is_dir_empty_or_marked(&target)? {
            return Err(Error::new(
                "storage_path",
                "目标目录非空，请选择空文件夹或专用数据目录",
            ));
        }
        if !allow_existing_db && target.join("analysis").join("inventory.sqlite3").exists() {
            return Err(Error::new(
                "storage_path",
                "目标目录已包含快照数据库，请先清空后再迁移",
            ));
        }
    }
    if returning_default
        && !allow_existing_db
        && config_dir
            .join("analysis")
            .join("inventory.sqlite3")
            .exists()
    {
        return Err(Error::new(
            "storage_path",
            "默认目录中仍残留旧数据库文件，请先清理后再迁回",
        ));
    }
    probe_writable(&existing)?;
    let free = drive_free_bytes(&existing)?;
    let needed = required_bytes.saturating_add(FREE_MARGIN_BYTES);
    if free < needed {
        return Err(Error::new(
            "storage_space",
            "目标驱动器可用空间不足（需保留至少 64 MiB 余量）",
        ));
    }
    Ok(free)
}

pub fn resolve_picked_dir(
    picked: &Path,
    config_dir: &Path,
    current_data_dir: &Path,
    required_bytes: u64,
) -> Result<(PathBuf, u64)> {
    let normalized = trim_trailing_separators(picked);
    if normalized.as_os_str().is_empty() || !normalized.is_absolute() {
        return Err(Error::new("storage_path", "请选择有效的本机目录"));
    }
    if same_path(&normalized, config_dir) {
        let free = validate_target(
            &normalized,
            config_dir,
            current_data_dir,
            required_bytes,
            false,
        )?;
        return Ok((normalized, free));
    }
    let resolved = if normalized.parent().is_none()
        || (normalized.is_dir() && !is_dir_empty_or_marked(&normalized)?)
    {
        normalized.join(DEFAULT_SUBDIR)
    } else {
        normalized
    };
    let free = validate_target(
        &resolved,
        config_dir,
        current_data_dir,
        required_bytes,
        false,
    )?;
    Ok((resolved, free))
}

fn load_config(config_dir: &Path) -> Result<(StorageConfig, Option<String>)> {
    let path = config_dir.join(STORAGE_FILE);
    match read_json::<StorageConfig>(&path) {
        Ok(value) => Ok((value.unwrap_or_default(), None)),
        Err(e) if matches!(e.code, "encoding" | "limits") => {
            let backup = config_dir.join(format!(
                "storage.invalid-{}-{}.json",
                now(),
                BACKUP_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::copy(&path, &backup);
            let defaults = StorageConfig {
                legacy_checked: true,
                ..Default::default()
            };
            write_json(&path, &defaults)?;
            Ok((
                defaults,
                Some(format!(
                    "存储配置损坏，已重置为默认设置并备份至 {}",
                    backup.display()
                )),
            ))
        }
        Err(e) => Err(e),
    }
}

pub fn read_pending(config_dir: &Path) -> Option<String> {
    read_json::<StorageConfig>(&config_dir.join(STORAGE_FILE))
        .ok()
        .flatten()
        .and_then(|cfg| cfg.pending_data_dir)
}

fn save_config(config_dir: &Path, config: &StorageConfig) -> Result<()> {
    write_json(&config_dir.join(STORAGE_FILE), config)
}

fn copy_sqlite_database(src_db: &Path, dst_analysis_dir: &Path) -> Result<()> {
    if !src_db.exists() {
        return Ok(());
    }
    {
        let conn = Connection::open(src_db)?;
        let _ = conn.execute_batch("PRAGMA busy_timeout=5000; PRAGMA wal_checkpoint(TRUNCATE);");
    }
    fs::create_dir_all(dst_analysis_dir)?;
    let migrating = dst_analysis_dir.join("inventory.sqlite3.migrating");
    let _ = fs::remove_file(&migrating);
    let result = (|| -> Result<()> {
        {
            let mut src = File::open(src_db)?;
            let mut dst = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&migrating)?;
            std::io::copy(&mut src, &mut dst)?;
            dst.sync_all()?;
        }
        {
            let check = Connection::open_with_flags(&migrating, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let verdict: String = check.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
            if verdict != "ok" {
                return Err(Error::new(
                    "database",
                    format!("迁移后的数据库完整性校验未通过: {verdict}"),
                ));
            }
        }
        for sidecar in ["inventory.sqlite3-wal", "inventory.sqlite3-shm"] {
            let _ = fs::remove_file(dst_analysis_dir.join(sidecar));
        }
        fs::rename(&migrating, dst_analysis_dir.join("inventory.sqlite3"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&migrating);
    }
    result
}

fn remove_dir_retry(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    for attempt in 0..10 {
        match fs::remove_dir_all(path) {
            Ok(()) => return true,
            Err(_) if attempt < 9 => thread::sleep(Duration::from_millis(150)),
            Err(_) => return false,
        }
    }
    !path.exists()
}

fn cleanup_managed_data(dir: &Path, config_dir: &Path) -> bool {
    if !dir.exists() {
        return true;
    }
    let mut ok = true;
    ok &= remove_dir_retry(&dir.join("analysis"));
    ok &= remove_dir_retry(&dir.join("webview"));
    for file in [
        "activity.log",
        "activity.previous.log",
        DATA_LOCK_FILE,
        DATA_MARKER_FILE,
    ] {
        let target = dir.join(file);
        if target.exists() && fs::remove_file(&target).is_err() {
            ok = false;
        }
    }
    if !same_path(dir, config_dir) {
        let _ = fs::remove_dir(dir);
    }
    ok
}

fn write_marker(dir: &Path) -> Result<()> {
    let marker = dir.join(DATA_MARKER_FILE);
    if !marker.exists() {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(marker)?;
        file.write_all(b"dir-lens-data\n")?;
        file.sync_all()?;
    }
    Ok(())
}

fn copy_logs(src_dir: &Path, dst_dir: &Path) {
    for name in ["activity.log", "activity.previous.log"] {
        let src = src_dir.join(name);
        if src.is_file() {
            let _ = fs::copy(src, dst_dir.join(name));
        }
    }
}

fn try_legacy_import(
    config_dir: &Path,
    legacy_dirs: &[PathBuf],
) -> Result<Option<(StorageConfig, String)>> {
    let has_current = config_dir.join("settings.json").exists()
        || config_dir.join("user-rules.json").exists()
        || config_dir
            .join("analysis")
            .join("inventory.sqlite3")
            .exists();
    if has_current {
        return Ok(None);
    }
    let Some(legacy_dir) = legacy_dirs.iter().find(|dir| {
        !same_path(dir, config_dir)
            && (dir.join(STORAGE_FILE).exists()
                || dir.join("settings.json").exists()
                || dir.join("user-rules.json").exists()
                || dir.join("analysis").join("inventory.sqlite3").exists())
    }) else {
        return Ok(None);
    };
    let lock_name =
        if legacy_dir.join(STORAGE_FILE).exists() || legacy_dir.join(APP_LOCK_FILE).exists() {
            APP_LOCK_FILE
        } else {
            LEGACY_LOCK_FILE
        };
    let legacy_lock = legacy_dir.join(lock_name);
    let _guard = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(&legacy_lock)
        .map_err(|_| {
            Error::new(
                "app_lock",
                "检测到旧版应用正在运行，请先关闭旧版后再启动 DirLens 目录镜",
            )
        })?;
    for name in ["settings.json", "user-rules.json"] {
        let src = legacy_dir.join(name);
        if src.is_file() {
            fs::copy(src, config_dir.join(name))?;
        }
    }
    let mut imported_cfg = StorageConfig {
        legacy_checked: true,
        ..Default::default()
    };
    let custom_data_dir = read_json::<StorageConfig>(&legacy_dir.join(STORAGE_FILE))
        .ok()
        .flatten()
        .and_then(|old| old.data_dir)
        .filter(|dir| !same_path(Path::new(dir), legacy_dir));
    if let Some(custom) = custom_data_dir {
        imported_cfg.data_dir = Some(custom);
    } else {
        copy_sqlite_database(
            &legacy_dir.join("analysis").join("inventory.sqlite3"),
            &config_dir.join("analysis"),
        )?;
    }
    Ok(Some((
        imported_cfg,
        format!(
            "已从旧目录 {} 导入配置与数据（原目录已保留，可在确认无误后手动清理）。",
            legacy_dir.display()
        ),
    )))
}

pub fn initialize(
    config_dir: PathBuf,
    legacy_dirs: &[PathBuf],
    acceptance_mode: bool,
    fixture: bool,
) -> Result<StoragePaths> {
    fs::create_dir_all(&config_dir)?;
    let app_lock = Arc::new(acquire_lock(&config_dir.join(APP_LOCK_FILE))?);
    let (mut cfg, mut err_note) = load_config(&config_dir)?;
    let mut notice = None;

    if !acceptance_mode
        && !fixture
        && !cfg.legacy_checked
        && cfg.data_dir.is_none()
        && cfg.pending_data_dir.is_none()
    {
        if let Some((imported, msg)) = try_legacy_import(&config_dir, legacy_dirs)? {
            cfg = imported;
            notice = Some(msg);
        } else {
            cfg.legacy_checked = true;
        }
        save_config(&config_dir, &cfg)?;
    }

    if let Some(old_cleanup) = cfg.cleanup_dir.clone()
        && cleanup_managed_data(Path::new(&old_cleanup), &config_dir)
    {
        cfg.cleanup_dir = None;
        save_config(&config_dir, &cfg)?;
    }

    let mut active_data_lock = None;
    if let Some(pending) = cfg.pending_data_dir.clone() {
        let old_dir = cfg
            .data_dir
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir.clone());
        let target = PathBuf::from(&pending);
        let migrate = || -> Result<File> {
            let old_db = old_dir.join("analysis").join("inventory.sqlite3");
            let req = if cfg.pending_copy {
                fs::metadata(&old_db).map_or(0, |m| m.len())
            } else {
                0
            };
            validate_target(&target, &config_dir, &old_dir, req, !cfg.pending_copy)?;
            let old_lock = if old_dir.exists() {
                Some(acquire_lock(&old_dir.join(DATA_LOCK_FILE))?)
            } else {
                None
            };
            fs::create_dir_all(&target)?;
            let target_lock = acquire_lock(&target.join(DATA_LOCK_FILE))?;
            if !same_path(&target, &config_dir) {
                write_marker(&target)?;
            }
            if cfg.pending_copy {
                copy_sqlite_database(&old_db, &target.join("analysis"))?;
                copy_logs(&old_dir, &target);
            }
            drop(old_lock);
            Ok(target_lock)
        };
        match migrate() {
            Ok(target_lock) => {
                cfg.data_dir = if same_path(&target, &config_dir) {
                    None
                } else {
                    Some(target.to_string_lossy().into_owned())
                };
                cfg.pending_data_dir = None;
                cfg.pending_copy = true;
                let cleaned = cleanup_managed_data(&old_dir, &config_dir);
                cfg.cleanup_dir = (!cleaned).then(|| old_dir.to_string_lossy().into_owned());
                save_config(&config_dir, &cfg)?;
                active_data_lock = Some(target_lock);
                notice = Some(format!("数据目录已迁移至 {}", target.display()));
            }
            Err(err) => {
                if !same_path(&target, &config_dir) {
                    let _ = cleanup_managed_data(&target, &config_dir);
                }
                cfg.pending_data_dir = None;
                cfg.pending_copy = true;
                save_config(&config_dir, &cfg)?;
                err_note = Some(format!("数据目录迁移失败，已保留原目录：{}", err.detail));
            }
        }
    }

    let (data_dir, is_default_data_dir, data_lock) = if let Some(lock) = active_data_lock {
        let dir = cfg
            .data_dir
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir.clone());
        let is_default = same_path(&dir, &config_dir);
        (dir, is_default, lock)
    } else if let Some(custom) = cfg.data_dir.as_deref().map(PathBuf::from) {
        let ready = if local_folder(&custom) && fs::create_dir_all(&custom).is_ok() {
            acquire_lock(&custom.join(DATA_LOCK_FILE)).ok()
        } else {
            None
        };
        if let Some(lock) = ready {
            (custom, false, lock)
        } else {
            err_note = Some(format!(
                "自定义数据目录 {} 当前不可用，已临时使用默认目录。恢复磁盘连接后重启，或在设置中重新指定。",
                custom.display()
            ));
            let lock = acquire_lock(&config_dir.join(DATA_LOCK_FILE))?;
            (config_dir.clone(), true, lock)
        }
    } else {
        let lock = acquire_lock(&config_dir.join(DATA_LOCK_FILE))?;
        (config_dir.clone(), true, lock)
    };

    Ok(StoragePaths {
        config_dir,
        data_dir,
        is_default_data_dir,
        notice,
        error: err_note,
        _app_lock: app_lock,
        _data_lock: Arc::new(data_lock),
    })
}

pub fn schedule_migration(
    config_dir: &Path,
    current_data_dir: &Path,
    target: Option<PathBuf>,
    required_bytes: u64,
    copy_existing: bool,
) -> Result<()> {
    let target = target.unwrap_or_else(|| config_dir.to_path_buf());
    let target = trim_trailing_separators(&target);
    validate_target(
        &target,
        config_dir,
        current_data_dir,
        if copy_existing { required_bytes } else { 0 },
        !copy_existing,
    )?;
    let (mut cfg, _) = load_config(config_dir)?;
    cfg.pending_data_dir = Some(target.to_string_lossy().into_owned());
    cfg.pending_copy = copy_existing;
    save_config(config_dir, &cfg)
}

pub fn cancel_migration(config_dir: &Path) -> Result<()> {
    let (mut cfg, _) = load_config(config_dir)?;
    cfg.pending_data_dir = None;
    cfg.pending_copy = true;
    save_config(config_dir, &cfg)
}

pub fn bytes_on_disk(path: &Path) -> u64 {
    let mut sum = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(next) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&next) else {
            continue;
        };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            continue;
        }
        if meta.is_file() {
            sum = sum.saturating_add(meta.len());
        } else if meta.is_dir()
            && let Ok(entries) = fs::read_dir(&next)
        {
            for entry in entries.flatten() {
                stack.push(entry.path());
            }
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TestDir;

    #[test]
    fn default_init_and_full_startup_migration_roundtrip() {
        let sandbox = TestDir::new("storage-migrate");
        let config_dir = sandbox.0.join("config");
        let custom_parent = sandbox.0.join("custom");
        fs::create_dir_all(&custom_parent).unwrap();

        // 1. Default init places data_dir == config_dir.
        let initial = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&initial.data_dir, &config_dir));
        assert!(initial.is_default_data_dir);

        // Populate settings, user-rules, SQLite DB (with WAL data), webview cache, and logs.
        fs::write(config_dir.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
        fs::write(config_dir.join("user-rules.json"), "[]").unwrap();
        let analysis = config_dir.join("analysis");
        fs::create_dir_all(&analysis).unwrap();
        {
            let conn = Connection::open(analysis.join("inventory.sqlite3")).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE test_items(v TEXT); INSERT INTO test_items VALUES ('migrated-ok');",
            )
            .unwrap();
        }
        fs::create_dir_all(config_dir.join("webview")).unwrap();
        fs::write(config_dir.join("webview").join("cache.bin"), b"wv").unwrap();
        fs::write(config_dir.join("activity.log"), b"log-line\n").unwrap();

        // Non-empty directory resolves to <picked>\DirLensData.
        fs::write(custom_parent.join("existing.txt"), b"keep-me").unwrap();
        let (resolved, _) =
            resolve_picked_dir(&custom_parent, &config_dir, &config_dir, 0).unwrap();
        assert!(same_path(&resolved, &custom_parent.join(DEFAULT_SUBDIR)));

        // Overlap is rejected.
        assert_eq!(
            validate_target(&config_dir.join("sub"), &config_dir, &config_dir, 0, false)
                .unwrap_err()
                .code,
            "storage_path"
        );

        // 2. Schedule migration and drop initial locks to simulate app restart.
        schedule_migration(&config_dir, &config_dir, Some(resolved.clone()), 0, true).unwrap();
        drop(initial);

        let migrated = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&migrated.data_dir, &resolved));
        assert!(!migrated.is_default_data_dir);
        assert!(migrated.notice.is_some());
        assert!(config_dir.join("settings.json").is_file());
        assert!(config_dir.join("user-rules.json").is_file());
        assert!(!config_dir.join("analysis").exists());
        assert!(!config_dir.join("webview").exists());
        assert!(custom_parent.join("existing.txt").is_file());
        assert!(resolved.join(DATA_MARKER_FILE).is_file());
        assert!(resolved.join("activity.log").is_file());

        let conn = Connection::open(resolved.join("analysis").join("inventory.sqlite3")).unwrap();
        let val: String = conn
            .query_row("SELECT v FROM test_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "migrated-ok");
        drop(conn);

        // 3. Migrate back to default (config_dir).
        schedule_migration(&config_dir, &resolved, None, 0, true).unwrap();
        drop(migrated);
        let restored = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&restored.data_dir, &config_dir));
        assert!(restored.is_default_data_dir);
        assert!(!resolved.exists());
        let conn = Connection::open(config_dir.join("analysis").join("inventory.sqlite3")).unwrap();
        let val: String = conn
            .query_row("SELECT v FROM test_items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "migrated-ok");
    }

    #[test]
    fn legacy_import_copies_settings_rules_and_db_without_deleting_legacy() {
        let sandbox = TestDir::new("storage-legacy");
        let app_local = sandbox.0.join("AppDataLocal");
        let legacy_dir = app_local.join("local.folder-inspector.desktop");
        let config_dir = sandbox.0.join("UserHome").join(".dir-lens");
        fs::create_dir_all(legacy_dir.join("analysis")).unwrap();
        fs::write(legacy_dir.join("settings.json"), r#"{"theme":"light"}"#).unwrap();
        fs::write(legacy_dir.join("user-rules.json"), "[]").unwrap();
        {
            let conn =
                Connection::open(legacy_dir.join("analysis").join("inventory.sqlite3")).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode=WAL; CREATE TABLE legacy(v TEXT); INSERT INTO legacy VALUES ('old-snap');",
            )
            .unwrap();
        }

        let init = initialize(
            config_dir.clone(),
            std::slice::from_ref(&legacy_dir),
            false,
            false,
        )
        .unwrap();
        assert!(
            init.notice
                .as_deref()
                .is_some_and(|n| n.contains("已从旧目录"))
        );
        assert!(config_dir.join("settings.json").is_file());
        assert!(config_dir.join("user-rules.json").is_file());
        assert!(legacy_dir.join("settings.json").is_file());
        assert!(
            legacy_dir
                .join("analysis")
                .join("inventory.sqlite3")
                .is_file()
        );
        let conn = Connection::open(config_dir.join("analysis").join("inventory.sqlite3")).unwrap();
        let val: String = conn
            .query_row("SELECT v FROM legacy", [], |row| row.get(0))
            .unwrap();
        assert_eq!(val, "old-snap");
    }

    #[test]
    fn legacy_import_from_appdata_dir_lens_preserves_custom_data_dir() {
        let sandbox = TestDir::new("storage-legacy-dirlens");
        let old_appdata = sandbox
            .0
            .join("AppDataLocal")
            .join("local.dir-lens.desktop");
        let custom_data = sandbox.0.join("CustomData");
        let config_dir = sandbox.0.join("UserHome").join(".dir-lens");
        fs::create_dir_all(&old_appdata).unwrap();
        fs::create_dir_all(&custom_data).unwrap();
        fs::write(old_appdata.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
        save_config(
            &old_appdata,
            &StorageConfig {
                data_dir: Some(custom_data.to_string_lossy().into_owned()),
                legacy_checked: true,
                ..Default::default()
            },
        )
        .unwrap();

        let init = initialize(config_dir.clone(), &[old_appdata], false, false).unwrap();
        assert!(
            init.notice
                .as_deref()
                .is_some_and(|n| n.contains("已从旧目录"))
        );
        assert!(same_path(&init.data_dir, &custom_data));
        assert!(!init.is_default_data_dir);
        assert!(config_dir.join("settings.json").is_file());
    }

    #[test]
    fn missing_custom_dir_falls_back_without_erasing_configured_path() {
        let sandbox = TestDir::new("storage-fallback");
        let config_dir = sandbox.0.join("config");
        fs::create_dir_all(&config_dir).unwrap();
        // Use a non-existent drive letter (Z:\ or Q:\) or invalid local path; pick a bogus UNC-like or missing drive:
        let missing = PathBuf::from(r"\\missing-server\share\DirLensData");
        let cfg = StorageConfig {
            data_dir: Some(missing.to_string_lossy().into_owned()),
            legacy_checked: true,
            ..Default::default()
        };
        save_config(&config_dir, &cfg).unwrap();
        let paths = initialize(config_dir.clone(), &[], true, false).unwrap();
        assert!(same_path(&paths.data_dir, &config_dir));
        assert!(paths.is_default_data_dir);
        assert!(paths.error.is_some());
        let persisted = read_json::<StorageConfig>(&config_dir.join(STORAGE_FILE))
            .unwrap()
            .unwrap();
        assert_eq!(
            persisted.data_dir.as_deref(),
            Some(r"\\missing-server\share\DirLensData")
        );
    }
}
