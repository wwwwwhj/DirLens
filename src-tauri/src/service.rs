use crate::{
    cleanup_exec::{self, CleanupResult},
    cleanup_plan::CleanupPlan,
    db::{self, Db},
    everything::{BATCH, Batch, Everything, FIRST_BATCH},
    model::*,
    rules::Rules,
    software::{self, Catalog},
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use windows::{
    Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    },
    core::PCWSTR,
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: u32,
    pub kind: &'static str,
    pub state: &'static str,
    pub started: u64,
    pub finished: Option<u64>,
    pub snapshot_id: Option<i64>,
    pub scope: Option<String>,
    pub downloaded: u32,
    pub listed_total: Option<u32>,
    pub first_batch_ms: Option<u64>,
    pub error: Option<Error>,
}
struct Active {
    view: Job,
    cancel: Arc<AtomicBool>,
    cleanup: Option<CleanupResult>,
}
#[derive(Default)]
struct Queue {
    next: u32,
    items: VecDeque<Active>,
}
#[derive(Clone)]
pub struct Service {
    pub db: Db,
    pub sdk: Everything,
    queue: Arc<Mutex<Queue>>,
    catalog: Arc<Mutex<Arc<Catalog>>>,
    _lock: Arc<File>,
    fixture: bool,
    root: PathBuf,
}
impl Service {
    pub fn new(root: PathBuf, dll: PathBuf, fixture: bool) -> Result<Self> {
        fs::create_dir_all(&root)?;
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(root.join("session.lock"))
            .map_err(|e| {
                Error::new(
                    "app_lock",
                    format!("本地数据目录无法独占，请检查是否已经打开应用 ({e})"),
                )
            })?;
        let service = Self {
            db: Db::open(root.join("analysis"))?,
            sdk: Everything::spawn(dll),
            queue: Default::default(),
            catalog: Default::default(),
            _lock: Arc::new(lock),
            fixture,
            root,
        };
        if !fixture {
            // Resolve software evidence during WebView startup so the first inventory can reuse it.
            let service = service.clone();
            std::thread::spawn(move || service.catalog());
        }
        Ok(service)
    }
    pub fn provider(&self) -> ProviderStatus {
        if self.fixture {
            let mut status = ProviderStatus::new("fixture");
            status.folder_size = Some(false);
            status.file_size = Some(true);
            status
        } else {
            self.sdk.status()
        }
    }
    fn reserve(&self, kind: &'static str, scope: Option<String>) -> Result<(u32, Arc<AtomicBool>)> {
        let mut queue = self.queue.lock().expect("job lock");
        if queue.items.iter().any(|j| j.view.finished.is_none()) {
            return Err(Error::new("job_busy", "已有后台任务，请等待或取消"));
        }
        queue.next = queue
            .next
            .checked_add(1)
            .ok_or_else(|| Error::new("limits", "任务 ID 已达上限"))?;
        let id = queue.next;
        let cancel = Arc::new(AtomicBool::new(false));
        queue.items.push_front(Active {
            view: Job {
                id,
                kind,
                state: "running",
                started: now(),
                finished: None,
                snapshot_id: None,
                scope,
                downloaded: 0,
                listed_total: None,
                first_batch_ms: None,
                error: None,
            },
            cancel: cancel.clone(),
            cleanup: None,
        });
        queue.items.truncate(16);
        Ok((id, cancel))
    }
    fn update(&self, id: u32, update: impl FnOnce(&mut Job)) {
        if let Some(job) = self
            .queue
            .lock()
            .expect("job lock")
            .items
            .iter_mut()
            .find(|j| j.view.id == id)
        {
            update(&mut job.view);
        }
    }
    pub fn job(&self, id: u32) -> Result<Job> {
        self.queue
            .lock()
            .expect("job lock")
            .items
            .iter()
            .find(|j| j.view.id == id)
            .map(|j| j.view.clone())
            .ok_or_else(|| Error::new("job_missing", "任务记录不可用"))
    }
    pub fn cancel(&self, id: u32) -> Result<Job> {
        let mut queue = self.queue.lock().expect("job lock");
        let job = queue
            .items
            .iter_mut()
            .find(|j| j.view.id == id)
            .ok_or_else(|| Error::new("job_missing", "任务记录不可用"))?;
        if job.view.finished.is_none() && job.view.state != "publishing" {
            job.cancel.store(true, Ordering::Release);
            job.view.state = "cancelling";
        }
        Ok(job.view.clone())
    }
    pub fn start_cleanup(&self, plan: Arc<CleanupPlan>) -> Result<u32> {
        if self.fixture {
            return Err(Error::new("cleanup_fixture", "合成快照不支持回收操作"));
        }
        let (id, cancel) = self.reserve("cleanup", None)?;
        self.update(id, |job| {
            job.snapshot_id = Some(plan.snapshot_id);
            job.listed_total = Some(plan.items.len() as u32);
        });
        let service = self.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("cleanup-sta".into())
            .spawn(move || {
                let result = cleanup_exec::run(&service.db, &plan, &cancel, |done| {
                    service.update(id, |job| job.downloaded = done)
                });
                let status = cleanup_exec::job_outcome(&result);
                if let Some(job) = service
                    .queue
                    .lock()
                    .expect("job lock")
                    .items
                    .iter_mut()
                    .find(|job| job.view.id == id)
                {
                    job.cleanup = Some(result);
                }
                service.complete(id, status);
            })
        {
            let error = Error::new("cleanup_init", error.to_string());
            self.complete(id, Err(error.clone()));
            return Err(error);
        }
        Ok(id)
    }
    pub fn cleanup_result(&self, id: u32) -> Result<CleanupResult> {
        let queue = self.queue.lock().expect("job lock");
        let job = queue
            .items
            .iter()
            .find(|job| job.view.id == id && job.view.kind == "cleanup")
            .ok_or_else(|| Error::new("job_missing", "清理任务记录不可用"))?;
        job.cleanup
            .clone()
            .ok_or_else(|| Error::new("cleanup_pending", "清理结果尚未生成"))
    }
    pub fn during_annotation<T>(&self, save: impl FnOnce() -> Result<T>) -> Result<T> {
        let queue = self.queue.lock().expect("job lock");
        if queue
            .items
            .iter()
            .any(|item| item.view.finished.is_none() && item.view.kind == "cleanup")
        {
            return Err(Error::new("job_busy", "请等待回收任务结束后再修改标注"));
        }
        save()
    }
    pub fn start(&self, scope: &str) -> Result<u32> {
        let scope = checked_scope(scope)?;
        let (id, cancel) = self.reserve("inventory", Some(scope.clone()))?;
        let svc = self.clone();
        std::thread::spawn(move || {
            let clock = Instant::now();
            let result = svc.inventory(id, &scope, &cancel, clock);
            let state = match &result {
                Ok(()) => "complete",
                Err(e) if e.code.starts_with("cancelled") => "cancelled",
                Err(e) if matches!(e.code, "collection_changed" | "inventory_limit") => "partial",
                Err(_) => "failed",
            };
            let result = if let Ok(job) = svc.job(id)
                && let Some(snapshot_id) = job.snapshot_id
            {
                let publish_state = if state == "complete" && !svc.begin_publish(id, &cancel) {
                    "cancelled"
                } else {
                    state
                };
                let finish = svc
                    .db
                    .call(move |conn| db::finish(conn, snapshot_id, publish_state));
                match finish {
                    Ok(_) if publish_state == "cancelled" && result.is_ok() => {
                        Err(Error::new("cancelled_between_batches", "发布前已停止采集"))
                    }
                    Ok(_) => result,
                    Err(e) => {
                        let _ = svc
                            .db
                            .call(move |conn| db::finish(conn, snapshot_id, "failed"));
                        Err(e)
                    }
                }
            } else {
                result
            };
            svc.complete(id, result);
        });
        Ok(id)
    }
    fn begin_publish(&self, id: u32, cancel: &AtomicBool) -> bool {
        let mut queue = self.queue.lock().expect("job lock");
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        if let Some(job) = queue.items.iter_mut().find(|j| j.view.id == id) {
            job.view.state = "publishing";
        }
        true
    }
    fn complete(&self, id: u32, result: Result<()>) {
        self.update(id, |job| {
            job.state = match &result {
                Ok(()) => "complete",
                Err(e) if e.code.starts_with("cancelled") => "cancelled",
                Err(e) if matches!(e.code, "collection_changed" | "inventory_limit") => "partial",
                Err(_) => "failed",
            };
            job.finished = Some(now());
            job.error = result.err();
        });
        if let Ok(job) = self.job(id) {
            self.log(&job);
        }
    }
    fn inventory(
        &self,
        id: u32,
        scope: &str,
        cancel: &Arc<AtomicBool>,
        clock: Instant,
    ) -> Result<()> {
        let status = self.provider();
        if !matches!(status.state, "ready" | "fixture") {
            return Err(status
                .error
                .unwrap_or_else(|| Error::new("provider_not_ready", status.state)));
        }
        let size = status.folder_size == Some(true);
        let attrs = status.attributes == Some(true);
        let source = if self.fixture {
            "测试数据（合成）"
        } else {
            db::SOURCE
        };
        let volume = if self.fixture {
            fixture_drive(scope)
        } else {
            drive_info(scope)
        };
        let snapshot = self
            .db
            .call(move |conn| db::begin(conn, &volume.scope, source, size, attrs, Some(&volume)))?;
        self.update(id, |job| job.snapshot_id = Some(snapshot));
        let catalog = self.catalog();
        let rules = Rules::load(&catalog)?;
        let mut offset = 0;
        let mut expected = None;
        let mut changed = false;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(Error::new("cancelled_between_batches", "已停止后续批次"));
            }
            let batch = if self.fixture {
                fixture(scope, offset)
            } else {
                self.sdk
                    .query(Path::new(scope), offset, size, attrs, cancel.clone())?
            };
            changed |= expected.is_some_and(|value| value != batch.total);
            expected = Some(batch.total);
            let prepared = db::prepare(scope, batch.rows, &rules, &self.root)?;
            let duplicate_possible = prepared.len() as u32;
            let added = self
                .db
                .call(move |conn| db::insert(conn, snapshot, prepared))?;
            changed |= added != duplicate_possible;
            offset += batch.received;
            self.update(id, |job| {
                job.downloaded = offset;
                job.listed_total = Some(batch.total);
                if added > 0 && job.first_batch_ms.is_none() {
                    job.first_batch_ms = Some(clock.elapsed().as_millis() as u64);
                }
            });
            if batch.received == 0 || offset >= batch.total {
                return if changed || offset < batch.total {
                    Err(Error::new(
                        "collection_changed",
                        "查询分页期间索引结果发生变化，保留为部分数据",
                    ))
                } else {
                    Ok(())
                };
            }
            if offset >= db::MAX_ROWS {
                return Err(Error::new(
                    "inventory_limit",
                    "达到本次目录导入预算，保留为部分数据",
                ));
            }
        }
    }
    pub fn drives(&self) -> Vec<DriveInfo> {
        if self.fixture {
            return vec![fixture_drive("C:\\")];
        }
        logical_drives()
    }
    pub fn directory_files(
        &self,
        id: i64,
        node: Option<i64>,
        sort: FileSort,
        offset: u32,
        limit: u32,
    ) -> Result<FilePage> {
        if !(1..=200).contains(&limit) {
            return Err(Error::new("limits", "每页文件数必须在 1 到 200 之间"));
        }
        let path = self
            .db
            .call(move |conn| db::directory_path(conn, id, node))?;
        let batch = if self.fixture {
            let mut rows = fixture_files(&path);
            if matches!(sort, FileSort::SizeDesc) {
                rows.sort_by_key(|row| std::cmp::Reverse(row.bytes));
            }
            let total = rows.len() as u32;
            let rows: Vec<_> = rows
                .into_iter()
                .skip(offset as usize)
                .take(limit as usize)
                .collect();
            Batch {
                received: rows.len() as u32,
                total,
                rows,
            }
        } else {
            self.sdk.query_direct_files(
                &path,
                sort,
                offset,
                limit,
                Arc::new(AtomicBool::new(false)),
            )?
        };
        let catalog = self.catalog();
        let rules = Rules::load(&catalog)?;
        batch.file_page(&path, offset, |path, attrs| rules.explain_file(path, attrs))
    }
    pub fn start_rollup(&self, snapshot_id: i64) -> Result<u64> {
        let info = self.db.call(move |conn| db::snapshot(conn, snapshot_id))?;
        if info.state != "complete" || info.size_source == "everything_folder_index" {
            return Err(Error::new(
                "rollup_snapshot",
                "仅可汇总无目录大小索引的完整快照",
            ));
        }
        checked_scope(&info.scope)?;
        let (id, cancel) = self.reserve("rollup", Some(info.scope.clone()))?;
        self.update(id, |job| job.snapshot_id = Some(snapshot_id));
        let svc = self.clone();
        std::thread::spawn(move || {
            let result = svc.rollup(id, info, &cancel);
            svc.complete(id, result);
        });
        Ok(u64::from(id))
    }
    fn rollup(&self, id: u32, info: Snapshot, cancel: &Arc<AtomicBool>) -> Result<()> {
        let status = self.provider();
        if !self.fixture && (status.state != "ready" || status.file_size != Some(true)) {
            return Err(status.error.unwrap_or_else(|| {
                Error::new("file_size_not_indexed", "Everything 文件大小索引不可用")
            }));
        }
        let snapshot_id = info.id;
        let mut sizes = self
            .db
            .call(move |conn| db::rollup_targets(conn, snapshot_id))?;
        let clock = Instant::now();
        let mut offset = 0;
        let mut expected = None;
        let mut last = None;
        loop {
            check_rollup_cancel(cancel)?;
            let batch = if self.fixture {
                let root = Path::new(&info.scope);
                let mut rows = fixture_files(root);
                rows.extend(fixture_files(&root.join("合成测试目录 000000")));
                rows.extend(fixture_files(&root.join("合成测试目录 000002")));
                let total = rows.len() as u32;
                Batch {
                    rows,
                    received: total,
                    total,
                }
            } else {
                self.sdk.query_rollup(&info.scope, offset, cancel.clone())?
            };
            if expected.is_some_and(|total| total != batch.total)
                || batch.received != BATCH.min(batch.total.saturating_sub(offset))
            {
                return Err(Error::new("collection_changed", "文件索引分页期间发生变化"));
            }
            expected = Some(batch.total);
            for row in batch.rows {
                check_rollup_cancel(cancel)?;
                if last.as_ref() == Some(&row.path) {
                    return Err(Error::new(
                        "collection_changed",
                        "文件索引分页返回了重复结果",
                    ));
                }
                add_file_size(&info.scope, &mut sizes, &row)?;
                last = Some(row.path);
            }
            offset += batch.received;
            self.update(id, |job| {
                job.downloaded = offset;
                job.listed_total = expected;
                job.first_batch_ms
                    .get_or_insert_with(|| clock.elapsed().as_millis() as u64);
            });
            if offset >= batch.total {
                break;
            }
        }
        let svc = self.clone();
        let cancel = cancel.clone();
        self.db.call(move |conn| {
            if !svc.begin_publish(id, &cancel) {
                return check_rollup_cancel(&cancel);
            }
            db::publish_rollup(conn, snapshot_id, info.revision, sizes)
        })
    }
    pub fn refresh_catalog(&self) -> Result<u32> {
        let (id, cancel) = self.reserve("software", None)?;
        let svc = self.clone();
        std::thread::spawn(move || {
            let catalog = software::collect();
            if svc.begin_publish(id, &cancel) {
                *svc.catalog.lock().expect("software lock") = Arc::new(catalog);
                svc.complete(id, Ok(()));
            } else {
                svc.complete(
                    id,
                    Err(Error::new(
                        "cancelled_between_batches",
                        "盘点完成后丢弃了结果",
                    )),
                );
            }
        });
        Ok(id)
    }
    pub fn catalog(&self) -> Arc<Catalog> {
        let mut guard = self.catalog.lock().expect("software lock");
        if guard.observed == 0 {
            *guard = Arc::new(software::collect());
        }
        guard.clone()
    }
    pub fn data_status(&self) -> AppData {
        let bytes = |path: &Path| fs::metadata(path).map_or(0, |info| info.len());
        let cache = [
            "inventory.sqlite3",
            "inventory.sqlite3-wal",
            "inventory.sqlite3-shm",
        ]
        .iter()
        .map(|name| bytes(&self.db.home.join(name)))
        .sum::<u64>();
        let log = ["activity.log", "activity.previous.log"]
            .iter()
            .map(|name| bytes(&self.root.join(name)))
            .sum::<u64>();
        let (total, complete) = own_bytes(&self.root, 20000);
        AppData {
            path: self.root.to_string_lossy().into_owned(),
            cache_bytes: cache.to_string(),
            log_bytes: log.to_string(),
            managed_bytes: total.to_string(),
            complete,
        }
    }
    pub fn clear(&self) -> Result<()> {
        let queue = self.queue.lock().expect("job lock");
        if queue.items.iter().any(|j| j.view.finished.is_none()) {
            return Err(Error::new("job_busy", "后台任务结束后可清除分析缓存"));
        }
        self.db.call(db::clear)
    }
    fn log(&self, job: &Job) {
        let log = self.root.join("activity.log");
        if fs::metadata(&log).is_ok_and(|m| m.len() > 128 * 1024) {
            let previous = self.root.join("activity.previous.log");
            if previous.exists() && fs::remove_file(&previous).is_err() {
                return;
            }
            if fs::rename(&log, previous).is_err() {
                return;
            }
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log) {
            let _ = writeln!(
                f,
                "{} job={} state={} elapsed_ms={} processed={} code={}",
                now(),
                job.kind,
                job.state,
                job.finished.unwrap_or(job.started) - job.started,
                job.downloaded,
                job.error.as_ref().map_or("-", |e| e.code)
            );
        }
    }
}
fn check_rollup_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        return Err(Error::new(
            "cancelled_between_batches",
            "已停止文件大小汇总",
        ));
    }
    Ok(())
}

