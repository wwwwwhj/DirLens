//! Derived search data. Only SQLite rows from an already published snapshot are inputs.
use super::{SEARCH_WINDOW, Snapshot, configure_writer};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread::JoinHandle,
};

// 16 KiB 页的 WITHOUT ROWID 表中，约 19 KiB 可以由叶页和一个溢出页容纳。
// 24 KiB 会多占一个大半为空的溢出页，稀有词和未命中时每个块都要读取它。
const BLOCK_BYTES: usize = 19_500;

pub(super) struct Worker {
    tx: Option<mpsc::SyncSender<mpsc::Sender<()>>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub(super) fn start(path: PathBuf) -> Arc<Self> {
        let (tx, rx) = mpsc::sync_channel::<mpsc::Sender<()>>(1);
        let thread = std::thread::Builder::new()
            .name("directory-search-index".into())
            .spawn(move || {
                while let Ok(done) = rx.recv() {
                    // 索引是可重建的。失败时仍能用原 SQL 查询已发布的快照。
                    if let Err(error) = refresh(&path) {
                        eprintln!("目录搜索索引暂不可用，继续使用原查询 ({:?})", error.code);
                    }
                    let _ = done.send(());
                }
            })
            .ok();
        Arc::new(Self {
            tx: Some(tx),
            thread,
        })
    }

    pub(super) fn request(&self) -> mpsc::Receiver<()> {
        let (done, ready) = mpsc::channel();
        // 连续发布只需保留一次通知，每次都从库中读取最新代次。
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(done);
        }
        ready
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Windows 在后台连接关闭前不允许移走数据库，数据目录锁必须覆盖整个构建过程。
        drop(self.tx.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) fn refresh(path: &std::path::Path) -> crate::model::Result<()> {
    let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // Sorting long paths must be allowed to spill without changing the UI connection's temp tables.
    conn.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA busy_timeout=1000; PRAGMA synchronous=NORMAL;
         PRAGMA temp_store=FILE; PRAGMA cache_size=-4096;",
    )?;
    configure_writer(&conn)?;
    super::prepare_owner_tables(&conn)?;
    let _ = super::warm_missing_caches(&conn);
    let pending = conn
        .prepare(
            "SELECT s.id FROM snapshot s LEFT JOIN directory_search_index i ON i.snapshot=s.id
         WHERE s.current=1 AND s.state='complete' AND s.count>?1
           AND (i.revision IS NULL OR i.revision<>s.revision) ORDER BY s.id DESC",
        )?
        .query_map([SEARCH_WINDOW], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !pending.is_empty() {
        // 发布事务已完成 WAL 同步。若仍有读者持有旧代次，后续写连接会重试检查点。
        super::phase("checkpoint_start");
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        super::phase("checkpoint_end");
    }
    let mut failure = None;
    for id in pending {
        for retry in 0..=3 {
            super::phase("search_blocks_start");
            let res = build(&mut conn, id);
            super::phase("search_blocks_end");
            super::files::release(&conn)?;
            match res {
                Ok(()) => break,
                // WAL 读视图已经过期时，等待旧事务没有用。先释放附件，再重新读取当前代次。
                Err(e) if e.code == "database_busy" && retry < 3 => {
                    std::thread::sleep(std::time::Duration::from_millis(40 << retry));
                }
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
    }
    if let Some(e) = failure {
        return Err(e);
    }
    Ok(())
}

pub(super) fn build(conn: &mut Connection, id: i64) -> crate::model::Result<()> {
    // Reading the version, sorting and publishing share one WAL snapshot. A concurrent
    // writer can invalidate this transaction but cannot publish blocks for a stale order.
    let tx = conn.transaction()?;
    let Some((revision, count)) = tx
        .query_row(
            "SELECT revision,count FROM snapshot WHERE id=?1 AND current=1 AND state='complete'",
            [id],
            |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)),
        )
        .optional()?
    else {
        return Ok(());
    };
    let mut blocks = 0u32;
    let mut seen = 0u32;
    {
        // Read the snapshot in rowid order before sorting. Walking directory_size instead
        // causes one random table lookup per path, especially expensive for large snapshots.
        let schema = super::files::attach(&tx, id)?;
        let order = if schema == "main" {
            "INDEXED BY directory_snapshot_id"
        } else {
            "NOT INDEXED"
        };
        let mut select = tx.prepare(&format!(
            "SELECT id,search FROM {schema}.directory {order}
             WHERE snapshot=?1 ORDER BY bytes DESC,name COLLATE NOCASE,id",
        ))?;
        let mut rows = select.query([id])?;
        let mut insert =
            tx.prepare("INSERT INTO directory_search_block(snapshot,part,data) VALUES(?1,?2,?3)")?;
        let mut buf = Vec::with_capacity(BLOCK_BYTES);
        while let Some(row) = rows.next()? {
            if seen == 0 {
                // Defer taking the write lock until SQLite has finished sorting.
                tx.execute(
                    "INSERT OR REPLACE INTO directory_search_index(snapshot,revision,blocks)
                    VALUES(?1,?2,0)",
                    params![id, revision],
                )?;
            }
            let node: i64 = row.get(0)?;
            let search = row
                .get_ref(1)?
                .as_str()
                .map_err(|_| crate::model::Error::new("database", "快照搜索键编码无效"))?;
            if search.as_bytes().contains(&0) {
                return Ok(());
            }
            if !buf.is_empty() && buf.len() + 9 + search.len() > BLOCK_BYTES {
                insert.execute(params![id, blocks, buf])?;
                blocks += 1;
                buf.clear();
            }
            // Row IDs are global across captures and can exceed u32 even on a small volume.
            buf.extend_from_slice(&node.to_le_bytes());
            buf.extend_from_slice(search.as_bytes());
            buf.push(0);
            seen += 1;
        }
        if !buf.is_empty() {
            insert.execute(params![id, blocks, buf])?;
            blocks += 1;
        }
    }
    if seen != count || blocks == 0 {
        return Ok(());
    }
    tx.execute(
        "UPDATE directory_search_index SET blocks=?2 WHERE snapshot=?1",
        params![id, blocks],
    )?;
    tx.commit()?;
    Ok(())
}

// Classification and annotation changes advance cursors without changing any path or size.
// Never revive a stale order that predates a size rollup.
pub(super) fn advance(conn: &Connection, id: i64, previous: u32) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE directory_search_index SET revision=revision+1
        WHERE snapshot=?1 AND revision=?2",
        params![id, previous],
    )?;
    Ok(())
}

