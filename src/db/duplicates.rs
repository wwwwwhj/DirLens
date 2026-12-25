use super::{Db, files, has_files, joined_file_path, snapshot};
use crate::{inspect, model::*, service::verify_volume, storage};
use ring::digest::{Context, SHA256};
use rusqlite::{Connection, params};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT};

#[derive(Default)]
pub struct Progress {
    cancelled: AtomicBool,
    query: OnceLock<rusqlite::InterruptHandle>,
    pub examined: AtomicU64,
    pub bytes_read: AtomicU64,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
        if let Some(query) = self.query.get() {
            query.interrupt();
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }
}

pub struct Group {
    pub bytes: u64,
    pub paths: Vec<String>,
}

impl Group {
    pub fn extra_bytes(&self) -> u128 {
        self.bytes as u128 * (self.paths.len() - 1) as u128
    }
}

#[derive(Default)]
pub struct Report {
    pub groups: Vec<Group>,
    pub skipped: u64,
    pub checked: u64,
    pub extra_bytes: u128,
}

fn local_file(meta: &fs::Metadata, size: u64) -> bool {
    let flags = inspect::decode_attributes(Some(meta.file_attributes()));
    meta.is_file()
        && meta.len() == size
        && !flags.offline
        && !flags.cloud_placeholder
        && !flags.cloud_partial
        && !flags.reparse_point
}

fn fingerprint(
    path: &Path,
    size: u64,
    seen: &mut HashSet<String>,
    buffer: &mut [u8],
    progress: &Progress,
) -> Option<[u8; 32]> {
    if storage::has_reparse_ancestor(path.parent()?)
        || !local_file(&fs::symlink_metadata(path).ok()?, size)
    {
        return None;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).0)
        .open(path)
        .ok()?;
    let before = file.metadata().ok()?;
    if !local_file(&before, size) {
        return None;
    }
    // 同一文件的硬链接只核验一次，避免把别名计作多份数据。
    let key = storage::payload_id(&file).ok()?;
    if seen.contains(&key) {
        return None;
    }
    let mut hash = Context::new(&SHA256);
    let mut remaining = size;
    while remaining > 0 {
        if progress.cancelled() {
            return None;
        }
        let n = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..n]).ok()?;
        hash.update(&buffer[..n]);
        progress.bytes_read.fetch_add(n as u64, Relaxed);
        remaining -= n as u64;
    }
    let after = file.metadata().ok()?;
    if !local_file(&after, size) || before.last_write_time() != after.last_write_time() {
        return None;
    }
    seen.insert(key);
    hash.finish().as_ref().try_into().ok()
}

pub fn scan(db: &Db, id: i64, minimum: u64, progress: &Progress) -> Result<Option<Report>> {
    // 文件读取可能持续很久，独立只读连接避免占用快照服务的工作队列。
    let conn = super::open_readonly(&db.home)?;
    scan_files(&conn, id, minimum, progress)
}

