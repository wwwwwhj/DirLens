use super::{Db, files, has_files, joined_file_path, snapshot};
use crate::{inspect, model::*, service::verify_volume, storage};
use ring::digest::{Context, SHA256};
use rusqlite::params;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT, FileBasicInfo,
        GetFileInformationByHandleEx,
    },
};

#[derive(Default)]
pub struct Progress {
    cancelled: AtomicBool,
    query: OnceLock<rusqlite::InterruptHandle>,
    pub examined: AtomicU64,
    pub bytes_read: AtomicU64,
    pub cache_hits: AtomicU64,
    pub verifying: OnceLock<(Instant, u64, u64)>,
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
    pub cache_hits: u64,
    pub bytes_read: u64,
    pub cache_failed: bool,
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

type Digest = [u8; 32];
const SEGMENT: u64 = 64 * 1024;
const SAMPLE_BYTES: u64 = 3 * SEGMENT;

#[derive(PartialEq)]
struct Stamp {
    identity: String,
    size: u64,
    modified: u64,
    changed: Option<i64>,
}

fn times(file: &File, size: u64) -> Option<(u64, Option<i64>)> {
    let meta = file.metadata().ok()?;
    if !local_file(&meta, size) {
        return None;
    }
    // 修改时间可被同步工具还原，因此同时检查文件系统维护的变更时间。取不到时不复用缓存。
    let mut basic = FILE_BASIC_INFO::default();
    let changed = unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .is_ok()
        && basic.ChangeTime > 0;
    Some((meta.last_write_time(), changed.then_some(basic.ChangeTime)))
}

fn open_file(path: &Path, size: u64) -> Option<(File, Stamp)> {
    if storage::has_reparse_ancestor(path.parent()?)
        || !local_file(&fs::symlink_metadata(path).ok()?, size)
    {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL).0)
        .open(path)
        .ok()?;
    let (modified, changed) = times(&file, size)?;
    let identity = storage::payload_id(&file).ok()?;
    Some((
        file,
        Stamp {
            identity,
            size,
            modified,
            changed,
        },
    ))
}

pub(super) fn read_settings(path: &Path, size: u64, modified: u64) -> Option<Vec<u8>> {
    let (mut file, stamp) = open_file(path, size)?;
    if stamp.modified.checked_sub(116_444_736_000_000_000)? / 10_000 != modified {
        return None;
    }
    let mut data = vec![0; usize::try_from(size).ok()?];
    file.read_exact(&mut data).ok()?;
    (times(&file, size)? == (stamp.modified, stamp.changed)).then_some(data)
}

fn fingerprint(
    file: &mut File,
    stamp: &Stamp,
    sample: bool,
    buffer: &mut [u8],
    progress: &Progress,
) -> Option<Digest> {
    let mut hash = Context::new(&SHA256);
    let mut read = |file: &mut File, mut remaining: u64| {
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
        Some(())
    };
    if sample {
        let tail = stamp.size - SEGMENT;
        for offset in [0, tail / 2, tail] {
            file.seek(SeekFrom::Start(offset)).ok()?;
            read(file, SEGMENT)?;
        }
    } else {
        read(file, stamp.size)?;
    }
    if times(file, stamp.size)? != (stamp.modified, stamp.changed) {
        return None;
    }
    hash.finish().as_ref().try_into().ok()
}

struct Candidate {
    path: String,
    stamp: Stamp,
    sample: Digest,
    full: Option<Digest>,
    cached: bool,
}

struct Cache<'a> {
    db: &'a Db,
    snapshot: &'a Snapshot,
    pending: Vec<Candidate>,
    failed: bool,
}

