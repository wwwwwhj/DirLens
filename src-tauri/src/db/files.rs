//! Only the catalog can name a payload. Never discover snapshots by enumerating a folder.
use super::{Connection, Error, OptionalExtension, Path, PathBuf, Result, fs, params};
use rusqlite::OpenFlags;

const RESET: &str = "DROP VIEW IF EXISTS temp.directory;
    DROP VIEW IF EXISTS temp.explanation;
    DROP VIEW IF EXISTS temp.evidence_candidate;";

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

pub(super) fn file(conn: &Connection, id: i64) -> Result<Option<String>> {
    if super::supported_version(conn)? < 9 {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT name FROM snapshot_file WHERE id=?1 AND ready=1",
            [id],
            |r| r.get(0),
        )
        .optional()?)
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
        conn.execute(
            &format!("ATTACH DATABASE ?1 AS {alias}"),
            [p.to_str().ok_or_else(invalid)?],
        )?;
        // Attached databases have individual caches. Keep two historical readers within one budget.
        conn.execute_batch(&format!("PRAGMA {alias}.cache_size=-4096;"))?;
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
pub(super) fn bind(conn: &Connection, id: i64) -> Result<String> {
    let schema = attach(conn, id)?;
    if schema == "main" {
        if conn
            .prepare_cached("SELECT 1 FROM sqlite_temp_master WHERE name='directory'")?
            .exists([])?
        {
            conn.execute_batch(RESET)?;
        }
    } else {
        conn.execute_batch(&format!(
            "{RESET}
            CREATE TEMP VIEW directory AS SELECT * FROM {schema}.directory;
            CREATE TEMP VIEW explanation AS SELECT * FROM {schema}.explanation;
            CREATE TEMP VIEW evidence_candidate AS SELECT * FROM {schema}.evidence_candidate;"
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

pub(super) fn matching(
    conn: &Connection,
    scope: &str,
    volume: &str,
    native: &[u8],
) -> Result<Vec<i64>> {
    let mut ids = Vec::new();
    let mut q = conn.prepare(
        "SELECT f.id,f.name FROM snapshot_file f JOIN snapshot s ON s.id=f.id
        WHERE f.ready=1 AND s.scope=?1 AND s.volume_id=?2",
    )?;
    let mut rows = q.query(params![scope, volume])?;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        let name = row.get::<_, String>(1)?;
        let p = path(conn, &name)?;
        check_file(&p)?;
        let db = Connection::open_with_flags(p, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        if db
            .prepare("SELECT 1 FROM directory WHERE snapshot=?1 AND native=?2")?
            .exists(params![id, native])?
        {
            ids.push(id);
        }
    }
    Ok(ids)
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
    if super::supported_version(&conn)? < 9 {
        return Ok(Vec::new());
    }
    let mut q = conn.prepare(
        "SELECT name FROM snapshot_file WHERE NOT ?1 OR
        (ready=1 AND EXISTS(SELECT 1 FROM snapshot WHERE snapshot.id=snapshot_file.id))",
    )?;
    let names = q
        .query_map([active_only], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for name in &names {
        let p = path(&conn, name)?;
        if active_only || p.try_exists()? {
            check_file(&p)?;
        }
    }
    Ok(names)
}

// Unlink only after catalog retirement commits. Windows may still have a reader on the file.
// Keep its registration until the last handle closes and retry at the next maintenance point.
pub(super) fn reap(conn: &Connection) -> Result<()> {
    let retired = conn
        .prepare(
            "SELECT f.id,f.name FROM snapshot_file f LEFT JOIN snapshot s ON s.id=f.id
        WHERE s.id IS NULL OR (f.ready=0 AND s.state<>'collecting')",
        )?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name) in retired {
        let p = path(conn, &name)?;
        if p.try_exists()? {
            check_file(&p)?;
            if fs::remove_file(&p).is_err() {
                continue;
            }
        }
        let journal = p.with_file_name(format!("{name}-journal"));
        if journal.try_exists()?
            && (crate::storage::is_reparse_point(&journal)? || fs::remove_file(journal).is_err())
        {
            continue;
        }
        conn.execute(
            "DELETE FROM snapshot_file WHERE id=?1 AND name=?2",
            params![id, name],
        )?;
    }
    Ok(())
}
