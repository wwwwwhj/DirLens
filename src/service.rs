use crate::{
    db::{self, Db},
    everything::{BATCH, Batch, Everything, FIRST_BATCH},
    growth::{Comparison, HistorySearch, SnapshotRef},
    model::*,
    rules::{self, ExplanationRulesPayload, Rules},
    settings::Store,
    software::{self, Catalog},
    storage::{self, DataDirProposal, StoragePaths},
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        GetVolumeNameForVolumeMountPointW,
    },
    core::PCWSTR,
};

fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

const INVENTORY_OVERLAP: u32 = 32;
pub(crate) const ROLLUP_OVERLAP: u32 = 64;
const ROLLUP_MAX_PAGES: u32 = 4096;
mod cleanup;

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
}
#[derive(Default)]
struct Queue {
    next: u32,
    items: VecDeque<Active>,
    last_emit: Option<Instant>,
}
struct CachedRules {
    catalog: Arc<Catalog>,
    version: u64,
    rules: Arc<Rules>,
}
struct CachedCleanup {
    inputs: db::CleanupInputs,
    catalog: Arc<Catalog>,
    version: u64,
    scan: db::CleanupScan,
}
pub type JobEmitter = Arc<dyn Fn(&Job) + Send + Sync>;

#[derive(Clone)]
pub struct Service {
    pub db: Db,
    pub sdk: Everything,
    pub preferences: Arc<Store>,
    queue: Arc<Mutex<Queue>>,
    admission: Arc<Mutex<()>>,
    catalog: Arc<Mutex<Arc<Catalog>>>,
    catalog_init: Arc<Mutex<()>>,
    rules_cache: Arc<Mutex<Option<CachedRules>>>,
    cleanup_cache: Arc<Mutex<HashMap<i64, CachedCleanup>>>,
    cleanup_db: Arc<Mutex<Option<Db>>>,
    pending_cleanup: Arc<Mutex<Vec<db::stream::Report>>>,
    history: Arc<Mutex<HistorySearch>>,
    approved_data_dir: Arc<Mutex<Option<PathBuf>>>,
    log_lock: Arc<Mutex<()>>,
    emitter: Option<JobEmitter>,
    _app_lock: Arc<File>,
    _data_lock: Arc<File>,
    fixture: bool,
    config_dir: PathBuf,
    data_dir: PathBuf,
    is_default_data_dir: bool,
    migration_notice: Option<String>,
    migration_error: Option<String>,
}
impl Service {
    pub fn recycle(&self, action: crate::recycle::Action) -> Result<crate::recycle::Report> {
        if self.fixture && matches!(action, crate::recycle::Action::Move(_)) {
            return Err(Error::new("fixture", "合成快照仅供预览，不移动本机文件。"));
        }
        crate::recycle::run(&self.config_dir, action)
    }

    #[cfg(test)]
    pub fn new(root: PathBuf, dll: PathBuf, fixture: bool) -> Result<Self> {
        let storage = storage::initialize(root, &[], true, fixture)?;
        Self::with_storage(storage, dll, fixture, None)
    }