impl Cache<'_> {
    fn save(&mut self, item: Candidate) {
        if self.failed || item.cached || item.stamp.changed.is_none() {
            return;
        }
        self.pending.push(item);
        if self.pending.len() >= 1024 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        // 通过已有写队列批量提交，文件读取期间不持有写锁。缓存写入失败不丢弃核验结果。
        let entries = std::mem::take(&mut self.pending);
        let id = self.snapshot.id;
        let volume = self.snapshot.volume_id.clone();
        self.failed = self
            .db
            .write_task(move |conn| {
                let tx = conn.transaction()?;
                {
                    let mut stmt = tx.prepare(
                        "INSERT OR REPLACE INTO main.duplicate_hash
                         (volume,identity,snapshot,bytes,modified,changed,sample,sha256)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                    )?;
                    for item in entries {
                        let stamp = item.stamp;
                        stmt.execute(params![
                            volume,
                            stamp.identity,
                            id,
                            stamp.size,
                            stamp.modified,
                            stamp.changed,
                            item.sample,
                            item.full
                        ])?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .is_err();
    }
}

fn sample_file(
    path: &str,
    size: u64,
    seen: &mut HashSet<String>,
    lookup: &mut rusqlite::Statement<'_>,
    volume: &str,
    buffer: &mut [u8],
    progress: &Progress,
) -> Option<Candidate> {
    let (mut file, stamp) = open_file(Path::new(path), size)?;
    // 同一文件的硬链接只核验一次，避免把别名计作多份数据。
    if seen.contains(&stamp.identity) {
        return None;
    }
    let small = size <= SAMPLE_BYTES;
    let cached = stamp.changed.and_then(|changed| {
        lookup
            .query_row(
                params![stamp.identity, size, stamp.modified, changed, volume],
                |row| Ok((row.get::<_, Digest>(0)?, row.get::<_, Option<Digest>>(1)?)),
            )
            .ok()
    });
    let (sample, full) = if let Some(pair) = cached {
        pair
    } else {
        let hash = fingerprint(&mut file, &stamp, !small, buffer, progress)?;
        (hash, small.then_some(hash))
    };
    seen.insert(stamp.identity.clone());
    Some(Candidate {
        path: path.to_owned(),
        stamp,
        sample,
        full,
        cached: cached.is_some(),
    })
}

fn verify_files(pending: &mut [Candidate], progress: &Progress) {
    if pending.is_empty() {
        return;
    }
    let bytes = pending
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.stamp.size));
    let _ = progress
        .verifying
        .set((Instant::now(), progress.bytes_read.load(Relaxed), bytes));
    // 最多两个线程并行读取，避免机械硬盘同时在大量文件间寻道。
    let workers = pending.len().min(2);
    let queue = Mutex::new(pending.iter_mut());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let mut buffer = vec![0; 256 * 1024];
                while !progress.cancelled() {
                    let Some(item) = queue.lock().unwrap().next() else {
                        break;
                    };
                    // 两阶段之间会关闭句柄，重新打开时必须确认仍是同一版本的文件。
                    if let Some((mut file, stamp)) =
                        open_file(Path::new(&item.path), item.stamp.size)
                        && stamp == item.stamp
                    {
                        item.full = fingerprint(&mut file, &stamp, false, &mut buffer, progress);
                        item.cached = false;
                    }
                }
            });
        }
    });
}

