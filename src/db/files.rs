//! Only the catalog can name a payload. Never discover snapshots by enumerating a folder.
use super::{Connection, Error, OptionalExtension, Path, PathBuf, Result, fs, params};
use rusqlite::OpenFlags;
use std::os::windows::fs::OpenOptionsExt;
use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

const SHARE_READ_WRITE: u32 = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;

const RESET: &str = "DROP VIEW IF EXISTS temp.directory;
    DROP VIEW IF EXISTS temp.explanation;
    DROP VIEW IF EXISTS temp.evidence_candidate;
    DROP VIEW IF EXISTS temp.file;";

fn invalid() -> Error {
    Error::new("snapshot_file", "独立快照文件已变化或不可用，请重新采集")
}

pub(crate) fn valid_name(name: &str) -> bool {
    name.strip_prefix("snapshot-")
        .and_then(|s| s.strip_suffix(".sqlite3"))
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn path(conn: &Connection, name: &str) -> Result<PathBuf> {
    if !valid_name(name) {
        return Err(invalid());
    }
    let home = Path::new(conn.path().ok_or_else(invalid)?)
        .parent()
        .ok_or_else(invalid)?;
    Ok(home.join(name))
}

// 每次发布只切换一个管理库记录。name 是不可复用的代次标识，identity 用于核对实际文件。
pub(super) fn upgrade(conn: &Connection) -> Result<()> {
    if !conn
        .prepare("SELECT 1 FROM pragma_table_info('snapshot_file') WHERE name='identity'")?
        .exists([])?
    {
        conn.execute_batch("ALTER TABLE snapshot_file RENAME TO old_files;
            CREATE TABLE snapshot_file(id INTEGER NOT NULL,name TEXT PRIMARY KEY,ready INTEGER NOT NULL DEFAULT 0,identity TEXT);
            CREATE UNIQUE INDEX published_file ON snapshot_file(id) WHERE ready=1;
            INSERT INTO snapshot_file(id,name,ready) SELECT id,name,ready FROM old_files;
            DROP TABLE old_files;")?;
    }
    // v9 的登记没有系统文件 ID。只能接管内部标记与登记一致的快照。
    let records = conn
        .prepare("SELECT id,name FROM snapshot_file WHERE identity IS NULL AND ready=1")?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name) in records {
        if let Ok(key) = path(conn, &name).and_then(|p| verify(&p, id, &name, None)) {
            conn.execute(
                "UPDATE snapshot_file SET identity=?1 WHERE name=?2",
                params![key, name],
            )?;
        }
    }
    Ok(())
}

fn verify(p: &Path, id: i64, name: &str, expected: Option<&str>) -> Result<String> {
    check_file(p)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .open(p)?;
    let identity = crate::storage::payload_id(&file)?;
    if expected.is_some_and(|s| s != identity) {
        return Err(invalid());
    }
    let db = Connection::open_with_flags(p, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if !db
        .prepare("SELECT 1 FROM payload WHERE id=?1 AND name=?2")?
        .exists(params![id, name])?
    {
        return Err(invalid());
    }
    Ok(identity)
}

pub(super) fn reserve(
    tx: rusqlite::Transaction<'_>,
    id: i64,
) -> Result<(String, PathBuf, fs::File)> {
    let conn = &tx;
    let name: String = conn.query_row(
        "INSERT INTO snapshot_file(id,name) VALUES(?1,'snapshot-'||lower(hex(randomblob(16)))||'.sqlite3') RETURNING name",
        [id], |r| r.get(0),
    )?;
    let p = path(conn, &name)?;
    // 允许 SQLite 读写，但在发布前禁止按名称移动或替换。
    let file = fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .share_mode(SHARE_READ_WRITE)
        .open(&p)?;
    let key = crate::storage::payload_id(&file)?;
    if let Err(err) = tx
        .execute(
            "UPDATE snapshot_file SET identity=?1 WHERE name=?2",
            params![key, name],
        )
        .and_then(|_| tx.commit())
    {
        drop(file);
        let _ = crate::storage::unlink_payload(&p, &key);
        return Err(err.into());
    }
    Ok((name, p, file))
}

pub(super) fn activate(conn: &Connection, id: i64, name: &str) -> Result<()> {
    let key: String = conn.query_row(
        "SELECT identity FROM snapshot_file WHERE id=?1 AND name=?2 AND ready=0",
        params![id, name],
        |r| r.get(0),
    )?;
    verify(&path(conn, name)?, id, name, Some(&key))?;
    conn.execute(
        "UPDATE snapshot_file SET ready=-1 WHERE id=?1 AND ready=1",
        [id],
    )?;
    if conn.execute(
        "UPDATE snapshot_file SET ready=1 WHERE id=?1 AND name=?2 AND ready=0",
        params![id, name],
    )? != 1
    {
        return Err(invalid());
    }
    Ok(())
}

pub(crate) struct BranchWriter {
    db: Connection,
    payload: Option<(String, String)>,
}

// 只在常驻连接上切换日志模式，分页查询和事务留给任务线程，避免堵住详情读取和取消请求。
pub(crate) fn branch_writer(conn: &mut Connection, id: i64) -> Result<BranchWriter> {
    release(conn)?;
    let catalog = conn.path().ok_or_else(invalid)?;
    let open = |path: &Path| -> Result<Connection> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000; PRAGMA temp_store=FILE;
            PRAGMA cache_size=-4096; PRAGMA synchronous=FULL;",
        )?;
        super::configure_writer(&db)?;
        Ok(db)
    };
    let Some(name) = file(conn, id)? else {
        return Ok(BranchWriter {
            db: open(Path::new(catalog))?,
            payload: None,
        });
    };
    let src = path(conn, &name)?;
    check_file(&src)?;
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .open(&src)?;
    let identity = crate::storage::payload_id(&handle)?;
    if !conn
        .prepare("SELECT 1 FROM snapshot_file WHERE id=?1 AND name=?2 AND ready=1 AND identity=?3")?
        .exists(params![id, name, identity])?
    {
        return Err(invalid());
    }
    let db = open(&src)?;
    if db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? != "delete"
        || !db
            .prepare("SELECT 1 FROM payload WHERE id=?1 AND name=?2")?
            .exists(params![id, name])?
    {
        return Err(invalid());
    }
    // 两库都使用磁盘回滚日志，SQLite 才能在断电时一起回滚数据与管理记录。
    if conn.query_row("PRAGMA main.journal_mode=DELETE", [], |r| {
        r.get::<_, String>(0)
    })? != "delete"
    {
        return Err(Error::new("database_busy", "快照正在使用，请稍后重试"));
    }
    if let Err(error) = db.execute("ATTACH DATABASE ?1 AS catalog", [catalog]) {
        let _ = conn.execute_batch("PRAGMA main.journal_mode=WAL");
        return Err(error.into());
    }
    let writer = BranchWriter {
        db,
        payload: Some((name, identity)),
    };
    writer
        .db
        .execute_batch("PRAGMA catalog.synchronous=FULL; PRAGMA catalog.cache_size=-2048;")?;
    let page: u64 = writer
        .db
        .query_row("PRAGMA catalog.page_size", [], |r| r.get(0))?;
    writer.db.execute_batch(&format!(
        "PRAGMA catalog.max_page_count={}",
        super::MAX_DB_BYTES / page
    ))?;
    Ok(writer)
}