    pub fn with_storage(
        storage: StoragePaths,
        dll: PathBuf,
        fixture: bool,
        emitter: Option<JobEmitter>,
    ) -> Result<Self> {
        let db = Db::open(storage.data_dir.join("analysis"))?;
        Ok(Self {
            history: Arc::new(Mutex::new(HistorySearch::new(&db.home))),
            db,
            sdk: if fixture {
                Everything::disconnected()
            } else {
                Everything::spawn(dll)
            },
            preferences: Arc::new(Store::new(storage.data_dir.clone())),
            queue: Default::default(),
            admission: Default::default(),
            catalog: Default::default(),
            catalog_init: Default::default(),
            rules_cache: Default::default(),
            cleanup_cache: Default::default(),
            cleanup_db: Default::default(),
            pending_cleanup: Default::default(),
            approved_data_dir: Default::default(),
            log_lock: Default::default(),
            emitter,
            _app_lock: storage._app_lock,
            _data_lock: storage._data_lock,
            fixture,
            config_dir: storage.config_dir,
            data_dir: storage.data_dir,
            is_default_data_dir: storage.is_default_data_dir,
            migration_notice: storage.notice,
            migration_error: storage.error,
        })
    }
    pub fn provider(&self) -> ProviderStatus {
        if self.fixture {
            let mut status = ProviderStatus::new("fixture");
            status.folder_size = Some(false);
            status.file_size = Some(true);
            status.date_modified = Some(true);
            status
        } else {
            self.sdk.status()
        }
    }
    fn spawn_job(&self, id: u32, name: &str, work: impl FnOnce() + Send + 'static) -> Result<()> {
        let service = self.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
                    // panic 会跳过 inventory 的正常收尾。先释放快照，再对外报告任务结束。
                    if let Ok(job) = service.job(id)
                        && job.kind == "inventory"
                        && let Some(snapshot) = job.snapshot_id
                    {
                        let _ = service
                            .db
                            .write_task(move |conn| db::finish(conn, snapshot, "failed"));
                    }
                    service.complete(id, Err(Error::new("job_failed", "后台任务异常中止")));
                }
            })
            .map_err(|error| {
                let error = Error::from(error);
                self.complete(id, Err(error.clone()));
                error
            })?;
        Ok(())
    }
    fn emit_job(&self, job: &Job) {
        if let Some(emit) = &self.emitter {
            emit(job);
        }
    }
    fn reserve(&self, kind: &'static str, scope: Option<String>) -> Result<(u32, Arc<AtomicBool>)> {
        let _gate = lock_or_recover(&self.admission);
        let (id, cancel, view) = {
            let mut queue = lock_or_recover(&self.queue);
            if queue.items.iter().any(|j| j.view.finished.is_none()) {
                return Err(Error::new("job_busy", "已有后台任务，请等待或取消"));
            }
            queue.next = queue
                .next
                .checked_add(1)
                .ok_or_else(|| Error::new("limits", "任务 ID 已达上限"))?;
            let id = queue.next;
            let cancel = Arc::new(AtomicBool::new(false));
            let view = Job {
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
            };
            queue.items.push_front(Active {
                view: view.clone(),
                cancel: cancel.clone(),
            });
            queue.items.truncate(16);
            queue.last_emit = Some(Instant::now());
            (id, cancel, view)
        };
        self.emit_job(&view);
        Ok((id, cancel))
    }
    fn update(&self, id: u32, update: impl FnOnce(&mut Job)) {
        let emitted = {
            let mut queue = lock_or_recover(&self.queue);
            let now_instant = Instant::now();
            let last_emit = queue.last_emit;
            let Some(job) = queue.items.iter_mut().find(|j| j.view.id == id) else {
                return;
            };
            let prev_snap = job.view.snapshot_id;
            let prev_first = job.view.first_batch_ms;
            let prev_state = job.view.state;
            update(&mut job.view);
            let force = job.view.snapshot_id != prev_snap
                || job.view.first_batch_ms != prev_first
                || job.view.state != prev_state
                || job.view.finished.is_some();
            let should_emit = force
                || last_emit.is_none_or(|t| {
                    now_instant.saturating_duration_since(t) >= Duration::from_millis(150)
                });
            if should_emit {
                let view = job.view.clone();
                queue.last_emit = Some(now_instant);
                Some(view)
            } else {
                None
            }
        };
        if let Some(view) = emitted {
            self.emit_job(&view);
        }
    }
    pub fn job(&self, id: u32) -> Result<Job> {
        lock_or_recover(&self.queue)
            .items
            .iter()
            .find(|j| j.view.id == id)
            .map(|j| j.view.clone())
            .ok_or_else(|| Error::new("job_missing", "任务记录不可用"))
    }
    pub fn cancel(&self, id: u32) -> Result<Job> {
        let (view, changed) = {
            let mut queue = lock_or_recover(&self.queue);
            let (view, changed) = {
                let job = queue
                    .items
                    .iter_mut()
                    .find(|j| j.view.id == id)
                    .ok_or_else(|| Error::new("job_missing", "任务记录不可用"))?;
                let changed = job.view.finished.is_none() && job.view.state != "publishing";
                if changed {
                    job.cancel.store(true, Ordering::Release);
                    job.view.state = "cancelling";
                }
                (job.view.clone(), changed)
            };
            if changed {
                queue.last_emit = Some(Instant::now());
            }
            (view, changed)
        };
        if changed {
            self.emit_job(&view);
        }
        Ok(view)
    }
    pub fn during_annotation<T>(&self, save: impl FnOnce() -> Result<T>) -> Result<T> {
        let _gate = lock_or_recover(&self.admission);
        let queue = lock_or_recover(&self.queue);
        if queue.items.iter().any(|item| {
            item.view.finished.is_none()
                && matches!(item.view.kind, "reclassify" | "rollup" | "directory_update")
        }) {
            return Err(Error::new("job_busy", "请等待快照更新任务结束后再修改标注"));
        }
        drop(queue);
        save()
    }
    pub fn cleanup_db(&self) -> Result<Db> {
        let mut slot = lock_or_recover(&self.cleanup_db);
        if let Some(db) = slot.as_ref() {
            return Ok(db.clone());
        }
        let home = self.data_dir.join(storage::CLEANUP_CACHE);
        if storage::has_reparse_ancestor(&home) {
            return Err(Error::new("storage_path", "清理快照目录包含重解析点"));
        }
        let db = Db::open_cleanup(home)?;
        db.write_task(db::hits::discard_incomplete)?;
        *slot = Some(db.clone());
        Ok(db)
    }

    fn for_cleanup(&self) -> Result<Self> {
        // 两个库的快照编号可重合。复用 SDK 和任务队列，隔离数据库及按编号缓存的报告。
        Ok(Self { db: self.cleanup_db()?, cleanup_cache: Default::default(), ..self.clone() })
    }

    pub fn start(&self, scope: &str) -> Result<u32> {
        let scope = checked_scope(scope)?;
        let (id, cancel) = self.reserve("inventory", Some(scope.clone()))?;
        let svc = self.clone();
        self.spawn_job(id, "inventory", move || {
            let clock = Instant::now();
            let retain = match svc.preferences.settings() {
                Ok(settings) => settings.snapshots_per_drive,
                Err(error) => return svc.complete(id, Err(error)),
            };
            let mut staged = None;
            db::phase("capture_start");
            let result = svc.inventory(id, &scope, &cancel, clock, &mut staged);
            db::phase("stream_end");
            let state = match &result {
                Ok(()) => "complete",
                Err(e) if e.code.starts_with("cancelled") => "cancelled",
                Err(e) if e.code == "inventory_limit" => "partial",
                Err(_) => "failed",
            };
            let result = if let Ok(job) = svc.job(id)
                && let Some(snapshot_id) = job.snapshot_id
            {
                let publish_state =
                    if state == "complete" && staged.is_none() && !svc.begin_publish(id, &cancel) {
                        "cancelled"
                    } else {
                        state
                    };
                let finish = if matches!(publish_state, "complete" | "partial")
                    && let Some(capture) = staged.take()
                {
                    capture.publish(publish_state, retain, |info| {
                        verify_volume(info)?;
                        if svc.begin_publish(id, &cancel) {
                            Ok(())
                        } else {
                            Err(Error::new("cancelled_between_batches", "发布前已停止采集"))
                        }
                    })
                } else {
                    drop(staged);
                    svc.db.write_task(move |conn| {
                        db::finish_with_retention(conn, snapshot_id, publish_state, retain)
                    })
                };
                match finish {
                    Ok(_) if publish_state == "cancelled" && result.is_ok() => {
                        Err(Error::new("cancelled_between_batches", "发布前已停止采集"))
                    }
                    Ok(info) if publish_state == "complete" => {
                        // 只有垃圾清理页主动采集时才核对应用设置。附加证据缺失不能使已发布的快照失效。
                        if !svc.fixture {
                            let catalog = lock_or_recover(&svc.catalog).clone();
                            let _ = svc.db.write_task(move |conn| {
                                db::write_main_cache(conn, &info, "cleanup_roots", 1, &catalog.roots);
                                Ok(())
                            });
                        }
                        let search_ready = svc.db.refresh_search();
                        if !svc.fixture {
                            // 已发布的快照独立可读。可选缓存失败时，下一次查询仍按原流程核验并重算。
                            let start = Instant::now();
                            if let Ok(peers) = svc.cleanup_volumes()
                                && let Some(current) = peers.iter().find(|s| s.id == snapshot_id)
                            {
                                // 启动时软件清单异步加载，提前准备仅用已保存位置的报告，不能借用登记证据。
                                let _ = svc.scan_cleanup_volume(current, &peers, true);
                                let _ = svc.scan_cleanup_volume(current, &peers, false);
                            }
                            db::elapsed("cleanup_ready_us", start);
                            let start = Instant::now();
                            let _ = svc.prepare_history(scope, snapshot_id);
                            db::elapsed("history_ready_us", start);
                            // 首份快照没有历史对比可与搜索建索引重叠。限时等待，慢盘仍可走完整查询。
                            let start = Instant::now();
                            let _ = search_ready.recv_timeout(Duration::from_secs(1));
                            db::elapsed("search_wait_us", start);
                        }
                        result
                    }
                    Ok(info) => {
                        svc.update(id, |job| job.downloaded = info.count);
                        result
                    }
                    Err(e) => {
                        let failed = if e.code.starts_with("cancelled") {
                            "cancelled"
                        } else {
                            "failed"
                        };
                        if let Ok(info) = svc
                            .db
                            .write_task(move |conn| db::finish(conn, snapshot_id, failed))
                        {
                            svc.update(id, |job| job.downloaded = info.count);
                        }
                        Err(e)
                    }
                }
            } else {
                result
            };
            svc.complete(id, result);
        })?;
        Ok(id)
    }
    fn begin_publish(&self, id: u32, cancel: &AtomicBool) -> bool {
        let (allowed, emitted) = {
            let mut queue = lock_or_recover(&self.queue);
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            let emitted = queue.items.iter_mut().find(|j| j.view.id == id).map(|job| {
                job.view.state = "publishing";
                job.view.clone()
            });
            if emitted.is_some() {
                queue.last_emit = Some(Instant::now());
            }
            (true, emitted)
        };
        if let Some(view) = emitted {
            self.emit_job(&view);
        }
        allowed
    }
    fn complete(&self, id: u32, result: Result<()>) {
        let finished_state = match &result {
            Ok(()) => "complete",
            Err(e) if e.code.starts_with("cancelled") => "cancelled",
            Err(e) if e.code == "inventory_limit" => "partial",
            Err(_) => "failed",
        };
        let finished_at = now();
        let error = result.err();
        if let Ok(mut preview) = self.job(id) {
            preview.state = finished_state;
            preview.finished = Some(finished_at);
            preview.error = error.clone();
            self.log(&preview);
        }
        let emitted = {
            let mut queue = lock_or_recover(&self.queue);
            let emitted = queue.items.iter_mut().find(|j| j.view.id == id).map(|job| {
                job.view.state = finished_state;
                job.view.finished = Some(finished_at);
                job.view.error = error;
                job.view.clone()
            });
            if emitted.is_some() {
                queue.last_emit = Some(Instant::now());
            }
            emitted
        };
        if let Some(view) = emitted {
            self.emit_job(&view);
        }
    }
    fn inventory(
        &self,
        id: u32,
        scope: &str,
        cancel: &Arc<AtomicBool>,
        clock: Instant,
        staged: &mut Option<db::Capture>,
    ) -> Result<()> {
        let status = self.provider();
        if !matches!(status.state, "ready" | "fixture") {
            return Err(status
                .error
                .unwrap_or_else(|| Error::new("provider_not_ready", status.state)));
        }
        let size = status.folder_size == Some(true);
        let file_size = status.file_size == Some(true);
        let attrs = status.attributes == Some(true);
        let date_modified = status.date_modified == Some(true);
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
        let mounted = volume.volume_id.clone();
        if mounted.is_empty() {
            return Err(Error::new(
                "volume_unknown",
                "无法核验卷身份，请确认驱动器已连接并可访问",
            ));
        }
        let snapshot = self
            .db
            .call(move |conn| db::begin(conn, &volume.scope, source, size, attrs, Some(&volume)))?;
        self.update(id, |job| job.snapshot_id = Some(snapshot));
        db::phase("begin_snapshot");
        let check_cancel = || {
            if cancel.load(Ordering::Acquire) {
                Err(Error::new("cancelled_between_batches", "已停止后续批次"))
            } else {
                Ok(())
            }
        };
        let fetch = |end: u32, previous_total: Option<u32>| -> Result<_> {
            check_cancel()?;
            let offset = end.saturating_sub(INVENTORY_OVERLAP);
            let mut batch = if self.fixture {
                fixture(scope, offset)
            } else {
                self.sdk.query(
                    Path::new(scope),
                    offset,
                    size,
                    attrs,
                    date_modified,
                    cancel.clone(),
                )?
            };
            db::metric("sdk_rows", batch.received.into());
            db::metric("sdk_overlap", u64::from((end - offset).min(batch.received)));
            db::metric("sdk_total", batch.total.into());
            let limited = limit_inventory_page(offset, &mut batch, db::MAX_ROWS);
            // 越界或分页提前结束时，当前页的有效部分仍需提交，但不可继续预取或发布完整快照。
            let next = if limited {
                Err(Error::new(
                    "inventory_limit",
                    "达到本次目录导入预算，保留为部分数据",
                ))
            } else {
                inventory_next(previous_total, end, offset, &batch)
            };
            Ok((batch, next))
        };
        // 零容量通道限制未交付的原始页。先取首批，同时加载软件清单，不为全部路径常驻分配内存。
        std::thread::scope(|threads| {
            let (send, receive) = std::sync::mpsc::sync_channel(0);
            threads.spawn(move || {
                let mut end = 0;
                let mut previous_total = None;
                loop {
                    let page = fetch(end, previous_total);
                    let next = match &page {
                        Ok((batch, Ok(Some(n)))) => {
                            previous_total = Some(batch.total);
                            Some(*n)
                        }
                        _ => None,
                    };
                    if send.send(page).is_err() {
                        break;
                    }
                    let Some(n) = next else { break };
                    end = n;
                }
            });
            let started = Instant::now();
            let catalog = self.catalog()?;
            db::elapsed("catalog_wait_us", started);
            let started = Instant::now();
            let rules = self.rules(&catalog)?;
            db::elapsed("rules_load_us", started);
            db::phase("rules_ready");
            let prepare = |rows| {
                let start = Instant::now();
                let result = db::prepare(
                    scope,
                    rows,
                    &rules,
                    &[self.config_dir.as_path(), self.data_dir.as_path()],
                );
                db::elapsed("rules_encode_us", start);
                result
            };
            let read_page = || -> Result<_> {
                let start = Instant::now();
                let (mut batch, next) = receive
                    .recv()
                    .map_err(|_| Error::new("job_failed", "索引读取线程已退出"))??;
                db::elapsed("page_wait_us", start);
                let received = batch.rows.len();
                let start = Instant::now();
                let prepared = if batch.rows.len() > 4096 {
                    let right = batch.rows.split_off(batch.rows.len() / 2);
                    std::thread::scope(|s| -> Result<_> {
                        let left = s.spawn(|| prepare(batch.rows));
                        let tail = prepare(right)?;
                        let mut rows = left
                            .join()
                            .map_err(|_| Error::new("job_failed", "准备目录失败"))??;
                        rows.extend(tail);
                        Ok(rows)
                    })?
                } else {
                    prepare(batch.rows)?
                };
                db::elapsed("page_prepare_us", start);
                db::metric("filtered", (received - prepared.len()) as u64);
                Ok((prepared, batch.total, next))
            };
            let mut processed = 0;
            let mut page = read_page()?;
            loop {
                let (prepared, total, next) = page;
                check_cancel()?;
                // 首批优先通知界面。之后只预取一页，写入结果优先于后页错误。
                // 任务展示已接收的目录数，界面可读进度只计已提交的数据。
                let batch_len = prepared.len();
                let start = Instant::now();
                let (added, prefetched) = if processed == 0 {
                    let first = self.db.queue_insert(snapshot, prepared)?.wait()?;
                    db::elapsed("preview_write_us", start);
                    (first, None)
                } else {
                    let capture = match staged {
                        Some(capture) => capture,
                        None => {
                            let stage = db::Capture::open(&self.db.home, snapshot, processed)?;
                            db::elapsed("preview_copy_us", start);
                            staged.insert(stage)
                        }
                    };
                    if let Ok(Some(_)) = next {
                        std::thread::scope(|threads| -> Result<_> {
                            let writing = threads.spawn(move || capture.append(prepared));
                            let prefetched = read_page();
                            let added = writing
                                .join()
                                .map_err(|_| Error::new("job_failed", "暂存目录失败"))??;
                            Ok((added, Some(prefetched)))
                        })?
                    } else {
                        (capture.append(prepared)?, None)
                    }
                };
                db::metric("duplicates", batch_len as u64 - u64::from(added));
                db::metric("inserted", u64::from(added));
                processed += added;
                self.update(id, |job| {
                    job.downloaded = processed.min(total);
                    job.listed_total = Some(total);
                    if added > 0 && job.first_batch_ms.is_none() {
                        job.first_batch_ms = Some(clock.elapsed().as_millis() as u64);
                    }
                });
                let Some(_) = next? else {
                    if !self.fixture {
                        verify_mount(scope, &mounted)?;
                    }
                    self.collect_inventory_files(
                        snapshot,
                        scope,
                        size,
                        file_size,
                        attrs,
                        date_modified,
                        cancel,
                        staged,
                    )?;
                    return Ok(());
                };
                page = prefetched.unwrap_or_else(read_page)?;
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_inventory_files(
        &self,
        snapshot: i64,
        scope: &str,
        folder_size: bool,
        file_size: bool,
        attrs: bool,
        date_modified: bool,
        cancel: &Arc<AtomicBool>,
        staged: &mut Option<db::Capture>,
    ) -> Result<()> {
        let inline_rollup = !self.fixture && !folder_size && file_size;
        db::phase("files_start");
        // 两个零容量通道限制在途页数。去重和汇总保持单线程页序，写库失败优先于预取错误。
        let (complete, mut sizes) = std::thread::scope(|threads| -> Result<_> {
            let (pages, receive) = std::sync::mpsc::sync_channel(0);
            threads.spawn(move || {
                let mut end = 0u32;
                for _ in 0..ROLLUP_MAX_PAGES {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let offset = end.saturating_sub(ROLLUP_OVERLAP);
                    let start = Instant::now();
                    let result = if self.fixture {
                        Ok(fixture_rollup(scope))
                    } else {
                        self.sdk.query_all_files(
                            scope,
                            offset,
                            file_size,
                            attrs,
                            date_modified,
                            cancel.clone(),
                        )
                    };
                    db::elapsed("file_fetch_us", start);
                    let next = result
                        .as_ref()
                        .ok()
                        .and_then(|batch| next_page_end(end, offset, batch));
                    let complete = result.as_ref().is_ok_and(|batch| {
                        self.fixture || offset.saturating_add(batch.received) >= batch.total
                    });
                    if pages.send((result, complete)).is_err() {
                        break;
                    }
                    let Some(n) = next else { break };
                    end = n;
                }
            });
            // 第一页文件查询和本地目录映射互不依赖。映射失败时接收端随作用域退出。
            let mut sizes = if let Some(capture) = staged.as_ref() {
                capture.rollup_targets()?
            } else {
                self.db.read(move |conn| db::rollup_targets(conn, snapshot))?
            };
            if inline_rollup {
                sizes.build_parent_links();
            }
            let (send, files) = std::sync::mpsc::sync_channel::<Vec<db::StoredFile>>(0);
            let staged = &mut *staged;
            let writer = threads.spawn(move || -> Result<()> {
                for rows in files {
                    let start = Instant::now();
                    if let Some(capture) = staged.as_mut() {
                        capture.append_files(&rows)?;
                    } else {
                        self.db.write_task(move |conn| {
                            db::insert_files(conn, snapshot, &rows, false)
                        })?;
                    }
                    db::elapsed("file_write_us", start);
                    // 利用等待下一页文件的时间分批建目录索引。需要补算大小时仍等回填后统一建。
                    if folder_size
                        && !cancel.load(Ordering::Acquire)
                        && let Some(capture) = staged.as_mut()
                    {
                        capture.prepare_directories()?;
                    }
                }
                Ok(())
            });
            let prepared =
                prepare_inventory_files(scope, inline_rollup, &mut sizes, cancel, receive, send);
            writer
                .join()
                .map_err(|_| Error::new("job_failed", "文件写入线程已退出"))??;
            Ok((prepared?, sizes))
        })?;
        db::phase("files_written");
        if let Some(capture) = staged.as_mut() {
            capture.mark_files_complete(complete);
        } else {
            self.db
                .write_task(move |conn| db::insert_files(conn, snapshot, &[], complete))?;
        }
        if inline_rollup && complete {
            sizes.propagate_to_ancestors()?;
            if let Some(capture) = staged.as_mut() {
                capture.apply_inline_rollup(sizes)?;
            } else {
                self.db
                    .write_task(move |conn| db::apply_main_inline_rollup(conn, snapshot, sizes))?;
            }
        }
        Ok(())
    }
    fn prepare_history(&self, scope: String, id: i64) -> Result<()> {
        let snapshots = self.db.read(move |c| db::snapshots(c, &scope))?;
        let Some(new) = snapshots.iter().find(|s| s.id == id && s.current) else {
            return Ok(());
        };
        // 每盘保留 2 到 8 份，只新增与本次快照有关的组合。最后一组留在内存中。
        for old in snapshots.iter().rev().filter(|s| {
            s.id < id && s.state == "complete" && s.volume_id == new.volume_id && s.source == new.source
        }) {
            // 某份历史文件失效不能阻止其他可用组合。
            let _ = self.compare(
                SnapshotRef { id: old.id, revision: old.revision },
                SnapshotRef { id, revision: new.revision },
                "",
            );
        }
        Ok(())
    }

    pub fn compare(&self, before: SnapshotRef, after: SnapshotRef, search: &str) -> Result<Comparison> {
        let mut history = lock_or_recover(&self.history);
        let result = history.search(before, after, search)?;
        history.persist(&self.db);
        Ok(result)
    }

    pub fn snapshots(&self, scope: String) -> Result<Vec<Snapshot>> {
        let mounted = volume_id(&scope);
        self.db
            .call(move |conn| db::mounted_snapshots(conn, &scope, &mounted))
    }

    pub fn drives(&self) -> Vec<DriveInfo> {
        if self.fixture {
            return vec![fixture_drive("C:\\")];
        }
        logical_drives()
    }
    pub fn open_directory(&self, id: i64, node: Option<i64>) -> Result<()> {
        use windows::{
            Win32::{
                System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
                UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            },
            core::w,
        };
        // 前端只能传快照内的目录 ID。文件使用父目录 ID，绝不把文件名传给 Shell。
        if self.fixture {
            return Err(Error::new(
                "open_directory",
                "合成数据无法在资源管理器中打开",
            ));
        }
        let (info, path) = self
            .db
            .read(move |conn| db::directory_path(conn, id, node))?;
        verify_volume(&info)?;
        if info.source != db::SOURCE || storage::has_reparse_ancestor(&path) {
            return Err(Error::new(
                "open_directory",
                "目录包含重解析点或来源不可用，已拒绝打开",
            ));
        }
        let canonical = fs::canonicalize(&path)
            .map_err(|_| Error::new("open_directory", "目录已移动、已删除或无访问权限"))?;
        let stripped = storage::strip_verbatim_prefix(&canonical);
        if !storage::local_folder(&canonical)
            || !in_scope(&info.scope, &stripped)
            || !stripped.is_dir()
        {
            return Err(Error::new(
                "open_directory",
                "目录已超出原卷范围或不再是有效本地目录",
            ));
        }
        let wide: Vec<_> = stripped.as_os_str().encode_wide().chain([0]).collect();
        // 后台线程可能尚未初始化 COM，Shell 扩展可能需要它。
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // 限定为资源管理器的目录浏览操作，不使用文件的默认打开方式。
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("explore"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if initialized.is_ok() {
            unsafe { CoUninitialize() };
        }
        if result.0 as isize <= 32 {
            return Err(Error::new(
                "open_directory",
                "无法在 Windows 资源管理器中打开此目录",
            ));
        }
        Ok(())
    }

    pub fn large_files(&self, id: i64) -> Result<Vec<LargeFileItem>> {
        self.db.read(move |conn| db::large_files(conn, id, 1000))
    }

    pub fn inspect_entry_runtime(
        &self,
        snapshot_id: i64,
        node_id: Option<i64>,
        file_path: Option<String>,
        _file_bytes: Option<String>,
        file_attrs: Option<u32>,
    ) -> Result<crate::inspect::EntryRuntimeInspect> {
        let (path, attrs, attribution) = if let Some(node) = node_id {
            let entry = self
                .db
                .read(move |conn| db::node(conn, snapshot_id, node))?;
            entry.info.require_current()?;
            if !self.fixture {
                verify_volume(&entry.info)?;
            }
            (
                PathBuf::from(&entry.directory.path),
                entry.directory.attributes,
                entry.directory.attribution,
            )
        } else if let Some(raw_path) = file_path {
            let trimmed = raw_path.trim();
            if !valid_absolute_path(trimmed) {
                return Err(Error::new("scope", "文件路径格式无效"));
            }
            let info = self.db.call(move |conn| db::snapshot(conn, snapshot_id))?;
            info.require_current()?;
            if !self.fixture {
                verify_volume(&info)?;
            }
            let target = PathBuf::from(trimmed);
            if !in_scope(&info.scope, &target) {
                return Err(Error::new("scope", "文件路径超出快照范围"));
            }
            let rules = self.rules(&self.catalog()?)?;
            let attribution = rules.explain_file(&target, file_attrs);
            (target, file_attrs, attribution)
        } else {
            return Err(Error::new("limits", "必须指定目录节点或文件路径"));
        };

        // 只查询用户选中项，快照中存在不代表目录仍在，不能据此授权维护建议。
        let attributes = crate::inspect::decode_attributes(attrs);
        let proc_check = if self.fixture {
            software::ActiveProcessCheck::default()
        } else {
            software::running_processes_for_entry(&path, &attribution)
        };
        let commands = crate::inspect::maintenance_commands(&attribution, false);
        Ok(crate::inspect::EntryRuntimeInspect {
            attributes,
            allocated_bytes: None,
            msi_verified: None,
            cache_dir_tag: None,
            active_processes: proc_check.processes,
            process_check_incomplete: proc_check.incomplete,
            commands,
        })
    }

    fn cleanup_volumes(&self) -> Result<Vec<Snapshot>> {
        // 只核验已有快照的盘符。未挂载、已换盘和未绑定卷的历史记录都不能参与跨盘关联。
        let mut snapshots = Vec::new();
        let mut scopes = HashSet::new();
        let mut volumes = HashSet::new();
        for info in self.db.read(db::all_snapshots)? {
            if info.require_current().is_err()
                || checked_scope(&info.scope).is_err()
                || scopes.contains(&info.scope)
                || (!self.fixture && (volumes.contains(&info.volume_id) || verify_volume(&info).is_err()))
            {
                continue;
            }
            // 来源卷也要能打开对应的快照文件，否则不能使用管理库里残留的位置证据。
            let id = info.id;
            if info.source != db::hits::SOURCE {
                match self.db.read(move |conn| db::files::bind(conn, id)) {
                    Err(e) if e.code == "snapshot_file" => continue,
                    Err(e) => return Err(e),
                    Ok(_) => {}
                }
            }
            scopes.insert(info.scope.clone());
            volumes.insert(info.volume_id.clone());
            snapshots.push(info);
        }
        snapshots.sort_by(|a, b| a.scope.cmp(&b.scope));
        lock_or_recover(&self.cleanup_cache).retain(|id, _| snapshots.iter().any(|s| s.id == *id));
        Ok(snapshots)
    }

    pub fn cleanup_c_drive(&self) -> Result<Option<(Snapshot, db::CleanupScan)>> {
        let peers = self.cleanup_volumes()?;
        let Some(info) = peers.iter().find(|s| s.scope.eq_ignore_ascii_case(r"C:\")) else {
            return Ok(None);
        };
        let scan = self.scan_cleanup_volume(info, &peers, false)?;
        Ok(Some((info.clone(), scan)))
    }

    pub fn finish_cleanup_refresh(&self) -> Result<()> {
        let store = self.for_cleanup()?;
        let pending = std::mem::take(&mut *lock_or_recover(&self.pending_cleanup));
        let ids: Vec<_> = pending.iter().map(|r| r.info.id).collect();
        let result = store.publish_cleanup(pending);
        if result.is_err() && !ids.is_empty() {
            store.db.write_task(move |conn| {
                for id in ids {
                    conn.execute("DELETE FROM snapshot WHERE id=?1 AND state='collecting'", [id])?;
                }
                Ok(())
            })?;
        }
        result
    }

    fn publish_cleanup(&self, pending: Vec<db::stream::Report>) -> Result<()> {
        use db::CleanupMode::*;
        let peers = if pending.is_empty() { self.cleanup_volumes()? } else { Vec::new() };
        let custom = self.preferences.custom_rules()?;
        let signature = db::hits::signature(&custom)?;
        let mut reports = Vec::new();
        let mut duplicate_files = Vec::new();
        for report in pending {
            if report.signature != signature {
                return Err(Error::new("cleanup_cache", "刷新期间规则已变化，请重新刷新。"));
            }
            if !self.fixture {
                verify_volume(&report.info)?;
            }
            reports.push((report.info, report.pages));
            duplicate_files.push(report.duplicates);
        }
        for snapshot in peers.iter().filter(|s| s.source != db::hits::SOURCE) {
            let info = snapshot.clone();
            let peers = peers.clone();
            let custom = custom.clone();
            let signature = signature.clone();
            let prepared = self.db.read(move |conn| {
                if !db::has_files(conn, info.id)? {
                    return Ok(None);
                }
                let inputs = db::cleanup_inputs(conn, &info, &peers)?;
                let catalog = Catalog { roots: inputs.roots.unwrap_or_default(), ..Default::default() };
                let rules = Rules::with_custom(Arc::new(catalog), custom, false)?;
                let mut pages = Vec::new();
                for mode in [System, Wechat, Qq, Large] {
                    if mode == System && !info.scope.eq_ignore_ascii_case(r"C:\") {
                        continue;
                    }
                    let scan = db::scan_diskacc(conn, &info, &rules, mode, &peers)?;
                    pages.extend(db::hits::pack(&info, mode, scan.files, &signature)?);
                }
                let duplicates = db::scan_diskacc(conn, &info, &rules, Duplicates, &peers)?;
                Ok(Some((pages, duplicates.files)))
            })?;
            if let Some((pages, duplicates)) = prepared {
                reports.push((snapshot.clone(), pages));
                duplicate_files.push(duplicates);
            }
        }
        // 同名同大小的单项只有在合并各盘后才能排除。界面还会按当前挂载情况复核分组。
        let mut counts = HashMap::new();
        for f in duplicate_files.iter().flatten() {
            *counts.entry((f.name.clone(), f.bytes.clone())).or_insert(0usize) += 1;
        }
        for ((info, pages), mut files) in reports.iter_mut().zip(duplicate_files) {
            files.retain(|f| counts[&(f.name.clone(), f.bytes.clone())] > 1);
            pages.extend(db::hits::pack(info, Duplicates, files, &signature)?);
        }
        self.db.write_task(move |conn| db::hits::publish(conn, reports))
    }

    pub fn cleanup_page(&self, mode: db::CleanupMode) -> Result<Vec<(Snapshot, db::CleanupScan)>> {
        if !self.data_dir.join(storage::CLEANUP_CACHE).join("inventory.sqlite3").try_exists()? {
            return Ok(Vec::new());
        }
        let store = self.for_cleanup()?;
        let peers = store.cleanup_volumes()?;
        let custom = self.preferences.custom_rules()?;
        let signature = db::hits::signature(&custom)?;
        let mut scans = Vec::new();
        for info in &peers {
            if mode == db::CleanupMode::System && !info.scope.eq_ignore_ascii_case(r"C:\") {
                continue;
            }
            if info.source == db::hits::SOURCE {
                let info = info.clone();
                let signature = signature.clone();
                scans.push(store.db.read(move |conn| {
                    let scan = db::hits::load(conn, &info, mode, &signature)?;
                    Ok((info, scan))
                })?);
                continue;
            }
            // 兼容旧版完整清理快照，下一次主动刷新时才改存命中清单。
            if mode == db::CleanupMode::System {
                scans.push((info.clone(), store.scan_cleanup_volume(info, &peers, false)?));
                continue;
            }
            let info = info.clone();
            let peers = peers.clone();
            let custom = custom.clone();
            let scan = store.db.read(move |conn| {
                // 没有文件索引的旧卷不能阻止其他盘的专项扫描。
                if !db::has_files(conn, info.id)? {
                    return Ok(None);
                }
                let inputs = db::cleanup_inputs(conn, &info, &peers)?;
                let catalog = Catalog { roots: inputs.roots.unwrap_or_default(), ..Default::default() };
                let rules = Rules::with_custom(Arc::new(catalog), custom, false)?;
                let scan = db::scan_diskacc(conn, &info, &rules, mode, &peers)?;
                Ok(Some((info, scan)))
            })?;
            scans.extend(scan);
        }
        Ok(scans)
    }

    pub fn cleanup_snapshots(&self) -> Result<Vec<(Snapshot, db::CleanupScan)>> {
        let snapshots = self.cleanup_volumes()?;
        // 每个卷使用独立读事务和附件，避免多盘超过 SQLite 附加库数量上限。
        let mut scans = Vec::new();
        for info in &snapshots {
            let scan = self.scan_cleanup_volume(info, &snapshots, false)?;
            scans.push((info.clone(), scan));
        }
        Ok(scans)
    }

    pub fn cleanup_candidates(&self, snapshot_id: i64) -> Result<db::CleanupScan> {
        let snapshots = self.cleanup_volumes()?;
        let info = snapshots.iter().find(|s| s.id == snapshot_id)
            .ok_or_else(|| Error::new("snapshot_stale", "当前卷快照已失效，请重新扫描。"))?;
        self.scan_cleanup_volume(info, &snapshots, false)
    }

    fn scan_cleanup_volume(
        &self, info: &Snapshot, snapshots: &[Snapshot], roots_only: bool,
    ) -> Result<db::CleanupScan> {
        let snapshot_id = info.id;
        let info = info.clone();
        let peers = snapshots.to_vec();
        let svc = self.clone();
        let (scan, pending) = self.db.read(move |conn| {
            let inputs = db::cleanup_inputs(conn, &info, &peers)?;
            let version = svc.preferences.version();
            // 重新扫描不能触发软件清单采集。旧快照沿用启动时已经加载的位置。
            let catalog = lock_or_recover(&svc.catalog).clone();
            if !roots_only && let Some(cached) = lock_or_recover(&svc.cleanup_cache).get(&snapshot_id)
                && cached.version == version
                && Arc::ptr_eq(&cached.catalog, &catalog)
                && cached.inputs == inputs
            {
                return Ok((cached.scan.clone(), None));
            }
            let source = if roots_only || inputs.roots.as_ref().is_some_and(|r| *r != catalog.roots) {
                Arc::new(Catalog { roots: inputs.roots.clone().unwrap_or_default(), ..Default::default() })
            } else {
                catalog.clone()
            };
            let custom = svc.preferences.custom_rules()?;
            let infer = svc.preferences.settings()?.path_software_inference;
            let key = inputs.key(&source, &custom, infer);
            let (scan, pending) = if let Some((mut scan, hints)) = key.as_ref()
                .and_then(|k| k.load::<(db::CleanupScan, HashSet<i64>)>(conn))
                .filter(|(scan, _)| scan.cacheable())
            {
                scan.restore_observations(&hints, source.observed);
                (scan, None)
            } else {
                let rules = Rules::with_custom(source, custom, infer)?;
                let mut hints = HashSet::new();
                let scan = db::cleanup_with_hints(conn, snapshot_id, &rules, &peers, &mut hints)?;
                (scan, key.map(|k| (k, hints)))
            };
            if svc.preferences.version() != version || !Arc::ptr_eq(&lock_or_recover(&svc.catalog), &catalog) {
                return Err(Error::new("snapshot_stale", "规则或软件清单已更新，请重新扫描。"));
            }
            // 大报告仍完整返回，避免为缓存长期持有第二份文件明细。
            if !scan.cacheable() {
                lock_or_recover(&svc.cleanup_cache).remove(&snapshot_id);
                return Ok((scan, None));
            }
            if !roots_only {
                lock_or_recover(&svc.cleanup_cache).insert(snapshot_id, CachedCleanup {
                    inputs, catalog, version, scan: scan.clone(),
                });
            }
            Ok((scan, pending))
        })?;
        if let Some((key, hints)) = pending {
            key.save(&self.db, &(&scan, hints));
        }
        Ok(scan)
    }

    pub fn storage_insights(&self, snapshot_id: i64) -> Result<crate::insights::StorageInsights> {
        self.storage_report(snapshot_id, false)
    }

    pub fn special_locations(&self, snapshot_id: i64) -> Result<crate::insights::StorageInsights> {
        self.storage_report(snapshot_id, true)
    }

    fn storage_report(&self, snapshot_id: i64, locations_only: bool) -> Result<crate::insights::StorageInsights> {
        let info = self.db.call(move |conn| db::snapshot(conn, snapshot_id))?;
        if !self.fixture && info.current {
            verify_volume(&info)?;
        }
        let catalog = self.catalog()?;
        let catalog_for_db = catalog.clone();
        let inputs = self.db.read(move |conn| {
            if locations_only {
                // 特殊位置只查快照中的指定路径和下载项，避免旧快照临时重建整卷分类。
                crate::insights::load_location_inputs(conn, info, &catalog_for_db)
            } else {
                crate::insights::load_snapshot_insight_inputs(conn, snapshot_id, &catalog_for_db)
            }
        })?;
        let mut report = crate::insights::build_storage_insights(
            inputs,
            &catalog,
            None,
            true,
            true,
            true,
            self.fixture,
        );
        if locations_only {
            report.regret_tiers.retain(|t| matches!(t.id, "tier3_old_downloads_installers" | "tier4_silent_hogs"));
        }
        Ok(report)
    }

    pub fn aged_files(&self, id: i64, view: db::View, offset: u32, limit: u32) -> Result<Vec<db::AgedFile>> {
        if !(1..=200).contains(&limit) || view.modified_through.is_none() {
            return Err(Error::new("limits", "请指定截止时间，每页文件数必须在 1 到 200 之间"));
        }
        let rules = self.rules(&self.catalog()?)?;
        self.db.read(move |conn| db::aged_files(conn, id, &view, offset, limit, &rules))
    }

    pub fn local_directory_files(
        &self,
        id: i64,
        node: Option<i64>,
        sort: FileSort,
        offset: u32,
        limit: u32,
    ) -> Result<Option<FilePage>> {
        if !(1..=200).contains(&limit) {
            return Err(Error::new("limits", "每页文件数必须在 1 到 200 之间"));
        }
        let loaded = self.db.read(move |conn| {
            if !db::has_files(conn, id)? {
                return Ok(None);
            }
            Ok(Some(db::direct_files(conn, id, node, sort, offset, limit)?))
        })?;
        let Some((parent_path, total, rows)) = loaded else {
            return Ok(None);
        };
        let batch = Batch {
            received: rows.len() as u32,
            total,
            rows,
        };
        let catalog = self.catalog()?;
        let rules = self.rules(&catalog)?;
        let page = batch.file_page(Path::new(&parent_path), offset, |path, attrs| {
            rules.explain_file(path, attrs)
        })?;
        Ok(Some(page))
    }

    pub fn directory_files(
        &self,
        id: i64,
        node: Option<i64>,
        sort: FileSort,
        offset: u32,
        limit: u32,
    ) -> Result<FilePage> {
        if let Some(page) = self.local_directory_files(id, node, sort, offset, limit)? {
            return Ok(page);
        }
        if !(1..=200).contains(&limit) {
            return Err(Error::new("limits", "每页文件数必须在 1 到 200 之间"));
        }
        let (info, path) = self
            .db
            .read(move |conn| db::directory_path(conn, id, node))?;
        let batch = if self.fixture {
            let mut rows = fixture_files(&path);
            let name = |row: &NativeRow| {
                row.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase()
            };
            use std::cmp::Reverse;
            match sort {
                FileSort::SizeDesc => {
                    rows.sort_by_cached_key(|row| (Reverse(row.bytes), name(row)))
                }
                FileSort::SizeAsc => {
                    rows.sort_by_cached_key(|row| (row.bytes.is_none(), row.bytes, name(row)))
                }
                FileSort::NameAsc => rows.sort_by_cached_key(name),
                FileSort::NameDesc => rows.sort_by_cached_key(|row| Reverse(name(row))),
                FileSort::DateModifiedDesc => rows.sort_by_cached_key(|row| {
                    (row.modified.is_none(), Reverse(row.modified), name(row))
                }),
                FileSort::DateModifiedAsc => {
                    rows.sort_by_cached_key(|row| (row.modified.is_none(), row.modified, name(row)))
                }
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
        let catalog = self.catalog()?;
        let rules = self.rules(&catalog)?;
        let page = batch.file_page(&path, offset, |path, attrs| rules.explain_file(path, attrs))?;
        // SDK 查询可能长时间等待，期间用户可能已换盘或发布了新快照。
        let latest = self.db.call(move |conn| db::snapshot(conn, id))?;
        latest.require_current()?;
        if latest.revision != info.revision || latest.volume_id != info.volume_id {
            return Err(Error::new("snapshot_stale", "快照已更新，请重新读取文件"));
        }
        verify_volume(&latest)?;
        Ok(page)
    }
    pub fn start_directory_update(&self, snapshot: i64, revision: u32, node: i64) -> Result<u32> {
        let (info, root) = self
            .db
            .read(move |c| db::directory_path(c, snapshot, Some(node)))?;
        if info.revision != revision {
            return Err(Error::new("snapshot_stale", "快照已变化，请刷新后重试"));
        }
        let (id, cancel) = self.reserve("directory_update", Some(info.scope.clone()))?;
        self.update(id, |job| job.snapshot_id = Some(snapshot));
        let svc = self.clone();
        self.spawn_job(id, "directory-update", move || {
            let result = svc.update_directory(id, &info, &root, &cancel);
            if result.is_ok() {
                svc.db.refresh_search();
            }
            svc.complete(id, result);
        })?;
        Ok(id)
    }

    fn update_directory(
        &self,
        id: u32,
        info: &Snapshot,
        root: &Path,
        cancel: &Arc<AtomicBool>,
    ) -> Result<()> {
        let status = self.provider();
        if !matches!(status.state, "ready" | "fixture") {
            return Err(status
                .error
                .unwrap_or_else(|| Error::new("provider_not_ready", status.state)));
        }
        let rules = self.rules(&self.catalog()?)?;
        let own = [self.config_dir.as_path(), self.data_dir.as_path()];
        let cancelled = || Error::new("cancelled_between_batches", "已停止目录更新");
        let status = &status;
        let pages = |files| {
            branch_pages(root, move |offset| {
                if cancel.load(Ordering::Acquire) {
                    return Err(cancelled());
                }
                let batch = if self.fixture {
                    let rows = if files {
                        fixture_files(root)
                    } else {
                        let mut rows = vec![NativeRow {
                            path: root.to_owned(),
                            bytes: None,
                            attributes: None,
                            modified: None,
                        }];
                        rows.extend(
                            fixture(&info.scope, 99_870)
                                .rows
                                .into_iter()
                                .filter(|r| r.path.parent() == Some(root)),
                        );
                        rows
                    };
                    let total = rows.len() as u32;
                    Batch {
                        rows,
                        received: total,
                        total,
                    }
                } else {
                    self.sdk
                        .query_branch(root, files, offset, status, cancel.clone())?
                };
                self.update(id, |job| {
                    job.downloaded = offset.saturating_add(batch.received);
                    job.listed_total = Some(batch.total);
                });
                Ok(batch)
            })
            .map(move |batch| {
                let mut rows = batch?;
                rows.retain(|row| {
                    !own.iter()
                        .any(|p| software::path_matches(&row.path, p, true))
                });
                Ok(rows)
            })
        };
        let dirs = pages(false).map(|batch| db::prepare(&info.scope, batch?, &rules, &[]));
        let snapshot = info.id;
        let writer = self.db.write_task(move |conn| db::files::branch_writer(conn, snapshot))?;
        db::refresh_directory(
            writer,
            info,
            root,
            dirs,
            pages(true),
            || {
                verify_volume(info)?;
                self.begin_publish(id, cancel)
                    .then_some(())
                    .ok_or_else(cancelled)
            },
        )
    }

    pub fn start_rollup(&self, snapshot_id: i64) -> Result<u32> {
        let info = self.db.call(move |conn| db::snapshot(conn, snapshot_id))?;
        if !info.can_rollup() {
            return Err(Error::new(
                "rollup_snapshot",
                "仅可补算未汇总或仍缺少目录大小的当前完整快照",
            ));
        }
        checked_scope(&info.scope)?;
        verify_volume(&info)?;
        let (id, cancel) = self.reserve("rollup", Some(info.scope.clone()))?;
        self.update(id, |job| job.snapshot_id = Some(snapshot_id));
        let svc = self.clone();
        self.spawn_job(id, "rollup", move || {
            let result = svc.rollup(id, snapshot_id, &cancel);
            svc.complete(id, result);
        })?;
        Ok(id)
    }
    fn rollup(&self, id: u32, snapshot_id: i64, cancel: &Arc<AtomicBool>) -> Result<()> {
        let info = self.db.call(move |conn| db::snapshot(conn, snapshot_id))?;
        if !info.can_rollup() {
            return Err(Error::new(
                "rollup_snapshot",
                "仅可补算未汇总或仍缺少目录大小的当前完整快照",
            ));
        }
        checked_scope(&info.scope)?;
        verify_volume(&info)?;
        if let Some(sizes) = self
            .db
            .read(move |conn| db::rollup_from_stored_files(conn, snapshot_id))?
        {
            if !self.begin_publish(id, cancel) {
                return check_rollup_cancel(cancel);
            }
            let mut writer = self.snapshot_writer()?;
            db::publish_rollup(&mut writer, snapshot_id, info.revision, sizes)?;
            self.db.refresh_search();
            return Ok(());
        }
        let status = self.provider();
        if !self.fixture && (status.state != "ready" || status.file_size != Some(true)) {
            return Err(status.error.unwrap_or_else(|| {
                Error::new("file_size_not_indexed", "Everything 文件大小索引不可用")
            }));
        }
        let mut sizes = self
            .db
            .call(move |conn| db::rollup_targets(conn, snapshot_id))?;
        let clock = Instant::now();
        collect_rollup_sizes(
            &info.scope,
            &mut sizes,
            cancel,
            |offset| {
                if self.fixture {
                    Ok(fixture_rollup(&info.scope))
                } else {
                    self.sdk.query_rollup(&info.scope, offset, cancel.clone())
                }
            },
            |downloaded, total| {
                self.update(id, |job| {
                    job.downloaded = downloaded;
                    job.listed_total = Some(total);
                    job.first_batch_ms
                        .get_or_insert_with(|| clock.elapsed().as_millis() as u64);
                });
            },
        )?;
        verify_volume(&info)?;
        if !self.begin_publish(id, cancel) {
            return check_rollup_cancel(cancel);
        }
        let mut writer = self.snapshot_writer()?;
        db::publish_rollup(&mut writer, snapshot_id, info.revision, sizes)?;
        self.db.refresh_search();
        Ok(())
    }

    fn snapshot_writer(&self) -> Result<rusqlite::Connection> {
        let conn = rusqlite::Connection::open_with_flags(
            self.db.home.join("inventory.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000; PRAGMA synchronous=FULL; PRAGMA temp_store=FILE; PRAGMA cache_size=-2048;")?;
        db::configure_writer(&conn)?;
        Ok(conn)
    }

    fn rules(&self, catalog: &Arc<Catalog>) -> Result<Arc<Rules>> {
        let version = self.preferences.version();
        if let Some(cached) = lock_or_recover(&self.rules_cache).as_ref()
            && Arc::ptr_eq(&cached.catalog, catalog)
            && cached.version == version
        {
            return Ok(Arc::clone(&cached.rules));
        }
        let built = Arc::new(Rules::with_custom(
            catalog.clone(),
            self.preferences.custom_rules()?,
            self.preferences.settings()?.path_software_inference,
        )?);
        if self.preferences.version() == version {
            *lock_or_recover(&self.rules_cache) = Some(CachedRules {
                catalog: catalog.clone(),
                version,
                rules: built.clone(),
            });
        }
        Ok(built)
    }
    pub fn explanation_rules(&self) -> Result<ExplanationRulesPayload> {
        rules::explanation_rules(
            self.preferences.custom_rules()?,
            self.preferences.rules_path().to_string_lossy().into_owned(),
        )
    }
    pub fn test_path_explanation(&self, path: &str, is_file: bool) -> Result<Attribution> {
        let path = path.trim();
        if path.encode_utf16().count() > 32767 || !valid_absolute_path(path) {
            return Err(Error::new("scope", "请输入有效的 Windows 绝对路径"));
        }
        let catalog = self.catalog()?;
        let rules = self.rules(&catalog)?;
        let normalized = path.replace('/', "\\");
        let path = Path::new(&normalized);
        Ok(if is_file {
            rules.explain_file(path, None)
        } else {
            rules.explain(path, None)
        })
    }
    pub fn start_reclassify(&self, snapshot_id: i64) -> Result<u32> {
        let info = self.db.call(move |conn| db::snapshot(conn, snapshot_id))?;
        info.require_current()?;
        if info.state != "complete" {
            return Err(Error::new(
                "reclassify_snapshot",
                "仅可重新识别当前完整快照",
            ));
        }
        verify_volume(&info)?;
        let (id, cancel) = self.reserve("reclassify", Some(info.scope))?;
        self.update(id, |job| {
            job.snapshot_id = Some(snapshot_id);
            job.listed_total = Some(info.count);
        });
        let svc = self.clone();
        self.spawn_job(id, "reclassify", move || {
            let result = (|| {
                let info = svc.db.call(move |conn| db::snapshot(conn, snapshot_id))?;
                info.require_current()?;
                if info.state != "complete" {
                    return Err(Error::new(
                        "reclassify_snapshot",
                        "仅可重新识别当前完整快照",
                    ));
                }
                verify_volume(&info)?;
                svc.update(id, |job| job.listed_total = Some(info.count));
                let catalog = if svc.fixture {
                    svc.catalog()?
                } else {
                    Arc::new(svc.collect_catalog())
                };
                let worker = svc.clone();
                let published = catalog.clone();
                let pref_version = svc.preferences.version();
                let rules = Arc::new(Rules::with_custom(
                    catalog.clone(),
                    svc.preferences.custom_rules()?,
                    svc.preferences.settings()?.path_software_inference,
                )?);
                // 独立 WAL 写连接保留原子发布，主连接在提交前仍可读取旧版。
                {
                    let mut conn = svc.snapshot_writer()?;
                    let cancelled = || Error::new("cancelled_between_batches", "已停止重新识别");
                    db::reclassify(
                        &mut conn,
                        snapshot_id,
                        &rules,
                        |done| {
                            if cancel.load(Ordering::Acquire) {
                                return Err(cancelled());
                            }
                            worker.update(id, |job| job.downloaded = done);
                            Ok(())
                        },
                        || {
                            verify_volume(&info)?;
                            worker
                                .begin_publish(id, &cancel)
                                .then_some(())
                                .ok_or_else(cancelled)
                        },
                    )?;
                    let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE)");
                }
                *lock_or_recover(&svc.catalog) = published.clone();
                if svc.preferences.version() == pref_version {
                    *lock_or_recover(&svc.rules_cache) = Some(CachedRules {
                        catalog: published,
                        version: pref_version,
                        rules,
                    });
                }
                Ok(())
            })();
            svc.complete(id, result);
        })?;
        Ok(id)
    }
    pub fn refresh_catalog(&self) -> Result<u32> {
        let (id, cancel) = self.reserve("software", None)?;
        let svc = self.clone();
        self.spawn_job(id, "software", move || {
            let catalog = svc.collect_catalog();
            if svc.begin_publish(id, &cancel) {
                *lock_or_recover(&svc.catalog) = Arc::new(catalog);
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
        })?;
        Ok(id)
    }
    fn collect_catalog(&self) -> Catalog {
        // 合成验收不可混入本机软件登记。
        if self.fixture {
            return Catalog {
                observed: now(),
                ..Default::default()
            };
        }
        software::collect()
    }

    pub fn catalog(&self) -> Result<Arc<Catalog>> {
        let current = lock_or_recover(&self.catalog).clone();
        if current.observed != 0 {
            return Ok(current);
        }
        let _init = lock_or_recover(&self.catalog_init);
        let current = lock_or_recover(&self.catalog).clone();
        if current.observed != 0 {
            return Ok(current);
        }
        let service = self.clone();
        // 使用独立线程，避免复用已初始化为 STA 的对话框线程。
        let collected = std::thread::spawn(move || service.collect_catalog())
            .join()
            .map_err(|_| Error::new("software", "软件清单枚举线程异常中止"))?;
        let mut guard = lock_or_recover(&self.catalog);
        if guard.observed == 0 {
            *guard = Arc::new(collected);
        }
        Ok(guard.clone())
    }
    pub fn data_usage(&self) -> Result<storage::DataUsage> {
        storage::data_usage(&self.data_dir)
    }

    pub fn recycle_usage(&self) -> Result<(usize, u128)> {
        crate::recycle::recorded_usage(&self.config_dir)
    }

    pub fn cleanup_records(&self) -> Result<Vec<Snapshot>> {
        // 维护页也显示离线卷。只读元数据，不能因查看设置而创建清理库或刷新清单。
        let home = self.data_dir.join(storage::CLEANUP_CACHE);
        let file = home.join("inventory.sqlite3");
        if storage::has_reparse_ancestor(&file) {
            return Err(Error::new("storage_path", "清理快照路径包含重解析点"));
        }
        if !file.try_exists()? {
            return Ok(Vec::new());
        }
        db::all_snapshots(&db::open_readonly(&home)?)
    }

    pub fn data_status(&self) -> AppData {
        let sizes = storage::managed_file_sizes(&self.data_dir);
        let size_error = sizes
            .is_err()
            .then(|| "部分登记文件无法核验，容量估算不完整，已保留相关文件。".to_owned());
        let (cache, log) = sizes.unwrap_or_default();
        AppData {
            settings_backup: self.preferences.recovery_backup(),
            config_path: self.config_dir.to_string_lossy().into_owned(),
            path: self.data_dir.to_string_lossy().into_owned(),
            is_default_data_dir: self.is_default_data_dir,
            is_fallback: self.is_default_data_dir
                && !storage::same_path(&self.config_dir, &self.data_dir),
            pending_data_dir: storage::read_pending(&self.config_dir),
            migration_notice: self.migration_notice.clone(),
            migration_error: self.migration_error.clone().or(size_error),
            cache_bytes: cache.to_string(),
            log_bytes: log.to_string(),
        }
    }
    fn migration_required_bytes(&self) -> Result<u64> {
        let (cache, logs) = storage::managed_file_sizes(&self.data_dir)?;
        Ok(cache
            .saturating_add(logs)
            .saturating_add(storage::preference_file_sizes(&self.data_dir)))
    }
    pub fn propose_data_dir(&self, picked: PathBuf) -> Result<DataDirProposal> {
        if self.fixture {
            return Err(Error::new(
                "storage_fixture",
                "合成快照模式不支持更改数据目录",
            ));
        }
        let required = self.migration_required_bytes()?;
        let (target, free) =
            storage::resolve_picked_dir(&picked, &self.config_dir, &self.data_dir, required)?;
        let is_default = storage::same_path(&target, &self.config_dir);
        *lock_or_recover(&self.approved_data_dir) = (!is_default).then(|| target.clone());
        Ok(DataDirProposal {
            target_path: target.to_string_lossy().into_owned(),
            current_path: self.data_dir.to_string_lossy().into_owned(),
            required_bytes: required.to_string(),
            free_bytes: free.to_string(),
            is_default,
        })
    }
    pub fn schedule_data_dir_migration(
        &self,
        target_path: Option<String>,
        copy_existing: bool,
    ) -> Result<AppData> {
        if self.fixture {
            return Err(Error::new(
                "storage_fixture",
                "合成快照模式不支持更改数据目录",
            ));
        }
        let _gate = lock_or_recover(&self.admission);
        let queue = lock_or_recover(&self.queue);
        if queue.items.iter().any(|j| j.view.finished.is_none()) {
            return Err(Error::new("job_busy", "请等待后台任务结束后再迁移数据目录"));
        }
        drop(queue);
        let target = match target_path {
            None => None,
            Some(raw) => {
                let approved = lock_or_recover(&self.approved_data_dir);
                let Some(expected) = approved.as_ref() else {
                    return Err(Error::new(
                        "storage_path",
                        "请先通过文件夹选择器选择目标数据目录",
                    ));
                };
                if !storage::same_path(Path::new(&raw), expected) {
                    return Err(Error::new(
                        "storage_path",
                        "目标目录与最近一次选择的目录不一致，请重新选择",
                    ));
                }
                Some(expected.clone())
            }
        };
        let required = self.migration_required_bytes()?;
        storage::schedule_migration(
            &self.config_dir,
            &self.data_dir,
            target,
            required,
            copy_existing,
        )?;
        *lock_or_recover(&self.approved_data_dir) = None;
        Ok(self.data_status())
    }
    pub fn cancel_data_dir_migration(&self) -> Result<AppData> {
        let _gate = lock_or_recover(&self.admission);
        *lock_or_recover(&self.approved_data_dir) = None;
        storage::cancel_migration(&self.config_dir)?;
        Ok(self.data_status())
    }
    pub fn remove_snapshot(&self, id: i64, revision: u32) -> Result<()> {
        self.maintain_cache(move |conn| db::remove_snapshot(conn, id, revision))
    }
    pub fn clear(&self) -> Result<()> {
        self.maintain_cache(db::clear)
    }
    pub fn clear_cleanup(&self) -> Result<()> {
        let _gate = self.maintenance_guard()?;
        if !lock_or_recover(&self.pending_cleanup).is_empty() {
            return Err(Error::new("job_busy", "清理刷新尚未完成"));
        }
        if !self.cleanup_records()?.is_empty() {
            self.cleanup_db()?.call(db::clear)?;
        }
        Ok(())
    }
    fn maintenance_guard(&self) -> Result<std::sync::MutexGuard<'_, ()>> {
        let gate = lock_or_recover(&self.admission);
        if lock_or_recover(&self.queue).items.iter().any(|j| j.view.finished.is_none()) {
            return Err(Error::new("job_busy", "后台任务结束后可管理缓存"));
        }
        Ok(gate)
    }
    fn maintain_cache(
        &self,
        work: impl FnOnce(&mut rusqlite::Connection) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let _gate = self.maintenance_guard()?;
        self.db.call(work)?;
        lock_or_recover(&self.cleanup_cache).clear();
        *lock_or_recover(&self.history) = HistorySearch::new(&self.db.home);
        Ok(())
    }
    fn log(&self, job: &Job) {
        let _guard = lock_or_recover(&self.log_lock);
        let log = self.data_dir.join("activity.log");
        if fs::metadata(&log).is_ok_and(|m| m.len() > 128 * 1024) {
            let previous = self.data_dir.join("activity.previous.log");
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
                job.finished
                    .unwrap_or(job.started)
                    .saturating_sub(job.started),
                job.downloaded,
                job.error.as_ref().map_or("-", |e| e.code)
            );
        }
    }
}

fn branch_pages<'a>(
    root: &'a Path,
    mut fetch: impl FnMut(u32) -> Result<Batch> + 'a,
) -> impl Iterator<Item = Result<Vec<NativeRow>>> + 'a {
    let scope = root.to_string_lossy();
    let mut next = Some(0);
    let mut total = None;
    let mut boundary = None;
    let mut pages = 0;
    std::iter::from_fn(move || {
        let offset = next.take()?;
        Some((|| {
            let batch = fetch(offset)?;
            let end = offset.saturating_add(batch.received);
            pages += 1;
            // 局部覆盖会移除消失的子项，页间必须重读并核对上一页的末项。
            if pages > ROLLUP_MAX_PAGES
                || total.is_some_and(|n| n != batch.total)
                || batch.rows.len() != batch.received as usize
                || end > batch.total
                || (end < batch.total && batch.received <= 1)
                || boundary
                    .as_ref()
                    .is_some_and(|p| batch.rows.first().map(|r| &r.path) != Some(p))
                || batch
                    .rows
                    .iter()
                    .any(|r| !r.path.starts_with(root) || !in_scope(&scope, &r.path))
            {
                return Err(Error::new(
                    "inventory_incomplete",
                    "目录索引在读取时发生变化或分页不完整，已保留原数据",
                ));
            }
            total = Some(batch.total);
            if end < batch.total {
                next = Some(end - 1);
                boundary = batch.rows.last().map(|r| r.path.clone());
            }
            Ok(batch
                .rows
                .into_iter()
                .skip(usize::from(offset != 0))
                .collect())
        })())
    })
}

fn limit_inventory_page(offset: u32, batch: &mut Batch, limit: u32) -> bool {
    // 按 SDK 原始位置计算预算，重叠段不重复占用名额。最后一页也可能越界。
    let remaining = limit.saturating_sub(offset);
    batch.rows.truncate(remaining as usize);
    batch.received > remaining || (batch.received == remaining && batch.total > limit)
}

fn inventory_next(
    previous_total: Option<u32>,
    end: u32,
    offset: u32,
    batch: &Batch,
) -> Result<Option<u32>> {
    // 相邻页总数变化超过重叠窗口时无法再用偏移保证连续性，保留上一份完整快照。
    if let Some(previous) = previous_total {
        let shift = previous.abs_diff(batch.total);
        db::metric("sdk_drift", shift.into());
        if shift > INVENTORY_OVERLAP {
            return Err(Error::new(
                "inventory_incomplete",
                "Everything 索引变化过快，请稍后重新采集",
            ));
        }
    }
    let next = next_page_end(end, offset, batch);
    if next.is_none() && offset.saturating_add(batch.received) < batch.total {
        return Err(Error::new(
            "inventory_incomplete",
            "目录索引分页提前停止，请重新采集",
        ));
    }
    Ok(next)
}

fn same_scope_root(parent: &Path, scope: &str) -> bool {
    parent
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(scope.trim_end_matches(['\\', '/']))
}

fn next_page_end(previous_end: u32, offset: u32, batch: &Batch) -> Option<u32> {
    let end = offset.saturating_add(batch.received);
    (batch.received > 0 && end > previous_end && end < batch.total).then_some(end)
}

fn prepare_inventory_files(
    scope: &str,
    inline_rollup: bool,
    sizes: &mut db::RollupSizes,
    cancel: &AtomicBool,
    pages: impl IntoIterator<Item = (Result<Batch>, bool)>,
    send: std::sync::mpsc::SyncSender<Vec<db::StoredFile>>,
) -> Result<bool> {
    let mut prev_page = HashSet::new();
    let mut cur_page = HashSet::new();
    let mut scratch = String::new();
    let mut last_parent: Option<(PathBuf, Option<i64>, Option<usize>)> = None;
    let mut complete = false;
    for (batch, done) in pages {
        let batch = batch?;
        let start = Instant::now();
        let mut stored_batch = Vec::with_capacity(batch.rows.len());
        cur_page.reserve(batch.rows.len());
        for row in batch.rows {
            check_rollup_cancel(cancel)?;
            if !in_scope(scope, &row.path) {
                continue;
            }
            let Some(file_name) = row.path.file_name() else {
                continue;
            };
            let Some(parent) = row.path.parent() else {
                continue;
            };
            let (directory, nearest) = match &last_parent {
                Some((cached, dir, near)) if cached.as_os_str() == parent.as_os_str() => {
                    (*dir, *near)
                }
                _ => {
                    let exact = sizes.find_exact(parent, &mut scratch);
                    let dir = exact.map(|idx| sizes.node_id(idx));
                    let near = if inline_rollup {
                        exact.or_else(|| sizes.find_nearest(parent, &mut scratch))
                    } else {
                        None
                    };
                    last_parent = Some((parent.to_owned(), dir, near));
                    (dir, near)
                }
            };
            let key = (
                directory,
                directory.is_none().then(|| parent.to_owned()),
                file_name.to_owned(),
            );
            let seen = prev_page.contains(&key);
            if cur_page.insert(key) && !seen {
                if let Some(idx) = nearest {
                    sizes.add_file_at(idx, row.bytes)?;
                }
                if directory.is_some() || same_scope_root(parent, scope) {
                    stored_batch.push(db::StoredFile {
                        parent_id: directory,
                        name: file_name.to_string_lossy().into_owned(),
                        bytes: row.bytes,
                        modified: row.modified,
                        attrs: row.attributes,
                    });
                }
            }
        }
        db::elapsed("file_prepare_us", start);
        if !stored_batch.is_empty() {
            send.send(stored_batch)
                .map_err(|_| Error::new("job_failed", "文件写入线程已退出"))?;
        }
        complete = done;
        std::mem::swap(&mut prev_page, &mut cur_page);
        cur_page.clear();
    }
    check_rollup_cancel(cancel)?;
    Ok(complete)
}

fn collect_rollup_sizes(
    scope: &str,
    sizes: &mut db::RollupSizes,
    cancel: &AtomicBool,
    mut query: impl FnMut(u32) -> Result<Batch>,
    mut progress: impl FnMut(u32, u32),
) -> Result<()> {
    sizes.build_parent_links();
    let mut end: u32 = 0;
    let mut processed = 0;
    let mut prev_page = HashSet::new();
    let mut cur_page = HashSet::new();
    let mut scratch = String::new();
    let mut last_parent: Option<(PathBuf, Option<i64>, Option<usize>)> = None;
    for _ in 0..ROLLUP_MAX_PAGES {
        check_rollup_cancel(cancel)?;
        // shortcut: handles adjacent-page shifts within the overlap; exact totals under heavy churn need a stable index view.
        let offset = end.saturating_sub(ROLLUP_OVERLAP);
        let batch = query(offset)?;
        let next = next_page_end(end, offset, &batch);
        for row in batch.rows {
            check_rollup_cancel(cancel)?;
            if !in_scope(scope, &row.path) || row.path.file_name().is_none() {
                return Err(Error::new("sdk_scope", "SDK 返回了卷范围以外的文件"));
            }
            let parent = row
                .path
                .parent()
                .ok_or_else(|| Error::new("sdk_scope", "文件缺少父目录"))?;
            let (directory, nearest) = match &last_parent {
                Some((cached, dir, near)) if cached.as_path() == parent => (*dir, *near),
                _ => {
                    let exact = sizes.find_exact(parent, &mut scratch);
                    let dir = exact.map(|idx| sizes.node_id(idx));
                    let near = exact.or_else(|| sizes.find_nearest(parent, &mut scratch));
                    last_parent = Some((parent.to_owned(), dir, near));
                    (dir, near)
                }
            };
            let path = (
                directory,
                directory.is_none().then(|| parent.to_owned()),
                row.path.file_name().map(ToOwned::to_owned),
            );
            let seen = prev_page.contains(&path);
            if cur_page.insert(path) && !seen {
                if let Some(idx) = nearest {
                    sizes.add_file_at(idx, row.bytes)?;
                }
                processed += 1;
            }
        }
        progress(processed.min(batch.total), batch.total);
        let Some(next) = next else {
            if offset.saturating_add(batch.received) < batch.total {
                return Err(Error::new(
                    "rollup_incomplete",
                    "索引分页未前进，未发布不完整的大小汇总",
                ));
            }
            sizes.propagate_to_ancestors()?;
            return Ok(());
        };
        end = next;
        std::mem::swap(&mut prev_page, &mut cur_page);
        cur_page.clear();
    }
    Err(Error::new(
        "rollup_limit",
        "文件数量超出补算上限，未发布不完整的大小汇总",
    ))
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

pub fn logical_drives() -> Vec<DriveInfo> {
    drive_roots().map(|scope| drive_info(&scope)).collect()
}

pub(crate) fn drive_roots() -> impl Iterator<Item = String> {
    let mask = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(move |letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| format!("{}:\\", char::from(letter)))
}

fn volume_id_from(scope: &str, root: &[u16], drive_type: u32, serial: u32) -> String {
    use windows::{Win32::NetworkManagement::WNet::WNetGetConnectionW, core::PWSTR};
    let ptr = PCWSTR(root.as_ptr());
    // 卷 GUID 区分本机挂载，序列号还能识别原地重新格式化。网络映射用共享路径。
    let mut name = [0u16; 1024];
    if unsafe { GetVolumeNameForVolumeMountPointW(ptr, &mut name) }.is_err() {
        if drive_type != 4 {
            return String::new();
        }
        let Some(&first) = root.first() else {
            return String::new();
        };
        let local = [first, b':' as u16, 0];
        let mut len = name.len() as u32;
        if unsafe {
            WNetGetConnectionW(
                PCWSTR(local.as_ptr()),
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
            )
        }
        .0 != 0
        {
            return String::new();
        }
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let _ = scope;
    format!(
        "{serial:08X}:{}",
        String::from_utf16_lossy(&name[..len]).to_lowercase()
    )
}

pub fn volume_id(scope: &str) -> String {
    let root: Vec<_> = scope.encode_utf16().chain([0]).collect();
    let ptr = PCWSTR(root.as_ptr());
    let mut serial = 0;
    if unsafe { GetVolumeInformationW(ptr, None, Some(&mut serial), None, None, None) }.is_err() {
        return String::new();
    }
    let drive_type = unsafe { GetDriveTypeW(ptr) };
    volume_id_from(scope, &root, drive_type, serial)
}

pub fn verify_volume(info: &Snapshot) -> Result<()> {
    #[cfg(test)]
    if info.volume_id == "fixture" {
        return Ok(());
    }
    verify_mount(&info.scope, &info.volume_id)
}

pub(crate) fn verify_mount(scope: &str, expected: &str) -> Result<()> {
    if expected.is_empty() || volume_id(scope) != expected {
        return Err(Error::new(
            "volume_changed",
            "无法核验卷身份或驱动器已更换，请刷新驱动器后重新采集",
        ));
    }
    Ok(())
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
    let raw_type = unsafe { GetDriveTypeW(ptr) };
    let drive_type = match raw_type {
        DRIVE_FIXED => "fixed",
        DRIVE_REMOVABLE => "removable",
        DRIVE_REMOTE => "network",
        _ => "other",
    };
    let mut label = [0; 261];
    let mut serial = 0;
    let (label, volume_id) = if unsafe {
        GetVolumeInformationW(ptr, Some(&mut label), Some(&mut serial), None, None, None)
    }
    .is_ok()
    {
        let len = label
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(label.len());
        (
            String::from_utf16_lossy(&label[..len]),
            volume_id_from(scope, &root, raw_type, serial),
        )
    } else {
        (String::new(), String::new())
    };
    let (mut total, mut free) = (0, 0);
    let capacity =
        unsafe { GetDiskFreeSpaceExW(ptr, None, Some(&mut total), Some(&mut free)) }.is_ok();
    DriveInfo {
        volume_id,
        scope: scope.to_owned(),
        letter: scope
            .chars()
            .next()
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_default(),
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
        // 桌面和 CLI 测试链接普通库。合成目录和容量仍走真实卷身份校验。
        volume_id: volume_id(scope),
        scope: scope.to_owned(),
        letter: scope
            .chars()
            .next()
            .map(|c| c.to_ascii_uppercase().to_string())
            .unwrap_or_default(),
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
                modified: Some(1_735_689_600_000 + i * 3_600_000),
            })
            .collect();
    }
    if dir.parent().is_some()
        && dir.file_name().and_then(|name| name.to_str()) != Some("合成测试目录 000000")
    {
        return Vec::new();
    }
    [
        ("a.txt", 512, 0_i64),
        ("b.bin", 4096, 1),
        ("c.log", 1024, 2),
    ]
    .into_iter()
    .map(|(name, bytes, index)| NativeRow {
        path: dir.join(name),
        bytes: Some(bytes),
        attributes: Some(0x20),
        modified: Some(1_735_689_600_000 + index * 86_400_000),
    })
    .collect()
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppData {
    pub settings_backup: Option<String>,
    pub config_path: String,
    pub path: String,
    pub is_default_data_dir: bool,
    pub is_fallback: bool,
    pub pending_data_dir: Option<String>,
    pub migration_notice: Option<String>,
    pub migration_error: Option<String>,
    pub cache_bytes: String,
    pub log_bytes: String,
}
fn fixture(scope: &str, offset: u32) -> Batch {
    let total: u32 = 100_000;
    let received = if offset == 0 { FIRST_BATCH } else { BATCH }.min(total.saturating_sub(offset));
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
            modified: Some(1_735_689_600_000 + (i as i64) * 60_000),
        })
        .collect();
    Batch {
        rows,
        received,
        total,
    }
}

fn fixture_rollup(scope: &str) -> Batch {
    let root = Path::new(scope);
    let mut rows = fixture_files(root);
    rows.extend(fixture_files(&root.join("合成测试目录 000000")));
    rows.extend(fixture_files(&root.join("合成测试目录 000002")));
    let total = rows.len() as u32;
    Batch {
        rows,
        received: total,
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_cache_tracks_snapshot_age_roots_and_preferences() -> Result<()> {
        let home = TestDir::new("cleanup-cache");
        let svc = Service::new(home.0.clone(), home.0.join("missing.dll"), true)?;
        let id = svc.db.call(|conn| {
            let id = db::begin(conn, r"C:\", "test", true, true, None)?;
            let dir = r"C:\Roaming\2345SoftMgr\update";
            let rows = vec![NativeRow {
                path: dir.into(), attributes: Some(16), bytes: Some(10), modified: None,
            }];
            let rules = Rules::load(&Catalog::default())?;
            db::insert(conn, id, db::prepare(r"C:\", rows, &rules, &[])?)?;
            let node = db::find_directory(conn, id, dir)?.id;
            db::insert_files(conn, id, &[db::StoredFile {
                parent_id: Some(node), name: "package.exe".into(),
                bytes: Some(10), modified: Some(1_800_000_000_000), attrs: Some(32),
            }], true)?;
            db::finish(conn, id, "complete")?;
            conn.execute("UPDATE snapshot SET finished=1800000000000+7*86400000 WHERE id=?1", [id])?;
            Ok(id)
        })?;
        assert!(svc.cleanup_candidates(id)?.files.is_empty());
        svc.db.call(move |conn| {
            let roots = HashMap::from([("RoamingAppData", r"C:\Roaming")]);
            db::write_main_cache(conn, &db::snapshot(conn, id)?, "cleanup_roots", 1, &roots);
            Ok(())
        })?;
        let mut first = svc.cleanup_candidates(id)?;
        assert_eq!(first.files.len(), 1);
        first.files.clear();
        assert_eq!(svc.cleanup_snapshots()?[0].1.files.len(), 1);
        // 丢弃内存结果，校验损坏的磁盘报告会完整重算，并修复供后续启动使用的副本。
        svc.cleanup_cache.lock().unwrap().clear();
        svc.db.call(move |conn| {
            assert_eq!(conn.execute("UPDATE snapshot_result SET data=X'00' WHERE first=?1", [id])?, 1);
            Ok(())
        })?;
        assert_eq!(svc.cleanup_candidates(id)?.files.len(), 1);
        svc.db.read(move |conn| {
            let s = db::snapshot(conn, id)?;
            let inputs = db::cleanup_inputs(conn, &s, std::slice::from_ref(&s))?;
            let mut cat = Catalog { roots: inputs.roots.clone().unwrap(), ..Default::default() };
            let read = |cat: &Catalog, infer| inputs.key(cat, &[], infer).unwrap()
                .load::<(db::CleanupScan, HashSet<i64>)>(conn);
            assert_eq!(read(&cat, true).unwrap().0.files.len(), 1);
            assert!(read(&cat, false).is_none());
            cat.observed = 1;
            assert!(read(&cat, true).is_none());
            Ok(())
        })?;
        svc.preferences.save_settings(Default::default())?;
        assert_eq!(svc.cleanup_candidates(id)?.files.len(), 1);
        assert_eq!(svc.cleanup_cache.lock().unwrap()[&id].version, svc.preferences.version());
        // 时间边界退回一毫秒，即使修订号没变也必须排除原命中。
        svc.db.call(move |conn| {
            conn.execute("UPDATE snapshot SET finished=finished-1 WHERE id=?1", [id])?;
            Ok(())
        })?;
        assert!(svc.cleanup_candidates(id)?.files.is_empty());
        svc.clear()?;
        assert!(svc.cleanup_snapshots()?.is_empty());
        assert!(svc.cleanup_cache.lock().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn restart_history_keeps_non_adjacent_pairs_and_drops_removed_inputs() -> Result<()> {
        let home = TestDir::new("history-cache");
        let svc = Service::new(home.0.clone(), home.0.join("missing.dll"), true)?;
        let mut snapshots = Vec::new();
        for size in [10, 40, 30] {
            let info = svc.db.call(move |conn| {
                let id = db::begin(conn, r"C:\", "test", true, false, None)?;
                let rows = vec![NativeRow {
                    path: r"C:\Data".into(), bytes: Some(size), attributes: None, modified: None,
                }];
                let rules = Rules::load(&Catalog::default())?;
                db::insert(conn, id, db::prepare(r"C:\", rows, &rules, &[])?)?;
                db::finish(conn, id, "complete")
            })?;
            svc.prepare_history(info.scope.clone(), info.id)?;
            snapshots.push(info);
        }
        let at = |i: usize| SnapshotRef { id: snapshots[i].id, revision: snapshots[i].revision };
        let count = || svc.db.read(|conn| Ok(conn.query_row(
            "SELECT count(*) FROM snapshot_result WHERE first<>last", [], |r| r.get::<_, u32>(0),
        )?));
        assert_eq!(count()?, 3);
        let reader = db::open_readonly(&svc.db.home)?;
        reader.execute_batch("CREATE TEMP VIEW directory AS SELECT * FROM main.directory WHERE 0")?;
        let mixed = crate::growth::compare(&reader, at(0), at(2))?;
        assert_eq!(mixed.directory_growth[0].delta_bytes.as_deref(), Some("20"));
        drop(reader);
        let mut reopened = HistorySearch::new(&svc.db.home);
        for (a, b, delta) in [(0, 2, "20"), (1, 2, "-10"), (0, 1, "30")] {
            let hidden = reopened.search(at(a), at(b), "no-match")?;
            assert!(hidden.directory_growth.is_empty() && hidden.directory_decline.is_empty());
            let full = reopened.search(at(a), at(b), "data")?;
            assert_eq!(full.directory_net_bytes.as_deref(), Some(delta));
            let row = full.directory_growth.first().or(full.directory_decline.first()).unwrap();
            assert_eq!(row.delta_bytes.as_deref(), Some(delta));
        }
        svc.remove_snapshot(at(1).id, at(1).revision)?;
        assert_eq!(count()?, 1);
        assert!(matches!(reopened.search(at(0), at(1), ""), Err(e) if e.code == "snapshot_missing"));
        assert_eq!(reopened.search(at(0), at(2), "")?.directory_net_bytes.as_deref(), Some("20"));
        Ok(())
    }

    #[test]
    fn directory_update_checks_page_boundaries_and_path_components() {
        let root = Path::new(r"C:\下载");
        let read = |second: &'static str| {
            branch_pages(root, move |offset| {
                let names = if offset == 0 {
                    ["a", "b"]
                } else {
                    [second, "c"]
                };
                Ok(Batch {
                    total: 3,
                    received: 2,
                    rows: names
                        .into_iter()
                        .map(|name| NativeRow {
                            path: root.join(name),
                            bytes: None,
                            attributes: None,
                            modified: None,
                        })
                        .collect(),
                })
            })
            .collect::<Result<Vec<_>>>()
        };
        let pages = read("b").unwrap();
        assert_eq!(pages[1].len(), 1);
        assert_eq!(pages[1][0].path, root.join("c"));
        assert!(read("a").is_err());
        assert!(read(r"C:\下载2\b").is_err());
    }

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
    fn truncated_file_index_never_publishes_totals() {
        for (received, expected) in [
            (0, "rollup_incomplete"),
            (ROLLUP_OVERLAP + 1, "rollup_limit"),
        ] {
            let result = collect_rollup_sizes(
                r"C:\",
                &mut Default::default(),
                &AtomicBool::new(false),
                |_| {
                    Ok(Batch {
                        received,
                        total: u32::MAX,
                        rows: Vec::new(),
                    })
                },
                |_, _| {},
            );
            assert_eq!(result.unwrap_err().code, expected);
        }
    }

    #[test]
    fn inventory_writes_overlapping_files_once_and_keeps_distinct_case() -> Result<()> {
        let mut sizes = db::RollupSizes::default();
        sizes.insert(r"C:\test".into(), 7);
        let page = |names: &[&str]| {
            Ok(Batch {
                received: names.len() as u32,
                total: 3,
                rows: names
                    .iter()
                    .map(|name| NativeRow {
                        path: Path::new(r"C:\test").join(name),
                        bytes: Some(3),
                        modified: None,
                        attributes: None,
                    })
                    .collect(),
            })
        };
        let (send, receive) = std::sync::mpsc::sync_channel(2);
        let pages = [(page(&["a", "A"]), false), (page(&["A", "b", "b"]), true)];
        assert!(prepare_inventory_files(
            "C:\\",
            true,
            &mut sizes,
            &AtomicBool::new(false),
            pages,
            send
        )?);
        let names: Vec<_> = receive
            .into_iter()
            .flatten()
            .map(|file| file.name)
            .collect();
        assert_eq!(names, ["a", "A", "b"]);
        assert_eq!(
            sizes.get_mut(Path::new(r"C:\test")).unwrap().bytes(),
            Some(9)
        );
        Ok(())
    }

    #[test]
    fn rollup_keeps_case_sensitive_siblings_and_files_separate() {
        let mut sizes = db::RollupSizes::default();
        sizes.insert(r"C:\App".into(), 1);
        sizes.insert(r"C:\app".into(), 2);
        collect_rollup_sizes(
            r"C:\",
            &mut sizes,
            &AtomicBool::new(false),
            |_| {
                Ok(Batch {
                    total: 3,
                    received: 3,
                    rows: [(r"C:\App\a", 10), (r"C:\App\A", 90), (r"C:\app\a", 500)]
                        .into_iter()
                        .map(|(path, bytes)| NativeRow {
                            path: path.into(),
                            bytes: Some(bytes),
                            attributes: None,
                            modified: None,
                        })
                        .collect(),
                })
            },
            |_, _| {},
        )
        .unwrap();
        assert_eq!(
            sizes.get_mut(Path::new(r"C:\App")).unwrap().bytes(),
            Some(100)
        );
        assert_eq!(
            sizes.get_mut(Path::new(r"C:\app")).unwrap().bytes(),
            Some(500)
        );
    }

    #[test]
    fn rollup_recovers_shifted_files_and_stops_on_a_shrinking_tail() {
        let scope = "C:\\";
        let directory = Path::new(r"C:\Sample");
        let mut sizes = db::RollupSizes::default();
        sizes.insert(directory.into(), 1);
        let mut queries = Vec::new();
        let mut progress = Vec::new();
        collect_rollup_sizes(
            scope,
            &mut sizes,
            &AtomicBool::new(false),
            |offset| {
                let page = queries.len();
                queries.push(offset);
                let indexed: Vec<_> = match page {
                    0 => (0..100).collect(),
                    1 => [100, 101].into_iter().chain(0..100).collect(),
                    2 => (10..100).collect(),
                    3 => (85..100).collect(),
                    _ => panic!("queried past the empty tail"),
                };
                let total = indexed.len() as u32;
                let rows: Vec<_> = indexed
                    .into_iter()
                    .skip(offset as usize)
                    .take((ROLLUP_OVERLAP + 6) as usize)
                    .enumerate()
                    .map(|(position, i)| {
                        // A same-page duplicate must also be ignored. The overlapped page sees file 20.
                        let i = if page == 0 && position == 20 { 19 } else { i };
                        let root = if page == 1 || (page == 0 && position == 20) {
                            r"c:\sAMPLE"
                        } else {
                            r"C:\Sample"
                        };
                        NativeRow {
                            path: Path::new(root).join(format!("file-{i:03}.bin")),
                            bytes: Some(i + 1),
                            attributes: None,
                            modified: None,
                        }
                    })
                    .collect();
                Ok(Batch {
                    received: rows.len() as u32,
                    total,
                    rows,
                })
            },
            |downloaded, total| progress.push((downloaded, total)),
        )
        .unwrap();
        assert_eq!(queries, [0, 6, 12, 18]);
        assert_eq!(progress, [(69, 100), (74, 102), (90, 90), (15, 15)]);
        let total = sizes.get_mut(directory).unwrap();
        // After the deletion, file 74 moved left of the old end (76) but was still counted.
        assert_eq!(total.known_files, 92);
        assert_eq!(total.bytes(), Some((1..=92).sum()));
    }

    #[test]
    fn inventory_panic_releases_the_snapshot_and_job() {
        let temp = TestDir::new("inventory-panic");
        let svc = Service::new(temp.0.clone(), temp.0.join("missing.dll"), true).unwrap();
        let (job, _) = svc.reserve("inventory", Some(r"C:\".into())).unwrap();
        let snapshot = svc
            .db
            .call(|conn| db::begin(conn, r"C:\", db::SOURCE, false, false, None))
            .unwrap();
        svc.update(job, |view| view.snapshot_id = Some(snapshot));
        svc.spawn_job(job, "inventory", || panic!("fixture failure"))
            .unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while svc.job(job).unwrap().finished.is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(svc.job(job).unwrap().state, "failed");
        assert_eq!(
            svc.db
                .read(move |conn| db::snapshot(conn, snapshot))
                .unwrap()
                .state,
            "failed"
        );
        svc.clear().unwrap();
    }

    #[test]
    fn failed_write_discards_prefetched_inventory_page() {
        let temp = TestDir::new("inventory-prefetch");
        let svc = Service::new(temp.0.clone(), temp.0.join("missing.dll"), true).unwrap();
        // 第二页已写入部分行时失败，整页必须回滚，预取页也不能进入数据库队列。
        // 发布使用独立连接，触发器须对整个测试数据库生效。
        svc.db
            .call(|conn| {
                conn.execute_batch(
                    "CREATE TRIGGER fail_second BEFORE INSERT ON directory
                WHEN NEW.name='合成测试目录 002050' BEGIN SELECT RAISE(ABORT,'page two'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        let id = svc.start(r"C:\").unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let job = loop {
            let job = svc.job(id).unwrap();
            if job.finished.is_some() {
                break job;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        let err = job.error.unwrap();
        assert!(err.detail.contains("page two"), "{err}");
        assert_eq!(job.downloaded, FIRST_BATCH);
        let snapshot = job.snapshot_id.unwrap();
        let info = svc
            .db
            .read(move |conn| db::snapshot(conn, snapshot))
            .unwrap();
        assert_eq!(info.state, "failed");
        assert_eq!(info.count, FIRST_BATCH);
        assert!(!info.current);
    }

    #[test]
    fn inventory_overlap_preserves_the_complete_fixture_snapshot() {
        let mut tail = Batch {
            rows: Vec::new(),
            received: INVENTORY_OVERLAP + 10,
            total: 112,
        };
        let offset = 100 - INVENTORY_OVERLAP;
        assert_eq!(
            inventory_next(Some(110), 100, offset, &tail).unwrap(),
            Some(110)
        );
        tail.received = INVENTORY_OVERLAP - 2;
        tail.total = 98;
        assert_eq!(inventory_next(Some(110), 100, offset, &tail).unwrap(), None);
        assert!(inventory_next(Some(150), 100, offset, &tail).is_err());
        tail.total = 101;
        assert!(inventory_next(Some(101), 100, offset, &tail).is_err());
        let mut page = fixture("C:\\", 99_990);
        assert!(!limit_inventory_page(99_990, &mut page, 100_000));
        assert!(limit_inventory_page(99_990, &mut page, 99_997));
        assert_eq!(page.rows.len(), 7);
        let temp = TestDir::new("inventory-overlap");
        let svc = Service::new(temp.0.clone(), temp.0.join("missing.dll"), true).unwrap();
        *svc.catalog.lock().unwrap() = Arc::new(Catalog {
            observed: 1,
            ..Default::default()
        });
        let id = svc.start("C:\\").unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        let job = loop {
            let job = svc.job(id).unwrap();
            if job.finished.is_some() {
                break job;
            }
            assert!(Instant::now() < deadline, "fixture inventory timed out");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(job.state, "complete", "{:?}", job.error);
        assert_eq!((job.downloaded, job.listed_total), (100_000, Some(100_000)));
        let id = job.snapshot_id.unwrap();
        let snapshot = svc.db.call(move |conn| db::snapshot(conn, id)).unwrap();
        assert_eq!(snapshot.count, 100_000);
        assert!(snapshot.current && snapshot.can_rollup());
        let files = svc.large_files(id).unwrap();
        assert!(
            svc.db
                .call(move |conn| db::snapshot(conn, id))
                .unwrap()
                .current
        );
        assert_eq!(files.len(), 111);
        assert!(files[0].path.ends_with("历史记录 104.log"));
        assert_eq!(files[0].bytes, (105 * 1024).to_string());
        assert_eq!(files.iter().filter(|item| item.bytes == "512").count(), 2);
        // 在已发布的独立文件上补算，确认搜索块失效后能按新代次重建。
        let (job, cancel) = svc.reserve("rollup", Some(snapshot.scope.clone())).unwrap();
        let result = svc.rollup(job, id, &cancel);
        assert!(result.is_ok(), "{result:?}");
        svc.complete(job, result);
        svc.db
            .read(move |conn| {
                let updated = db::snapshot(conn, id)?;
                assert!(updated.revision > snapshot.revision);
                let rows = db::find_directories_by_searches(
                    conn,
                    id,
                    &[
                        r"c:\合成测试目录 000000".into(),
                        r"c:\不存在的合成目录".into(),
                    ],
                )?;
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].bytes.as_deref(), Some("5632"));
                Ok(())
            })
            .unwrap();
        // 关闭后立即只读重开，确认后台发布完整，也避免依赖固定的等待时间。
        let home = svc.db.home.clone();
        drop(svc);
        let conn = db::open_readonly(&home).unwrap();
        let (expected, actual): (u32, u32) = conn.query_row(
            "SELECT i.blocks, (SELECT count(*) FROM directory_search_block WHERE snapshot=i.snapshot)
             FROM directory_search_index i JOIN snapshot s ON s.id=i.snapshot
             WHERE i.snapshot=?1 AND i.revision=s.revision", [id], |row| Ok((row.get(0)?, row.get(1)?))
        ).unwrap();
        assert!(expected > 1 && expected == actual);
    }

    #[test]
    fn rollup_preserves_unknowns_and_cancelled_snapshots() {
        let temp = TestDir::new("rollup");
        let svc = Service::new(temp.0.clone(), temp.0.join("missing.dll"), true).unwrap();
        let rows = fixture("C:\\", 0)
            .rows
            .into_iter()
            .take(2)
            .chain([NativeRow {
                path: r"C:\合成测试目录 000000\Nested".into(),
                bytes: None,
                attributes: None,
                modified: None,
            }])
            .collect();
        let prepared = db::prepare(
            "C:\\",
            rows,
            &Rules::load(&Catalog::default()).unwrap(),
            &[temp.0.as_path()],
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
        totals.build_parent_links();
        let mut scratch = String::new();
        for (file, bytes) in [
            (r"c:\合成测试目录 000000\nESTED\known.txt", Some(19)),
            (r"C:\合成测试目录 000000\other.txt", Some(23)),
            (r"C:\合成测试目录 000000\nested\unknown.txt", None),
            (r"C:\合成测试目录 000001\unknown.txt", None),
        ] {
            let parent = Path::new(file).parent().unwrap();
            let idx = totals.find_nearest(parent, &mut scratch).unwrap();
            totals.add_file_at(idx, bytes).unwrap();
        }
        totals.propagate_to_ancestors().unwrap();
        let mixed = totals.get_mut(dir).unwrap();
        assert_eq!(
            (mixed.bytes(), mixed.known_files, mixed.unknown_files),
            (Some(42), 2, 1)
        );
        assert_eq!(
            totals.get_mut(&dir.join("Nested")).unwrap().bytes(),
            Some(19)
        );
        assert_eq!(
            totals
                .get_mut(Path::new(r"C:\合成测试目录 000001"))
                .unwrap()
                .bytes(),
            None
        );
        let (job, cancel) = svc.reserve("rollup", Some(initial.scope.clone())).unwrap();
        assert_eq!(svc.cancel(job).unwrap().state, "cancelling");
        let cancelled = svc.rollup(job, id, &cancel);
        assert_eq!(
            cancelled.as_ref().unwrap_err().code,
            "cancelled_between_batches"
        );
        svc.complete(job, cancelled);
        let before = svc.db.call(move |conn| db::snapshot(conn, id)).unwrap();
        assert_eq!(before.revision, initial.revision);
        assert_eq!(before.size_source, "none");

        let (job, cancel) = svc.reserve("rollup", Some(initial.scope.clone())).unwrap();
        svc.rollup(job, id, &cancel).unwrap();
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
        for (sort, expected) in [
            (FileSort::SizeDesc, ["b.bin", "c.log", "a.txt"]),
            (FileSort::SizeAsc, ["a.txt", "c.log", "b.bin"]),
            (FileSort::NameAsc, ["a.txt", "b.bin", "c.log"]),
            (FileSort::NameDesc, ["c.log", "b.bin", "a.txt"]),
        ] {
            let mut entries = Vec::new();
            for offset in 0..3 {
                let files = svc
                    .directory_files(id, Some(page.rows[0].id), sort, offset, 1)
                    .unwrap();
                assert_eq!(files.next_offset, (offset < 2).then_some(offset + 1));
                entries.push(files.rows.into_iter().next().unwrap().name);
            }
            assert_eq!(entries, expected);
        }
    }

    #[test]
    fn preferences_and_live_explanations_survive_reclassify_and_clear() {
        use crate::settings::{AppSettings, Theme};
        use serde_json::json;
        use std::time::Duration;

        let temp = TestDir::new("preferences");
        let svc = Service::new(temp.0.clone(), temp.0.join("missing.dll"), true).unwrap();
        let mut catalog = Catalog {
            observed: 1,
            ..Default::default()
        };
        catalog
            .roots
            .insert("LocalAppData".into(), r"C:\Profile\AppData\Local".into());
        let path = r"C:\Profile\AppData\Local\Google\Chrome\User Data\Default\Cache";
        let other = r"C:\Profile\AppData\Local\ACME\Tool";
        let rows = db::prepare(
            "C:\\",
            vec![NativeRow {
                path: path.into(),
                bytes: Some(123),
                attributes: None,
                modified: None,
            }],
            &Rules::load(&catalog).unwrap(),
            &[temp.0.as_path()],
        )
        .unwrap();
        *svc.catalog.lock().unwrap() = Arc::new(catalog);
        let before = svc
            .db
            .call(move |conn| {
                let snap = db::begin(conn, "C:\\", "fixture", true, false, None)?;
                db::insert(conn, snap, rows)?;
                db::finish(conn, snap, "complete")
            })
            .unwrap();
        fs::write(
            temp.0.join("settings.json"),
            br#"{"theme":"dark","schedule":{"hours":6},"autoRollupSizes":true,"showFiles":false}"#,
        )
        .unwrap();
        let migrated = svc.preferences.settings().unwrap();
        assert_eq!(migrated.theme, Theme::Dark);
        assert!(migrated.show_files);
        let payload = serde_json::to_value(migrated).unwrap();
        assert!(payload.get("schedule").is_none() && payload.get("autoRollupSizes").is_none());
        assert!(svc.preferences.recovery_backup().is_none());
        fs::write(temp.0.join("settings.json"), b"{broken").unwrap();
        assert_eq!(svc.preferences.settings().unwrap(), AppSettings::default());
        let backup = svc.preferences.recovery_backup().unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"{broken");
        assert_eq!(svc.preferences.settings().unwrap(), AppSettings::default());
        assert_eq!(svc.preferences.recovery_backup().unwrap(), backup);
        assert_eq!(
            svc.test_path_explanation(other, false).unwrap().owner_level,
            Level::Heuristic
        );
        let settings = AppSettings {
            theme: Theme::Dark,
            snapshots_per_drive: 5,
            path_software_inference: false,
            ..Default::default()
        };
        svc.preferences
            .save_settings(
                serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap(),
            )
            .unwrap();
        assert_eq!(
            svc.test_path_explanation(other, false).unwrap().owner_level,
            Level::Unknown
        );

        let mut input = json!({
            "softwareName": "浏览器测试", "softwareCategory": "browser", "matchType": "root_path",
            "root": "LocalAppData", "pattern": " Google\\Chrome\\User Data\\Default\\Cache ",
            "purpose": "log", "junkClass": "log_temp", "deletability": "do_not_delete",
            "riskLevel": "high", "summary": "缓存的自定义说明", "impact": "由测试规则标为保护",
        });
        let rule = svc
            .preferences
            .save_rule(serde_json::from_value(input.clone()).unwrap())
            .unwrap();
        assert!(rule.id.starts_with("custom-"));
        assert!(rule.enabled && rule.apply_to_children && rule.updated_at > 0);
        assert_eq!(rule.pattern, "Google/Chrome/User Data/Default/Cache");
        assert_eq!(rule.system_scope, SystemScope::ThirdParty);
        let mut updated = rule.clone();
        updated.summary = "已更新".into();
        let updated = svc.preferences.save_rule(updated).unwrap();
        let entries = svc.explanation_rules().unwrap();
        assert!(!entries.builtin.is_empty() && !entries.rule_version.is_empty());
        assert!(entries.user_rules_path.ends_with("user-rules.json"));
        assert_eq!(entries.custom, std::slice::from_ref(&updated));

        let file = format!("{path}\\write.log");
        let explanation = svc.test_path_explanation(&file, true).unwrap();
        assert_eq!(explanation.candidates[0].name, "浏览器测试");
        assert_eq!(explanation.purpose, Purpose::Log);
        assert_eq!(explanation.classification.summary, "已更新");
        assert!(
            svc.test_path_explanation(r"C:\A\..\Windows", false)
                .is_err()
        );

        input["pattern"] = json!("..\\ignored");
        assert!(
            svc.preferences
                .import_rules(&json!({"rules": [input]}).to_string(), true)
                .is_err()
        );
        assert_eq!(svc.preferences.custom_rules().unwrap(), [updated]);
        let exported = svc.preferences.export_rules().unwrap();
        assert!(exported.contains("\n") && exported.contains("updatedAt"));
        let imported = svc.preferences.import_rules(&exported, false).unwrap();
        assert_eq!((imported.imported, imported.total), (1, 1));
        svc.preferences.delete_rule(&rule.id).unwrap();
        assert_eq!(
            svc.test_path_explanation(path, false).unwrap().purpose,
            Purpose::Cache
        );
        let imported = svc
            .preferences
            .import_rules(&format!("{{\"rules\":{exported}}}"), true)
            .unwrap();
        assert_eq!((imported.imported, imported.total), (1, 1));

        let snap = before.id;
        let job = svc.start_reclassify(snap).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let finished = loop {
            let status = svc.job(job).unwrap();
            if status.finished.is_some() {
                break status;
            }
            assert!(Instant::now() < deadline, "reclassification timed out");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(finished.kind, "reclassify");
        assert_eq!(
            (finished.state, finished.downloaded),
            ("complete", 1),
            "{:?}",
            finished.error
        );
        let (page, groups) = svc
            .db
            .call(move |conn| {
                let info = db::snapshot(conn, snap)?;
                Ok((
                    db::page(
                        conn,
                        snap,
                        info.revision,
                        db::View {
                            mode: db::Mode::All,
                            purpose: Some(Purpose::Log),
                            system_scope: Some(SystemScope::ThirdParty),
                            junk_class: Some(JunkClass::LogTemp),
                            deletability: Some(Deletability::DoNotDelete),
                            ..Default::default()
                        },
                        None,
                        10,
                    )?,
                    db::summary(conn, snap, true)?,
                ))
            })
            .unwrap();
        assert_eq!(page.snapshot.revision, before.revision + 1);
        assert_eq!(
            (
                page.rows[0].bytes.as_deref(),
                page.rows[0].attribution.owner_level
            ),
            (Some("123"), Level::Supported)
        );
        assert_eq!(groups.groups[0].1, "浏览器测试");
        assert_eq!(groups.groups.len(), 1);
        svc.clear().unwrap();
        assert!(svc.db.call(move |conn| db::snapshot(conn, snap)).is_err());
        assert_eq!(svc.preferences.settings().unwrap(), settings);
        assert_eq!(svc.preferences.custom_rules().unwrap()[0].id, rule.id);
        assert!(temp.0.join("settings.json").is_file() && temp.0.join("user-rules.json").is_file());

        let catalog = svc.catalog().unwrap();
        let cached_before = svc.rules(&catalog).unwrap();
        assert!(Arc::ptr_eq(&cached_before, &svc.rules(&catalog).unwrap()));
        let mut toggled = settings;
        toggled.path_software_inference = !toggled.path_software_inference;
        svc.preferences.save_settings(toggled).unwrap();
        let after_settings = svc.rules(&catalog).unwrap();
        assert!(!Arc::ptr_eq(&cached_before, &after_settings));
        assert!(Arc::ptr_eq(&after_settings, &svc.rules(&catalog).unwrap()));
    }
}