pub fn scan(db: &Db, id: i64, minimum: u64, progress: &Progress) -> Result<Option<Report>> {
    // 文件读取可能持续很久，独立只读连接避免占用快照服务的工作队列。
    let conn = &super::open_readonly(&db.home)?;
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
    // 全部非空文件需要读取文件名，独立库按父目录索引逐行回表比顺序读取更慢。
    let scan = if large.is_empty() && schema != "main" {
        "NOT INDEXED"
    } else {
        ""
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT f.bytes,f.name,d.native,f.parent_id FROM {schema}.file f {scan}
         LEFT JOIN {schema}.directory d ON d.snapshot=f.snapshot AND d.id=f.parent_id
         WHERE f.snapshot=?1 AND f.bytes>=?2 {large} AND f.bytes IN (
             SELECT f.bytes FROM {schema}.file f WHERE f.snapshot=?1 AND f.bytes>=?2 {large}
             GROUP BY f.bytes HAVING count(*)>1)
         ORDER BY f.bytes DESC,f.name COLLATE NOCASE,f.rowid"
    ))?;
    // 全盘分组可能在返回首行前耗时数秒，取消时直接中断这个专用连接。
    progress.query.get_or_init(|| conn.get_interrupt_handle());
    let mut rows = stmt.query(params![id, minimum.max(1)])?;
    let mut buffer = vec![0; SEGMENT as usize];
    let mut report = Report::default();
    let mut seen = HashSet::new();
    let mut samples = HashMap::<Digest, Vec<Candidate>>::new();
    let mut verified = HashMap::<(u64, Digest), Vec<String>>::new();
    let mut pending = Vec::new();
    let mut size = 0;
    let mut lookup = conn.prepare(
        "SELECT sample,sha256 FROM main.duplicate_hash
         WHERE identity=?1 AND bytes=?2 AND modified=?3 AND changed=?4 AND volume=?5",
    )?;
    let mut cache = Cache {
        db,
        snapshot: &info,
        pending: Vec::new(),
        failed: false,
    };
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
            // 同一大小的所有文件都到齐后再淘汰单例，避免漏掉跨批次的副本。
            for (_, items) in samples.drain() {
                let multiple = items.len() > 1;
                for mut item in items {
                    if multiple {
                        if let Some(hash) = item.full {
                            verified
                                .entry((size, hash))
                                .or_default()
                                .push(std::mem::take(&mut item.path));
                        } else {
                            pending.push(item);
                            continue;
                        }
                    }
                    if item.cached {
                        progress.cache_hits.fetch_add(1, Relaxed);
                    }
                    report.checked += 1;
                    cache.save(item);
                }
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
            && let Some(item) = sample_file(
                text,
                size,
                &mut seen,
                &mut lookup,
                &info.volume_id,
                &mut buffer,
                progress,
            )
        {
            samples
                .entry(item.sample)
                .or_insert_with(|| Vec::with_capacity(1))
                .push(item);
        } else {
            report.skipped += 1;
        }
    }
    drop(rows);
    cache.flush();
    verify_files(&mut pending, progress);
    verify_volume(&info)?;
    for mut item in pending {
        if let Some(hash) = item.full {
            verified
                .entry((item.stamp.size, hash))
                .or_default()
                .push(std::mem::take(&mut item.path));
            report.checked += 1;
            cache.save(item);
        } else {
            report.skipped += 1;
        }
    }
    cache.flush();
    if progress.cancelled() {
        return Ok(None);
    }
    report.cache_failed = cache.failed;
    report.cache_hits = progress.cache_hits.load(Relaxed);
    report.bytes_read = progress.bytes_read.load(Relaxed);
    for ((bytes, _), mut paths) in verified {
        if paths.len() > 1 {
            paths.sort_unstable();
            let group = Group { bytes, paths };
            report.extra_bytes += group.extra_bytes();
            report.groups.push(group);
        }
    }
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
    let size: u64 = 8 << 20;
    let dir = NativeRow {
        path: home.0.clone(),
        bytes: Some(5 * size as i64),
        attributes: None,
        modified: Some(2),
    };
    insert(&mut conn, id, prepare(scope, vec![dir], &rules, &[])?)?;
    let names = [
        "a.bin", "b.txt", "end", "middle", "outside", "link", "missing",
    ];
    let rows = names.map(|name| StoredFile {
        parent_id: Some(1),
        name: name.into(),
        bytes: Some(size as i64),
        modified: Some(1),
        attrs: None,
    });
    insert_files(&mut conn, id, &rows, true)?;
    let small = ["small-a", "small-b"].map(|name| StoredFile {
        parent_id: Some(1),
        name: name.into(),
        bytes: Some(SAMPLE_BYTES as i64),
        modified: Some(1),
        attrs: None,
    });
    insert_files(&mut conn, id, &small, true)?;
    finish(&mut conn, id, "complete")?;
    drop(conn);
    let mut content = vec![42_u8; size as usize];
    for entry in small {
        fs::write(home.0.join(entry.name), &content[..SAMPLE_BYTES as usize])?;
    }
    fs::write(home.0.join("a.bin"), &content)?;
    let b = home.0.join("b.txt");
    fs::write(&b, &content)?;
    for (name, offset) in [
        ("end", size - 1),
        ("middle", size / 2),
        ("outside", size / 4),
    ] {
        content[offset as usize] = 43;
        fs::write(home.0.join(name), &content)?;
        content[offset as usize] = 42;
    }
    fs::hard_link(home.0.join("a.bin"), home.0.join("link"))?;
    let db = Db::open(home.0.clone())?;
    let report = scan(&db, id, 1 << 20, &Progress::default())?.unwrap();
    assert_eq!(
        (report.checked, report.skipped, report.extra_bytes),
        (5, 2, size as u128)
    );
    assert_eq!(report.groups.len(), 1);
    assert_eq!(
        report.groups[0].paths,
        ["a.bin", "b.txt"].map(|s| home.0.join(s).to_string_lossy().into_owned())
    );
    // 未采样区域不同的文件必须完整读取，只有中间或末尾不同的文件可以提前排除。
    assert_eq!(report.bytes_read, 5 * SAMPLE_BYTES + 3 * size);
    assert!(!report.cache_failed);
    drop(db);
    let db = Db::open(home.0.clone())?;
    let run = || scan(&db, id, 1 << 20, &Progress::default()).map(Option::unwrap);
    let warm = run()?;
    assert_eq!((warm.bytes_read, warm.cache_hits), (0, 5));
    assert_eq!(warm.groups[0].paths, report.groups[0].paths);
    let all = scan(&db, id, 1, &Progress::default())?.unwrap();
    assert_eq!((all.groups.len(), all.bytes_read), (2, 2 * SAMPLE_BYTES));

    // 模拟同步软件在等长覆盖后还原修改时间。变更时间仍能让旧缓存失效。
    let modified = fs::metadata(&b)?.modified()?;
    std::thread::sleep(std::time::Duration::from_millis(30));
    content[size as usize / 4] = 44;
    fs::write(&b, &content)?;
    OpenOptions::new()
        .write(true)
        .open(&b)?
        .set_modified(modified)?;
    let changed = run()?;
    assert!(changed.groups.is_empty());
    assert_eq!(
        (changed.cache_hits, changed.bytes_read),
        (4, SAMPLE_BYTES + size)
    );

    // 原来仅缓存采样的单例遇到新副本，两份文件都需要完整核验。
    content[size as usize / 4] = 42;
    content[size as usize - 1] = 43;
    fs::write(&b, &content)?;
    let paired = run()?;
    assert_eq!(paired.groups.len(), 1);
    assert_eq!(paired.bytes_read, SAMPLE_BYTES + 2 * size);
    assert!(
        scan(&db, id, 10 << 20, &Progress::default())?
            .unwrap()
            .groups
            .is_empty()
    );
    let progress = Progress::default();
    progress.cancel();
    assert!(scan(&db, id, 1, &progress)?.is_none());
    db.call(super::clear)?;
    let count: i64 =
        db.read(|c| Ok(c.query_row("SELECT count(*) FROM duplicate_hash", [], |r| r.get(0))?))?;
    assert_eq!(count, 0);
    Ok(())
}