impl BranchWriter {
    pub(super) fn edit(
        mut self,
        info: &super::Snapshot,
        edit: impl FnOnce(&Connection, &str) -> Result<()>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let catalog = if let Some((name, identity)) = &self.payload {
            if tx.query_row("PRAGMA catalog.journal_mode", [], |r| r.get::<_, String>(0))? != "delete"
                || !tx.prepare("SELECT 1 FROM catalog.snapshot_file WHERE id=?1 AND name=?2 AND ready=1 AND identity=?3")?
                    .exists(params![info.id,name,identity])?
            {
                return Err(invalid());
            }
            "catalog"
        } else {
            "main"
        };
        if !tx.prepare(&format!("SELECT 1 FROM {catalog}.snapshot WHERE id=?1 AND revision=?2 AND current=1 AND state='complete'"))?
            .exists(params![info.id,info.revision])? {
            return Err(Error::new("snapshot_stale", "快照在更新期间已变化"));
        }
        edit(&tx, catalog)?;
        tx.commit()?;
        Ok(())
    }
}

impl Drop for BranchWriter {
    fn drop(&mut self) {
        // 事务已结束，恢复 WAL 失败不能把成功提交报告成失败。
        if self.payload.is_some()
            && let Err(error) = self.db.execute_batch("PRAGMA catalog.journal_mode=WAL")
        {
            eprintln!("管理库暂时保留回滚日志模式，重启后恢复 WAL ({error})");
        }
    }
}