fn add_file_size(scope: &str, sizes: &mut db::RollupSizes, row: &NativeRow) -> Result<()> {
    if !in_scope(scope, &row.path) || row.path.file_name().is_none() {
        return Err(Error::new("sdk_scope", "SDK 返回了卷范围以外的文件"));
    }
    for parent in row.path.ancestors().skip(1) {
        if let Some((_, total)) = sizes.get_mut(parent) {
            *total = match total.zip(row.bytes) {
                Some((sum, bytes)) => Some(sum.checked_add(bytes).ok_or_else(|| {
                    Error::new("size_overflow", "目录汇总大小超出 SQLite 整数范围")
                })?),
                None => None,
            };
        }
    }
    Ok(())
}

fn logical_drives() -> Vec<DriveInfo> {
    let mask = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| drive_info(&format!("{}:\\", char::from(letter))))
        .collect()
}

fn drive_info(scope: &str) -> DriveInfo {
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    let root: Vec<_> = std::ffi::OsStr::new(scope)
        .encode_wide()
        .chain([0])
        .collect();
    let ptr = PCWSTR(root.as_ptr());
    let drive_type = match unsafe { GetDriveTypeW(ptr) } {
        DRIVE_FIXED => "fixed",
        DRIVE_REMOVABLE => "removable",
        DRIVE_REMOTE => "network",
        _ => "other",
    };
    let mut label = [0; 261];
    let label = if unsafe { GetVolumeInformationW(ptr, Some(&mut label), None, None, None, None) }
        .is_ok()
    {
        let len = label
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(label.len());
        String::from_utf16_lossy(&label[..len])
    } else {
        String::new()
    };
    let (mut total, mut free) = (0, 0);
    let capacity =
        unsafe { GetDiskFreeSpaceExW(ptr, None, Some(&mut total), Some(&mut free)) }.is_ok();
    DriveInfo {
        scope: scope.to_owned(),
        letter: scope[..1].to_owned(),
        label,
        drive_type,
        total_bytes: capacity.then(|| total.to_string()),
        free_bytes: capacity.then(|| free.to_string()),
        used_bytes: capacity
            .then(|| total.checked_sub(free))
            .flatten()
            .map(|bytes| bytes.to_string()),
    }
}

