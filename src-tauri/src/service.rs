use crate::{
    db::{self, Db},
    everything::{BATCH, Everything},
    model::*,
    rules::Rules,
    software::{self, Catalog},
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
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
        Ok(Self {
            db: Db::open(root.join("analysis"))?,
            sdk: Everything::spawn(dll),
            queue: Default::default(),
            catalog: Default::default(),
            _lock: Arc::new(lock),
            fixture,
            root,
        })
    }
    pub fn provider(&self) -> ProviderStatus {
        if self.fixture {
            ProviderStatus::new("fixture")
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
        let db_scope = scope.to_owned();
        let snapshot = self
            .db
            .call(move |conn| db::begin(conn, &db_scope, source, size, attrs))?;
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
                    .query(Path::new(scope), offset, size, cancel.clone())?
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
        if guard.observed > 0 {
            return guard.clone();
        }
        drop(guard);
        let latest = Arc::new(software::collect());
        guard = self.catalog.lock().expect("software lock");
        if guard.observed == 0 {
            *guard = latest;
        }
        guard.clone()
    }
    pub fn data_status(&self) -> AppData {
        let bytes = |path: &Path| fs::metadata(path).map_or(0, |info| info.len());
        let cache = ["inventory.sqlite3", "inventory.sqlite3-journal"]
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
fn fixture(scope: &str, offset: u32) -> crate::everything::Batch {
    let total = 100_000;
    let received = BATCH.min(total - offset);
    let rows = (offset..offset + received)
        .map(|i| NativeRow {
            path: PathBuf::from(format!("{scope}合成测试目录 {i:06}")),
            bytes: None,
            attributes: None,
        })
        .collect();
    crate::everything::Batch {
        rows,
        received,
        total,
    }
}