// 旧单库在同一事务更新。独立库只改未发布的副本，避免跨库 WAL 提交和读者锁等待。
pub(super) fn revise<T>(
    conn: &mut Connection,
    info: &super::Snapshot,
    edit: impl FnOnce(&Connection) -> Result<T>,
    publish: impl FnOnce(&Connection, T) -> Result<()>,
) -> Result<()> {
    let id = info.id;
    release(conn)?;
    let Some(old) = file(conn, id)? else {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if super::snapshot(&tx, id)?.revision != info.revision {
            return Err(invalid());
        }
        let changed = edit(&tx)?;
        publish(&tx, changed)?;
        tx.commit()?;
        return Ok(());
    };
    let src = path(conn, &old)?;
    let old_identity: Option<String> = conn.query_row(
        "SELECT identity FROM snapshot_file WHERE name=?1",
        [&old],
        |r| r.get(0),
    )?;
    let key = verify(&src, id, &old, old_identity.as_deref())?;
    let mut input = fs::File::open(&src)?;
    if crate::storage::payload_id(&input)? != key {
        return Err(invalid());
    }
    // 新库只承接已封存的 DELETE 日志快照，不复制待恢复的日志或其他连接的 WAL。
    if has_sidecar(&src)? {
        return Err(invalid());
    }
    let tx = conn.transaction()?;
    let (name, dst, mut file) = reserve(tx, id)?;
    let result = (|| {
        std::io::copy(&mut input, &mut file)?;
        drop(input);
        let mut copy = Connection::open_with_flags(&dst, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // 副本未发布，任何失败都直接丢弃，避免为整库重写再产生一份回滚日志。
        copy.execute_batch("PRAGMA temp_store=FILE; PRAGMA cache_size=-4096; PRAGMA journal_mode=OFF; PRAGMA foreign_keys=ON;")?;
        super::configure_writer(&copy)?;
        let tx = copy.transaction()?;
        if tx.execute(
            "UPDATE payload SET name=?1 WHERE id=?2 AND name=?3",
            params![name, id, old],
        )? != 1
        {
            return Err(invalid());
        }
        let changed = edit(&tx)?;
        tx.commit()?;
        drop(copy);
        file.sync_all()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = super::snapshot(&tx, id)?;
        if current.revision != info.revision
            || !current.current
            || self::file(&tx, id)?.as_ref() != Some(&old)
        {
            return Err(Error::new("snapshot_stale", "快照在更新期间已变化"));
        }
        activate(&tx, id, &name)?;
        publish(&tx, changed)?;
        tx.commit()?;
        drop(file);
        Ok(())
    })();
    // 清理不得超前于管理库的持久化。旧读事务仍在使用先前的文件名时留待下次回收。
    let _ = reap(conn);
    result
}

fn has_sidecar(p: &Path) -> Result<bool> {
    for suffix in ["-journal", "-shm", "-wal"] {
        let mut name = p.as_os_str().to_owned();
        name.push(suffix);
        if Path::new(&name).try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn file(conn: &Connection, id: i64) -> Result<Option<String>> {
    if super::supported_version(conn)? < 9 {
        return Ok(None);
    }
    let name = conn
        .query_row(
            "SELECT name FROM snapshot_file WHERE id=?1 AND ready=1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if name.is_none() && conn.prepare_cached("SELECT 1 FROM snapshot WHERE id=?1 AND count>0 AND state='complete' AND NOT EXISTS(SELECT 1 FROM main.directory WHERE snapshot=?1)")?.exists([id])? {return Err(invalid())}
    Ok(name)
}

fn check_file(path: &Path) -> Result<()> {
    if !path.is_file() || crate::storage::is_reparse_point(path)? {
        return Err(invalid());
    }
    for suffix in ["-journal", "-shm", "-wal"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        let p = Path::new(&p);
        if p.try_exists()? && crate::storage::is_reparse_point(p)? {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn attach(conn: &Connection, id: i64) -> Result<String> {
    let Some(name) = file(conn, id)? else {
        return Ok("main".into());
    };
    if id <= 0 {
        return Err(invalid());
    }
    let alias = format!("dl{id}");
    if !conn
        .prepare_cached("SELECT 1 FROM pragma_database_list WHERE name=?1")?
        .exists([&alias])?
    {
        let p = path(conn, &name)?;
        check_file(&p)?;
        if super::supported_version(conn)? >= 10 {
            let identity: Option<String> = conn.query_row(
                "SELECT identity FROM snapshot_file WHERE name=?1",
                [&name],
                |r| r.get(0),
            )?;
            if let Some(key) = identity
                && crate::storage::payload_id(&fs::File::open(&p)?)? != key
            {
                return Err(invalid());
            }
        }
        conn.execute(
            &format!("ATTACH DATABASE ?1 AS {alias}"),
            [p.to_str().ok_or_else(invalid)?],
        )?;
        // Attached databases have individual caches. Keep two historical readers within one budget.
        conn.execute_batch(&format!("PRAGMA {alias}.cache_size=-3072;"))?;
        let page = conn.query_row(&format!("PRAGMA {alias}.page_size"), [], |r| {
            r.get::<_, u64>(0)
        })?;
        let max = super::MAX_DB_BYTES / page;
        if conn.query_row(&format!("PRAGMA {alias}.max_page_count={max}"), [], |r| {
            r.get::<_, u64>(0)
        })? > max
        {
            return Err(Error::new("cache_full", "独立快照超过容量限制"));
        }
    }
    if !conn
        .prepare(&format!(
            "SELECT 1 FROM {alias}.payload WHERE id=?1 AND name=?2"
        ))?
        .exists(params![id, name])?
    {
        return Err(invalid());
    }
    Ok(alias)
}

// Only read queries use these connection-local views. Writes name the target schema explicitly.
pub(crate) fn bind(conn: &Connection, id: i64) -> Result<String> {
    let schema = attach(conn, id)?;
    if schema == "main" {
        if conn
            .prepare_cached(
                "SELECT 1 FROM sqlite_temp_master WHERE type='view'
                 AND name IN ('directory','explanation','evidence_candidate','file')",
            )?
            .exists([])?
        {
            conn.execute_batch(RESET)?;
        }
    } else {
        // 配对查询会替换目录视图。核验附件后，四个视图都指向当前卷才可复用。
        if conn
            .prepare_cached(
                "SELECT COUNT(*)=4 FROM sqlite_temp_master WHERE type='view'
                 AND name IN ('directory','explanation','evidence_candidate','file')
                 AND sql='CREATE VIEW '||name||' AS SELECT * FROM '||?1||'.'||name",
            )?
            .query_row([&schema], |row| row.get(0))?
        {
            return Ok(schema);
        }
        let has_file_table = super::has_schema_table(conn, &schema, "file")?;
        let file_view = if has_file_table {
            format!("CREATE TEMP VIEW file AS SELECT * FROM {schema}.file;")
        } else {
            "CREATE TEMP VIEW file AS SELECT 0 AS snapshot, NULL AS parent_id, '' AS name, NULL AS bytes, NULL AS modified, NULL AS attrs WHERE 0;".to_owned()
        };
        conn.execute_batch(&format!(
            "{RESET}
            CREATE TEMP VIEW directory AS SELECT * FROM {schema}.directory;
            CREATE TEMP VIEW explanation AS SELECT * FROM {schema}.explanation;
            CREATE TEMP VIEW evidence_candidate AS SELECT * FROM {schema}.evidence_candidate;
            {file_view}"
        ))?;
    }
    Ok(schema)
}

pub(crate) fn pair(conn: &Connection, old: i64, new: i64) -> Result<()> {
    let left = attach(conn, old)?;
    let right = attach(conn, new)?;
    if left != right {
        // Row IDs are reserved in the catalog before publishing a file, including its preview.
        conn.execute_batch(&format!(
            "DROP VIEW IF EXISTS temp.directory;
            CREATE TEMP VIEW directory AS SELECT * FROM {left}.directory WHERE snapshot={old}
             UNION ALL SELECT * FROM {right}.directory WHERE snapshot={new}"
        ))?;
    } else {
        // 两份旧快照都在管理库时，命中持久化结果会跳过逐份绑定，不能沿用上次的独立快照视图。
        conn.execute_batch(RESET)?;
    }
    Ok(())
}

pub(super) fn release(conn: &Connection) -> Result<()> {
    let names = conn
        .prepare_cached("SELECT name FROM pragma_database_list WHERE name GLOB 'dl[0-9]*'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !names.is_empty() {
        conn.execute_batch(RESET)?;
        for name in names {
            if !name[2..].bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            conn.execute_batch(&format!("DETACH DATABASE {name}"))?;
        }
    }
    Ok(())
}

// 仅使用管理库明确列出的文件。迁移前/后都验证内部标记，目标卷有自己的文件 ID。
type Record = (i64, String, i64, Option<String>);

fn records(conn: &Connection, active_only: bool) -> Result<Vec<Record>> {
    let version = super::supported_version(conn)?;
    if version < 9 {
        return Ok(Vec::new());
    }
    let key = if version >= 10 { "identity" } else { "NULL" };
    let sql = format!(
        "SELECT id,name,ready,{key} FROM snapshot_file WHERE NOT ?1 OR
        (ready=1 AND EXISTS(SELECT 1 FROM snapshot WHERE snapshot.id=snapshot_file.id))"
    );
    Ok(conn
        .prepare(&sql)?
        .query_map([active_only], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn registered(db: &Path, active_only: bool) -> Result<Vec<String>> {
    if !db.try_exists()? {
        return Ok(Vec::new());
    }
    if crate::storage::is_reparse_point(db)? {
        return Err(invalid());
    }
    // 已迁出的旧目录可能只剩不完整的主文件，连 SQLite 文件头都放不下时无登记表可读。
    if !active_only && fs::metadata(db)?.len() < 100 {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut names = Vec::new();
    for (id, name, ready, key) in records(&conn, active_only)? {
        let p = path(&conn, &name)?;
        if active_only {
            verify(&p, id, &name, key.as_deref())?;
        } else if ready == 1 || p.try_exists()? {
            check_file(&p)?;
            if let Some(key) = key
                && crate::storage::payload_id(&fs::File::open(&p)?)? != key
            {
                return Err(invalid());
            }
        }
        names.push(name);
    }
    Ok(names)
}

pub(crate) fn migrated(db: &Path) -> Result<()> {
    let mut conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let modern = super::supported_version(&conn)? >= 10;
    let tx = conn.transaction()?;
    for (id, name, _, _) in records(&tx, true)? {
        let key = verify(&path(&tx, &name)?, id, &name, None)?;
        if modern {
            tx.execute(
                "UPDATE snapshot_file SET identity=?1 WHERE name=?2",
                params![key, name],
            )?;
        }
    }
    if super::supported_version(&tx)? >= 9 {
        tx.execute("DELETE FROM snapshot_file WHERE ready<>1 OR NOT EXISTS(SELECT 1 FROM snapshot WHERE snapshot.id=snapshot_file.id)",[])?;
    }
    tx.commit()?;
    Ok(())
}

fn unlink(conn: &Connection, id: i64, name: &str, ready: i64, key: Option<&str>) -> Result<()> {
    let p = path(conn, name)?;
    if has_sidecar(&p)? {
        return Err(invalid());
    }
    if !p.try_exists()? {
        return Ok(());
    }
    let identity = if ready == 0 {
        key.ok_or_else(invalid)?.to_owned()
    } else {
        if key.is_none() && super::supported_version(conn)? >= 10 {
            return Err(invalid());
        }
        verify(&p, id, name, key)?
    };
    crate::storage::unlink_payload(&p, &identity)
}

pub(crate) fn cleanup_source(db: &Path) -> Result<()> {
    if !db.try_exists()? {
        return Ok(());
    }
    if crate::storage::is_reparse_point(db)? {
        return Err(invalid());
    }
    if fs::metadata(db)?.len() < 100 {
        return Ok(());
    }
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    for (id, name, ready, key) in records(&conn, false)? {
        unlink(&conn, id, &name, ready, key.as_deref())?;
    }
    Ok(())
}

// Unlink only after catalog retirement commits. Windows may still have a reader on the file.
// Keep its registration until the last handle closes and retry at the next maintenance point.
pub(super) fn reap(conn: &Connection) -> Result<()> {
    let retired=conn.prepare("SELECT f.id,f.name,f.ready,f.identity FROM snapshot_file f LEFT JOIN snapshot s ON s.id=f.id
        WHERE s.id IS NULL OR f.ready=-1 OR (f.ready=0 AND s.state<>'collecting')")?
        .query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<String>>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if retired.is_empty() {
        return Ok(());
    }
    let safe = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
        Ok(r.get::<_, i32>(0)? == 0 && r.get::<_, i32>(1)? == r.get::<_, i32>(2)?)
    })?;
    if !safe {
        return Ok(());
    }
    for (id, name, ready, key) in retired {
        if unlink(conn, id, &name, ready, key.as_deref()).is_ok() {
            conn.execute(
                "DELETE FROM snapshot_file WHERE id=?1 AND name=?2",
                params![id, name],
            )?;
        } else {
            eprintln!("独立快照 {id} 尚未安全释放，保留登记。");
        }
    }
    Ok(())
}