fn fixture_drive(scope: &str) -> DriveInfo {
    DriveInfo {
        scope: scope.to_owned(),
        letter: scope[..1].to_owned(),
        label: "合成测试卷".into(),
        drive_type: "fixed",
        total_bytes: Some("1000000000000".into()),
        free_bytes: Some("600000000000".into()),
        used_bytes: Some("400000000000".into()),
    }
}

fn fixture_files(dir: &Path) -> Vec<NativeRow> {
    if dir.file_name().and_then(|name| name.to_str()) == Some("合成测试目录 000002") {
        return (0..105)
            .map(|i| NativeRow {
                path: dir.join(format!("历史记录 {i:03}.log")),
                bytes: Some((i + 1) * 1024),
                attributes: Some(0x20),
            })
            .collect();
    }
    if dir.parent().is_some()
        && dir.file_name().and_then(|name| name.to_str()) != Some("合成测试目录 000000")
    {
        return Vec::new();
    }
    [("a.txt", 512), ("b.bin", 4096), ("c.log", 1024)]
        .into_iter()
        .map(|(name, bytes)| NativeRow {
            path: dir.join(name),
            bytes: Some(bytes),
            attributes: Some(0x20),
        })
        .collect()
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppData {
    pub path: String,
    pub cache_bytes: String,
    pub log_bytes: String,
    pub managed_bytes: String,
    pub complete: bool,
}
fn own_bytes(root: &Path, budget: usize) -> (u64, bool) {
    use std::os::windows::fs::MetadataExt;
    let mut paths = vec![root.to_owned()];
    let (mut total, mut count, mut complete) = (0, 0, true);
    while let Some(path) = paths.pop() {
        let Ok(entries) = fs::read_dir(path) else {
            complete = false;
            continue;
        };
        for entry in entries {
            count += 1;
            if count > budget {
                return (total, false);
            }
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                complete = false;
                continue;
            };
            if meta.file_attributes() & 0x400 != 0 {
                complete = false;
                continue;
            }
            if meta.is_dir() {
                paths.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    (total, complete)
}
fn fixture(scope: &str, offset: u32) -> Batch {
    let total = 100_000;
    let received = if offset == 0 { FIRST_BATCH } else { BATCH }.min(total - offset);
    let rows = (offset..offset + received)
        .map(|i| NativeRow {
            path: if (99_870..99_999).contains(&i) {
                PathBuf::from(format!(
                    "{scope}合成测试目录 000000\\子目录 {:03}",
                    i - 99_870
                ))
            } else {
                PathBuf::from(format!("{scope}合成测试目录 {i:06}"))
            },
            bytes: None,
            attributes: None,
        })
        .collect();
    Batch {
        rows,
        received,
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_drive_capacity_and_fixture_capacity_are_consistent() {
        let drives = logical_drives();
        assert!(!drives.is_empty());
        assert_eq!(drive_info("?:\\").total_bytes, None);
        for drive in drives.into_iter().chain([fixture_drive("C:\\")]) {
            assert_eq!(checked_scope(&drive.scope).unwrap(), drive.scope);
            assert_eq!(drive.scope, format!("{}:\\", drive.letter));
            if let (Some(total), Some(free), Some(used)) =
                (drive.total_bytes, drive.free_bytes, drive.used_bytes)
            {
                let parse = |bytes: String| bytes.parse::<u64>().unwrap();
                assert_eq!(parse(total), parse(free) + parse(used));
            }
        }
    }

    #[test]
    fn rollup_preserves_unknowns_and_cancelled_snapshots() {
        let temp = TestDir::new("rollup");
        let svc = Service::new(temp.0.clone(), temp.0.join("missing.dll"), true).unwrap();
        let rows = fixture("C:\\", 0).rows.into_iter().take(2).collect();
        let prepared = db::prepare(
            "C:\\",
            rows,
            &Rules::load(&Catalog::default()).unwrap(),
            &temp.0,
        )
        .unwrap();
        let initial = svc
            .db
            .call(move |conn| {
                let id = db::begin(
                    conn,
                    "C:\\",
                    "fixture",
                    false,
                    false,
                    Some(&fixture_drive("C:\\")),
                )?;
                db::insert(conn, id, prepared)?;
                db::finish(conn, id, "complete")
            })
            .unwrap();
        let id = initial.id;
        let dir = Path::new("C:\\合成测试目录 000000");
        let mut totals = svc
            .db
            .call(move |conn| db::rollup_targets(conn, id))
            .unwrap();
        for (file, bytes) in [
            (r"nested\known.txt", Some(19)),
            ("other.txt", Some(23)),
            ("unknown.txt", None),
        ] {
            add_file_size(
                "C:\\",
                &mut totals,
                &NativeRow {
                    path: dir.join(file),
                    bytes,
                    attributes: None,
                },
            )
            .unwrap();
            let expected = match file {
                r"nested\known.txt" => Some(19),
                "other.txt" => Some(42),
                _ => None,
            };
            assert_eq!(totals[dir].1, expected);
        }
        let (job, cancel) = svc.reserve("rollup", Some(initial.scope.clone())).unwrap();
        assert_eq!(svc.cancel(job).unwrap().state, "cancelling");
        let cancelled = svc.rollup(job, initial.clone(), &cancel);
        assert_eq!(
            cancelled.as_ref().unwrap_err().code,
            "cancelled_between_batches"
        );
        svc.complete(job, cancelled);
        let before = svc.db.call(move |conn| db::snapshot(conn, id)).unwrap();
        assert_eq!(before.revision, initial.revision);
        assert_eq!(before.size_source, "none");

        let (job, cancel) = svc.reserve("rollup", Some(initial.scope.clone())).unwrap();
        svc.rollup(job, initial, &cancel).unwrap();
        let page = svc
            .db
            .call(move |conn| {
                let info = db::snapshot(conn, id)?;
                db::page(conn, id, info.revision, db::View::default(), None, 10)
            })
            .unwrap();
        assert_eq!(page.snapshot.revision, before.revision + 1);
        assert_eq!(page.snapshot.size_source, "everything_file_rollup");
        assert!(page.snapshot.size_indexed);
        assert_eq!(
            page.snapshot.volume_used_bytes.as_deref(),
            Some("400000000000")
        );
        assert_eq!(page.rows[0].bytes.as_deref(), Some("5632"));
        assert_eq!(page.rows[1].bytes.as_deref(), Some("0"));
        assert!(page.rows.iter().all(|row| row.size_state == "rolled_up"));
        assert_eq!(svc.job(job).unwrap().downloaded, 111);
        let files = svc
            .directory_files(id, Some(page.rows[0].id), FileSort::SizeDesc, 1, 1)
            .unwrap();
        assert_eq!(files.rows[0].name, "c.log");
        assert_eq!(files.next_offset, Some(2));
    }
}
