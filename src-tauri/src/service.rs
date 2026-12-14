use crate::{
    db::{self, Db},
    everything::{BATCH, Batch, Everything, FIRST_BATCH},
    model::*,
    rules::{self, ExplanationRulesPayload, Rules},
    settings::Store,
    software::{self, Catalog},
    storage::{self, DataDirProposal, StoragePaths},
};
use serde::Serialize;
use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::ffi::OsStrExt,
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
        GetVolumeNameForVolumeMountPointW,
    },
    core::PCWSTR,
};

const INVENTORY_OVERLAP: u32 = 32;
const ROLLUP_OVERLAP: u32 = 64;
const ROLLUP_MAX_PAGES: u32 = 4096;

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
}
struct CachedRules {
    catalog: Arc<Catalog>,
    version: u64,
    rules: Arc<Rules>,
}
#[derive(Clone)]
pub struct Service {
    pub db: Db,
    pub sdk: Everything,
    pub check: Arc<crate::duplicates::Check>,
    pub preferences: Arc<Store>,
    queue: Arc<Mutex<Queue>>,
    admission: Arc<Mutex<()>>,
    catalog: Arc<Mutex<Arc<Catalog>>>,
    catalog_init: Arc<Mutex<()>>,
    rules_cache: Arc<Mutex<Option<CachedRules>>>,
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
    #[cfg(test)]
    pub fn new(root: PathBuf, dll: PathBuf, fixture: bool) -> Result<Self> {
        let storage = storage::initialize(root, &[], true, fixture)?;
        Self::with_storage(storage, dll, fixture)
    }