fn scan_files(
    conn: &Connection,
    id: i64,
    minimum: u64,
    progress: &Progress,
) -> Result<Option<Report>> {
    let info = snapshot(conn, id)?;
    info.require_current()?;
    verify_volume(&info)?;
    if !has_files(conn, id)? {
        return Err(Error::new(
            "files_missing",
            "当前快照缺少完整文件清单，请重新采集。",
        ));
    }
    let scope = checked_scope(&info.scope)?;
    let schema = files::bind(conn, id)?;
    // 文件大小索引只包含至少 1 MiB 的记录，显式给出条件以便 SQLite 使用它。
    let large = if minimum >= 1_048_576 {
        "AND f.bytes>=1048576"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT f.bytes,f.name,d.native,f.parent_id FROM {schema}.file f
         LEFT JOIN {schema}.directory d ON d.snapshot=f.snapshot AND d.id=f.parent_id
         WHERE f.snapshot=?1 AND f.bytes>=?2 {large} AND f.bytes IN (
             SELECT f.bytes FROM {schema}.file f WHERE f.snapshot=?1 AND f.bytes>=?2 {large}
             GROUP BY f.bytes HAVING count(*)>1)
         ORDER BY f.bytes DESC,f.name COLLATE NOCASE,f.rowid"
    ))?;
    // 全盘分组可能在返回首行前耗时数秒，取消时直接中断这个专用连接。
    progress.query.get_or_init(|| conn.get_interrupt_handle());
    let mut rows = stmt.query(params![id, minimum.max(1)])?;
    let mut buffer = vec![0; 256 * 1024];
    let mut report = Report::default();
    let mut seen = HashSet::new();
    let mut hashes = HashMap::<[u8; 32], Vec<String>>::new();
    let mut size = 0;
    loop {
        if progress.cancelled() {
            return Ok(None);
        }
        let row = match rows.next() {
            Err(e)
                if progress.cancelled()
                    && e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) =>
            {
                return Ok(None);
            }
            result => result?,
        };
        let next_size = row.map(|r| r.get::<_, u64>(0)).transpose()?.unwrap_or(0);
        if size != next_size {
            // 只为当前大小保留单例，整盘扫描无需在内存里保存每个文件的指纹。
            for paths in hashes
                .drain()
                .map(|(_, paths)| paths)
                .filter(|v| v.len() > 1)
            {
                let group = Group { bytes: size, paths };
                report.extra_bytes += group.extra_bytes();
                report.groups.push(group);
            }
            seen.clear();
            size = next_size;
        }
        let Some(row) = row else { break };
        let name: String = row.get(1)?;
        let native: Option<Vec<u8>> = row.get(2)?;
        let parent: Option<i64> = row.get(3)?;
        let path = joined_file_path(&scope, native.as_deref(), &name);
        progress.examined.fetch_add(1, Relaxed);
        if parent.is_some() == native.is_some()
            && valid_path_segment(&name)
            && in_scope(&scope, &path)
            && let Some(text) = path.to_str().filter(|s| valid_absolute_path(s))
            && let Some(hash) = fingerprint(&path, size, &mut seen, &mut buffer, progress)
        {
            hashes.entry(hash).or_default().push(text.to_owned());
            report.checked += 1;
        } else {
            report.skipped += 1;
        }
    }
    verify_volume(&info)?;
    report.groups.sort_by(|a, b| {
        b.extra_bytes()
            .cmp(&a.extra_bytes())
            .then_with(|| a.paths[0].cmp(&b.paths[0]))
    });
    Ok(Some(report))
}

#[test]
fn verifies_content_across_names_and_excludes_links_and_missing_files() -> Result<()> {
    use super::{StoredFile, begin, finish, initialize, insert, insert_files, prepare};
    let home = TestDir::new("duplicates");
    let scope = home.0.ancestors().last().unwrap().to_str().unwrap();
    let mut conn = initialize(&home.0.join("inventory.sqlite3"))?;
    let id = begin(&mut conn, scope, super::SOURCE, true, false, None)?;
    let rules = crate::rules::Rules::load(&Default::default())?;
    let size = 1 << 20;
    let dir = NativeRow {
        path: home.0.clone(),
        bytes: Some(4 * size),
        attributes: None,
        modified: Some(2),
    };
    insert(&mut conn, id, prepare(scope, vec![dir], &rules, &[])?)?;
    let names = ["a.bin", "b.txt", "c.bin", "link", "missing"];
    let rows = names.map(|name| StoredFile {
        parent_id: Some(1),
        name: name.into(),
        bytes: Some(size),
        modified: Some(1),
        attrs: None,
    });
    insert_files(&mut conn, id, &rows, true)?;
    finish(&mut conn, id, "complete")?;
    let mut content = vec![42_u8; size as usize];
    fs::write(home.0.join("a.bin"), &content)?;
    fs::write(home.0.join("b.txt"), &content)?;
    *content.last_mut().unwrap() = 43;
    fs::write(home.0.join("c.bin"), &content)?;
    fs::hard_link(home.0.join("a.bin"), home.0.join("link"))?;
    let reader = super::open_readonly(&home.0)?;
    let progress = Progress::default();
    let report = scan_files(&reader, id, 1 << 20, &progress)?.unwrap();
    assert_eq!(
        (report.checked, report.skipped, report.extra_bytes),
        (3, 2, size as u128)
    );
    assert_eq!(report.groups.len(), 1);
    assert_eq!(
        report.groups[0].paths,
        ["a.bin", "b.txt"].map(|s| home.0.join(s).to_string_lossy().into_owned())
    );
    assert!(
        scan_files(&reader, id, 10 << 20, &progress)?
            .unwrap()
            .groups
            .is_empty()
    );
    progress.cancel();
    assert!(scan_files(&reader, id, 1, &progress)?.is_none());
    Ok(())
}