// 只保留最近一页的下一条起点，不信任客户端提供的块位置，也不留存数据块。
pub(super) struct Position {
    id: i64,
    revision: u32,
    term: String,
    offset: u32,
    part: u32,
    byte: usize,
    node: i64,
}

pub(super) fn lookup(
    conn: &Connection,
    info: &Snapshot,
    term: &str,
    mut skip: u32,
    limit: u32,
    position: &mut Option<Position>,
) -> Option<Vec<i64>> {
    // A read-only client may be opening an older database without the optional tables.
    let mut select = conn
        .prepare_cached(
            "SELECT b.part,b.data,i.blocks FROM directory_search_index i
         JOIN directory_search_block b ON b.snapshot=i.snapshot
         WHERE i.snapshot=?1 AND i.revision=?2 AND b.part>=?3 ORDER BY b.part",
        )
        .ok()?;
    let offset = skip;
    let mut resume = position.take().filter(|p| {
        p.id == info.id && p.revision == info.revision && p.offset == offset && p.term == term
    });
    let mut part = resume.as_ref().map_or(0, |p| p.part);
    let mut rows = select.query(params![info.id, info.revision, part]).ok()?;
    let needle = memchr::memmem::Finder::new(term.as_bytes());
    let mut ids = Vec::with_capacity(limit as usize + 1);
    let mut total = 0u32;
    while let Some(row) = rows.next().ok()? {
        total = row.get(2).ok()?;
        if part != row.get::<_, u32>(0).ok()? || part >= total {
            return None;
        }
        part += 1;
        let block = row.get_ref(1).ok()?.as_blob().ok()?;
        let mut data = block;
        if let Some(p) = resume.take() {
            data = block.get(p.byte..)?;
            if data.get(..8)? != p.node.to_le_bytes() {
                return None;
            }
            skip = 0;
        }
        if data.len() < 9 || data.last() != Some(&0) {
            return None;
        }
        if needle.find(data).is_none() {
            continue;
        }
        // A whole-block match may straddle an ID. Only count matches within one path.
        while !data.is_empty() {
            let (id, rest) = data.split_first_chunk::<8>()?;
            let end = memchr::memchr(0, rest)?;
            if needle.find(&rest[..end]).is_some() {
                if skip > 0 {
                    skip -= 1;
                } else {
                    ids.push(i64::from_le_bytes(*id));
                    if ids.len() > limit as usize {
                        *position = Some(Position {
                            id: info.id,
                            revision: info.revision,
                            term: term.to_owned(),
                            offset: offset + limit,
                            part: part - 1,
                            byte: block.len() - data.len(),
                            node: i64::from_le_bytes(*id),
                        });
                        return Some(ids);
                    }
                }
            }
            data = &rest[end + 1..];
        }
    }
    (part > 0 && part == total).then_some(ids)
}