    pub fn with_storage(storage: StoragePaths, dll: PathBuf, fixture: bool) -> Result<Self> {
        let service = Self {
            db: Db::open(storage.data_dir.join("analysis"))?,
            sdk: if fixture {
                Everything::disconnected()
            } else {
                Everything::spawn(dll)
            },
            check: Default::default(),
            preferences: Arc::new(Store::new(storage.config_dir.clone())),
            queue: Default::default(),
            admission: Default::default(),
            catalog: Default::default(),
            catalog_init: Default::default(),
            rules_cache: Default::default(),
            _app_lock: storage._app_lock,
            _data_lock: storage._data_lock,
            fixture,
            config_dir: storage.config_dir,
            data_dir: storage.data_dir,
            is_default_data_dir: storage.is_default_data_dir,
            migration_notice: storage.notice,
            migration_error: storage.error,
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
    fn reserve(&self, kind: &'static str, scope: Option<String>) -> Result<(u32, Arc<AtomicBool>)> {
        let _gate = self.admission.lock().expect("admission lock");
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
    pub fn during_annotation<T>(&self, save: impl FnOnce() -> Result<T>) -> Result<T> {
        let _gate = self.admission.lock().expect("admission lock");
        let queue = self.queue.lock().expect("job lock");
        if queue.items.iter().any(|item| {
            item.view.finished.is_none() && matches!(item.view.kind, "reclassify" | "rollup")
        }) {
            return Err(Error::new(
                "job_busy",
                "请等待补算或重新识别任务结束后再修改标注",
            ));
        }
        drop(queue);
        save()
    }
    pub fn start(&self, scope: &str) -> Result<u32> {
        self.start_on_volume(scope, None)
    }

    pub fn start_on_volume(&self, scope: &str, expected: Option<String>) -> Result<u32> {
        let scope = checked_scope(scope)?;
        let (id, cancel) = self.reserve("inventory", Some(scope.clone()))?;
        let svc = self.clone();
        self.spawn_job(id, "inventory", move || {
            let clock = Instant::now();
            let retain = match svc.preferences.settings() {
                Ok(settings) => settings.snapshots_per_drive,
                Err(error) => return svc.complete(id, Err(error)),
            };
            let result = svc.inventory(id, &scope, &cancel, clock, expected.as_deref());
            let state = match &result {
                Ok(()) => "complete",
                Err(e) if e.code.starts_with("cancelled") => "cancelled",
                Err(e) if e.code == "inventory_limit" => "partial",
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
                let finish = svc.db.write_task(move |conn| {
                    db::finish_with_retention(conn, snapshot_id, publish_state, retain)
                });
                match finish {
                    Ok(_) if publish_state == "cancelled" && result.is_ok() => {
                        Err(Error::new("cancelled_between_batches", "发布前已停止采集"))
                    }
                    Ok(_) => result,
                    Err(e) => {
                        let _ = svc
                            .db
                            .write_task(move |conn| db::finish(conn, snapshot_id, "failed"));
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
                Err(e) if e.code == "inventory_limit" => "partial",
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
        expected: Option<&str>,
    ) -> Result<()> {
        let status = self.provider();
        if !matches!(status.state, "ready" | "fixture") {
            return Err(status
                .error
                .unwrap_or_else(|| Error::new("provider_not_ready", status.state)));
        }
        let size = status.folder_size == Some(true);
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
        // 定时任务可能在换盘或休眠后才获得执行机会，不能只依赖盘符。
        if expected.is_some_and(|id| id != volume.volume_id || volume.drive_type != "fixed") {
            return Err(Error::new(
                "volume_changed",
                "定期快照的目标卷已变化，本次未采集",
            ));
        }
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
        let catalog = self.catalog();
        let rules = self.rules(&catalog)?;
        let mut end: u32 = 0;
        let mut processed = 0;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(Error::new("cancelled_between_batches", "已停止后续批次"));
            }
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
            let next = next_page_end(end, offset, &batch);
            let limited = limit_inventory_page(offset, &mut batch, db::MAX_ROWS);
            let prepared = db::prepare(
                scope,
                batch.rows,
                &rules,
                &[self.config_dir.as_path(), self.data_dir.as_path()],
            )?;
            let added = self
                .db
                .write_task(move |conn| db::insert(conn, snapshot, prepared))?;
            processed += added;
            self.update(id, |job| {
                job.downloaded = processed.min(batch.total);
                job.listed_total = Some(batch.total);
                if added > 0 && job.first_batch_ms.is_none() {
                    job.first_batch_ms = Some(clock.elapsed().as_millis() as u64);
                }
            });
            if limited {
                return Err(Error::new(
                    "inventory_limit",
                    "达到本次目录导入预算，保留为部分数据",
                ));
            }
            let Some(next) = next else {
                if offset.saturating_add(batch.received) < batch.total {
                    return Err(Error::new(
                        "inventory_incomplete",
                        "目录索引分页提前停止，请重新采集",
                    ));
                }
                if !self.fixture {
                    verify_mount(scope, &mounted)?;
                }
                return Ok(());
            };
            end = next;
        }
    }
    pub fn snapshots(&self, scope: String) -> Result<Vec<Snapshot>> {
        let mounted = if self.fixture {
            "fixture".to_string()
        } else {
            volume_id(&scope)
        };
        self.db.call(move |conn| {
            let mut entries = db::snapshots(conn, &scope)?;
            entries.retain(|entry| entry.volume_id.is_empty() || entry.volume_id == mounted);
            Ok(entries)
        })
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
        if info.source != db::SOURCE || !path.is_dir() {
            return Err(Error::new(
                "open_directory",
                "目录已移动、已删除或无访问权限",
            ));
        }
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        verify_volume(&info)?;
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

    pub fn compare_files(
        &self,
        id: i64,
        paths: [String; 2],
        bytes: String,
        progress: impl Fn(u32),
    ) -> Result<crate::duplicates::Verdict> {
        let _guard = self
            .check
            .running
            .try_lock()
            .map_err(|_| Error::new("busy", "另有文件校验正在进行"))?;
        self.check.cancel.store(false, Ordering::Relaxed);
        let info = self.db.call(move |conn| db::snapshot(conn, id))?;
        info.require_current()?;
        if self.fixture || !info.volume_id.contains(r"\volume{") {
            return Err(Error::new("scope", "仅支持本地卷的真实文件"));
        }
        // 只允许本次索引查询仍能确认的候选，不能把前端参数当作任意文件读取入口。
        let indexed = self.large_files(id)?;
        if paths[0] == paths[1]
            || !paths.iter().all(|path| {
                !path.contains('�')
                    && path.matches(':').count() == 1
                    && indexed.iter().any(|(p, n, _)| p == path && n == &bytes)
            })
        {
            return Err(Error::new(
                "file_changed",
                "候选列表已变化，请刷新后重新选择",
            ));
        }
        let size = bytes.parse().map_err(|_| Error::new("size", "大小无效"))?;
        let result = crate::duplicates::compare(
            [Path::new(&paths[0]), Path::new(&paths[1])],
            size,
            &self.check.cancel,
            progress,
        )?;
        let latest = self.db.call(move |conn| db::snapshot(conn, id))?;
        latest.require_current()?;
        verify_volume(&latest)?;
        Ok(result)
    }

    pub fn large_files(&self, id: i64) -> Result<Vec<(String, String, Option<i64>)>> {
        let (info, root) = self
            .db
            .read(move |conn| db::directory_path(conn, id, None))?;
        let mut batch = if self.fixture {
            fixture_rollup(&info.scope)
        } else {
            self.sdk.largest_files(&root)?
        };
        let latest = self.db.call(move |conn| db::snapshot(conn, id))?;
        latest.require_current()?;
        if latest.revision != info.revision || latest.volume_id != info.volume_id {
            return Err(Error::new("snapshot_stale", "快照已更新，请重新读取文件"));
        }
        verify_volume(&latest)?;
        batch.rows.sort_by_key(|row| std::cmp::Reverse(row.bytes));
        let mut files = Vec::new();
        for row in batch.rows {
            if !in_scope(&info.scope, &row.path) || row.path.file_name().is_none() {
                return Err(Error::new("sdk_scope", "SDK 返回了卷范围以外的文件"));
            }
            if let Some(bytes) = row.bytes.filter(|size| *size > 0) {
                files.push((
                    row.path.to_string_lossy().into_owned(),
                    bytes.to_string(),
                    row.modified,
                ));
            }
        }
        Ok(files)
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
        let catalog = self.catalog();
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
            let result = svc.rollup(id, info, &cancel);
            svc.complete(id, result);
        })?;
        Ok(id)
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
        self.db
            .write_task(move |conn| db::publish_rollup(conn, snapshot_id, info.revision, sizes))
    }

    fn rules(&self, catalog: &Arc<Catalog>) -> Result<Arc<Rules>> {
        let version = self.preferences.version();
        if let Some(cached) = self.rules_cache.lock().expect("rules cache").as_ref()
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
            *self.rules_cache.lock().expect("rules cache") = Some(CachedRules {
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
        let catalog = self.catalog();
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
        if !info.current || info.state != "complete" {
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
                let catalog = if svc.fixture {
                    svc.catalog()
                } else {
                    Arc::new(svc.collect_catalog())
                };
                let worker = svc.clone();
                let published = catalog.clone();
                // 独立 WAL 写连接保留原子发布，主连接在提交前仍可读取旧版。
                {
                    let mut conn =
                        rusqlite::Connection::open(svc.db.home.join("inventory.sqlite3"))?;
                    conn.execute_batch(
                        "PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-32000; PRAGMA max_page_count=524288;",
                    )?;
                    let rules = worker.rules(&catalog)?;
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
                            worker
                                .begin_publish(id, &cancel)
                                .then_some(())
                                .ok_or_else(cancelled)
                        },
                    )?;
                }
                *svc.catalog.lock().expect("software lock") = published;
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
        })?;
        Ok(id)
    }
    fn collect_catalog(&self) -> Catalog {
        // 合成验收不可混入本机软件、快捷方式或程序路径。
        if self.fixture {
            return Catalog {
                observed: now(),
                ..Default::default()
            };
        }
        software::collect(
            self.preferences
                .settings()
                .is_ok_and(|s| s.path_software_inference),
        )
    }

    pub fn catalog(&self) -> Arc<Catalog> {
        let current = self.catalog.lock().expect("software lock").clone();
        if current.observed != 0 {
            return current;
        }
        let _init = self.catalog_init.lock().expect("catalog init");
        let current = self.catalog.lock().expect("software lock").clone();
        if current.observed != 0 {
            return current;
        }
        let service = self.clone();
        // 使用独立线程，避免复用已初始化为 STA 的对话框线程。
        let collected = std::thread::spawn(move || service.collect_catalog())
            .join()
            .expect("catalog worker");
        let mut guard = self.catalog.lock().expect("software lock");
        if guard.observed == 0 {
            *guard = Arc::new(collected);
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
            .map(|name| bytes(&self.data_dir.join(name)))
            .sum::<u64>();
        let webview_dir = self.data_dir.join("webview");
        let (webview, webview_complete) = if webview_dir.is_dir() {
            own_bytes(&webview_dir, 20000)
        } else {
            (0, true)
        };
        let (total, data_complete) = own_bytes(&self.data_dir, 20000);
        AppData {
            settings_backup: self.preferences.recovery_backup(),
            config_path: self.config_dir.to_string_lossy().into_owned(),
            path: self.data_dir.to_string_lossy().into_owned(),
            is_default_data_dir: self.is_default_data_dir,
            pending_data_dir: storage::read_pending(&self.config_dir),
            migration_notice: self.migration_notice.clone(),
            migration_error: self.migration_error.clone(),
            cache_bytes: cache.to_string(),
            log_bytes: log.to_string(),
            webview_bytes: webview.to_string(),
            managed_bytes: total.to_string(),
            complete: data_complete && webview_complete,
        }
    }
    fn migration_required_bytes(&self) -> u64 {
        let logs = ["activity.log", "activity.previous.log"]
            .iter()
            .map(|name| fs::metadata(self.data_dir.join(name)).map_or(0, |m| m.len()))
            .sum::<u64>();
        storage::bytes_on_disk(&self.db.home).saturating_add(logs)
    }
    pub fn propose_data_dir(&self, picked: PathBuf) -> Result<DataDirProposal> {
        if self.fixture {
            return Err(Error::new(
                "storage_fixture",
                "合成快照模式不支持更改数据目录",
            ));
        }
        let required = self.migration_required_bytes();
        let (target, free) =
            storage::resolve_picked_dir(&picked, &self.config_dir, &self.data_dir, required)?;
        let is_default = storage::same_path(&target, &self.config_dir);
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
        let _gate = self.admission.lock().expect("admission lock");
        let queue = self.queue.lock().expect("job lock");
        if queue.items.iter().any(|j| j.view.finished.is_none()) {
            return Err(Error::new("job_busy", "请等待后台任务结束后再迁移数据目录"));
        }
        drop(queue);
        let required = self.migration_required_bytes();
        storage::schedule_migration(
            &self.config_dir,
            &self.data_dir,
            target_path.map(PathBuf::from),
            required,
            copy_existing,
        )?;
        Ok(self.data_status())
    }
    pub fn cancel_data_dir_migration(&self) -> Result<AppData> {
        storage::cancel_migration(&self.config_dir)?;
        Ok(self.data_status())
    }
    pub fn remove_snapshot(&self, id: i64, revision: u32) -> Result<()> {
        self.maintain_cache(move |conn| db::remove_snapshot(conn, id, revision))
    }
    pub fn clear(&self) -> Result<()> {
        self.maintain_cache(db::clear)
    }
    fn maintain_cache(
        &self,
        work: impl FnOnce(&mut rusqlite::Connection) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let _gate = self.admission.lock().expect("admission lock");
        let queue = self.queue.lock().expect("job lock");
        if queue.items.iter().any(|j| j.view.finished.is_none()) {
            return Err(Error::new("job_busy", "后台任务结束后可管理分析缓存"));
        }
        drop(queue);
        self.db.call(work)
    }
    fn log(&self, job: &Job) {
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

fn limit_inventory_page(offset: u32, batch: &mut Batch, limit: u32) -> bool {
    // 按 SDK 原始位置计算预算，重叠段不重复占用名额。最后一页也可能越界。
    let remaining = limit.saturating_sub(offset);
    batch.rows.truncate(remaining as usize);
    batch.received > remaining || (batch.received == remaining && batch.total > limit)
}

fn next_page_end(previous_end: u32, offset: u32, batch: &Batch) -> Option<u32> {
    let end = offset.saturating_add(batch.received);
    (batch.received > 0 && end > previous_end && end < batch.total).then_some(end)
}

fn collect_rollup_sizes(
    scope: &str,
    sizes: &mut db::RollupSizes,
    cancel: &AtomicBool,
    mut query: impl FnMut(u32) -> Result<Batch>,
    mut progress: impl FnMut(u32, u32),
) -> Result<()> {
    let mut end: u32 = 0;
    let mut processed = 0;
    let mut prev_page = HashSet::new();
    let mut cur_page = HashSet::new();
    for _ in 0..ROLLUP_MAX_PAGES {
        check_rollup_cancel(cancel)?;
        // shortcut: handles adjacent-page shifts within the overlap; exact totals under heavy churn need a stable index view.
        let offset = end.saturating_sub(ROLLUP_OVERLAP);
        let batch = query(offset)?;
        let next = next_page_end(end, offset, &batch);
        for row in batch.rows {
            check_rollup_cancel(cancel)?;
            let parent = row
                .path
                .parent()
                .ok_or_else(|| Error::new("sdk_scope", "文件缺少父目录"))?;
            let directory = sizes.get_mut(parent).map(|size| size.node_id);
            let path = (
                directory,
                directory.is_none().then(|| parent.to_owned()),
                row.path.file_name().map(ToOwned::to_owned),
            );
            let seen = prev_page.contains(&path);
            if cur_page.insert(path) && !seen {
                add_file_size(scope, sizes, &row)?;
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

fn add_file_size(scope: &str, sizes: &mut db::RollupSizes, row: &NativeRow) -> Result<()> {
    if !in_scope(scope, &row.path) || row.path.file_name().is_none() {
        return Err(Error::new("sdk_scope", "SDK 返回了卷范围以外的文件"));
    }
    for parent in row.path.ancestors().skip(1) {
        if let Some(total) = sizes.get_mut(parent) {
            if let Some(bytes) = row.bytes {
                total.known_sum = total.known_sum.checked_add(bytes).ok_or_else(|| {
                    Error::new("size_overflow", "目录汇总大小超出 SQLite 整数范围")
                })?;
                total.known_files += 1;
            } else {
                total.unknown_files += 1;
            }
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

fn volume_id(scope: &str) -> String {
    use windows::{Win32::NetworkManagement::WNet::WNetGetConnectionW, core::PWSTR};
    let root: Vec<_> = scope.encode_utf16().chain([0]).collect();
    let ptr = PCWSTR(root.as_ptr());
    let mut serial = 0;
    if unsafe { GetVolumeInformationW(ptr, None, Some(&mut serial), None, None, None) }.is_err() {
        return String::new();
    }
    // 卷 GUID 区分本机挂载，序列号还能识别原地重新格式化。网络映射用共享路径。
    let mut name = [0u16; 1024];
    if unsafe { GetVolumeNameForVolumeMountPointW(ptr, &mut name) }.is_err() {
        if unsafe { GetDriveTypeW(ptr) } != 4 {
            return String::new();
        }
        let local = [root[0], b':' as u16, 0];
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
    format!(
        "{serial:08X}:{}",
        String::from_utf16_lossy(&name[..len]).to_lowercase()
    )
}

pub fn verify_volume(info: &Snapshot) -> Result<()> {
    #[cfg(any(test, debug_assertions))]
    if info.volume_id == "fixture" {
        return Ok(());
    }
    verify_mount(&info.scope, &info.volume_id)
}

fn verify_mount(scope: &str, expected: &str) -> Result<()> {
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
        volume_id: volume_id(scope),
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
        volume_id: "fixture".into(),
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
    pub pending_data_dir: Option<String>,
    pub migration_notice: Option<String>,
    pub migration_error: Option<String>,
    pub cache_bytes: String,
    pub log_bytes: String,
    pub webview_bytes: String,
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
    fn inventory_overlap_preserves_the_complete_fixture_snapshot() {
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
        // 换盘时，过期计划不能覆盖当前快照或触发保留策略。
        let mismatch = svc
            .start_on_volume("C:\\", Some("old-volume".into()))
            .unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while svc.job(mismatch).unwrap().finished.is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            svc.job(mismatch).unwrap().error.unwrap().code,
            "volume_changed"
        );
        assert!(
            svc.db
                .call(move |conn| db::snapshot(conn, id))
                .unwrap()
                .current
        );
        assert_eq!(files.len(), 111);
        assert!(files[0].0.ends_with("历史记录 104.log"));
        assert_eq!(files[0].1, (105 * 1024).to_string());
        assert_eq!(files.iter().filter(|(_, size, _)| size == "512").count(), 2);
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
        for (file, bytes) in [
            (r"c:\合成测试目录 000000\nESTED\known.txt", Some(19)),
            (r"C:\合成测试目录 000000\other.txt", Some(23)),
            (r"C:\合成测试目录 000000\nested\unknown.txt", None),
            (r"C:\合成测试目录 000001\unknown.txt", None),
        ] {
            add_file_size(
                "C:\\",
                &mut totals,
                &NativeRow {
                    path: file.into(),
                    bytes,
                    attributes: None,
                    modified: None,
                },
            )
            .unwrap();
        }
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

        let catalog = svc.catalog();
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
