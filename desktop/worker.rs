use crate::tree::{Entry, Filter, Item, Load};
use cpui::Waker;
use dir_lens::{
    db, growth,
    insights::StorageInsights,
    inspect::EntryRuntimeInspect,
    model::*,
    service::{self, Job, Service},
    settings::AppSettings,
    settings::CustomRule,
    storage,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, Sender},
    },
};

#[derive(Clone, Copy)]
pub enum Task {
    Inventory,
    DirectoryUpdate(i64),
    Rollup,
    Reclassify,
    Catalog,
}

pub enum Work {
    Classify,
    Admin(crate::admin::Request),
    Projects,
    Residue(i64, bool),
    Preferences(Option<AppSettings>),
    PathTrend(String),
    Map(Option<i64>),
    Diagnose,
    Probe,
    Client(crate::client::Request),
    Insights,
    Large,
    Duplicates(u64, Arc<db::duplicates::Progress>),
    Software,
    Compare(growth::SnapshotRef, growth::SnapshotRef, String),
    Breakdown(growth::SnapshotRef, growth::SnapshotRef, growth::Change),
    Refresh(u64, String, Option<i64>, Filter),
    Page(u64, Load, Filter),
    Start(Task, String),
    Cancel(u32),
    Inspect(u64, Box<Entry>, bool),
    Open(Option<i64>),
    Save(i64, u32, Annotation),
    Rule(Box<CustomRule>),
}

pub struct Inspection {
    pub detail: Option<Detail>,
    pub runtime: Option<Result<EntryRuntimeInspect>>,
    pub rule: Option<CustomRule>,
}

pub enum Event {
    Classified(Box<db::ClassificationSummary>),
    Migration(String),
    Admin(crate::admin::Reply),
    Projects(Vec<serde_json::Value>),
    Summary(Box<db::ClassificationSummary>),
    Residue(crate::analysis::Report),
    Preferences(AppSettings),
    History(Vec<Snapshot>, Vec<db::DirectoryUpdate>),
    Map(db::Page),
    Insights(Box<StorageInsights>),
    Large(Vec<LargeFileItem>),
    Duplicates(Option<db::duplicates::Report>),
    Software(Box<crate::catalog::CatalogView>),
    PathTrend(String, Vec<(String, Option<String>)>),
    Compared(growth::Comparison),
    Breakdown(growth::Breakdown),
    Connection(ProviderStatus, Vec<DriveInfo>, Option<PathBuf>, bool),
    Probe(ProviderStatus),
    ClientProgress(u8),
    Client(Result<crate::client::Reply>),
    Rows(u64, Option<Snapshot>, Load, Vec<Item>),
    Progress(Job),
    Inspection(u64, Result<Box<Inspection>>),
    Saved(Snapshot, Box<Detail>),
    RuleSaved,
    Opened,
    Error(Error),
    Fatal(Error),
}

pub fn prepare(home: PathBuf, fixture: bool, emit: service::JobEmitter) -> Result<Service> {
    let dll = std::env::current_exe()?
        .with_file_name("vendor")
        .join("everything/Everything64.dll");
    // 只有显式打开旧用户库时才识别早期 Windows 版的存储位置，避免便携包带入本机数据。
    let profile_home = std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".dir-lens"));
    let isolated = fixture
        || std::env::var_os("DIR_LENS_ACCEPTANCE_DIR").is_some()
        || profile_home.as_ref() != Some(&home);
    let mut legacy = Vec::new();
    if !isolated && let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        let root = PathBuf::from(dir);
        legacy.push(root.join("local.dir-lens.desktop"));
        legacy.push(root.join("local.folder-inspector.desktop"));
    }
    let storage = storage::initialize(home, &legacy, isolated, fixture)?;
    Service::with_storage(storage, dll, fixture, Some(emit))
}

fn inspect(
    svc: &Service,
    snap: &Snapshot,
    e: &Entry,
    check_processes: bool,
) -> Result<Box<Inspection>> {
    let id = snap.id;
    let detail = if let Some(node) = e.id {
        Some(
            svc.db
                .read(move |conn| db::node(conn, id, node).map(db::detail))?,
        )
    } else {
        None
    };
    let runtime = (check_processes && snap.require_current().is_ok()).then(|| {
        svc.inspect_entry_runtime(
            id,
            e.id,
            e.id.is_none().then(|| e.path.clone()),
            e.bytes.clone(),
            e.attrs,
        )
    });
    let rule = svc.preferences.custom_rules()?.into_iter().find(|r| {
        r.match_type == dir_lens::settings::CustomMatchType::PathPrefix
            && r.pattern.replace('/', "\\") == e.path
    });
    Ok(Box::new(Inspection {
        detail,
        runtime,
        rule,
    }))
}

fn save(svc: &Service, id: i64, node: i64, rev: u32, note: Annotation) -> Result<Event> {
    if note.note.chars().count() > 1000 || note.owner.chars().count() > 120 {
        return Err(Error::new("limits", "备注最多 1000 字，归属最多 120 字"));
    }
    let info = svc
        .db
        .read(move |c| db::node(c, id, node).map(|n| n.info))?;
    info.require_current()?;
    service::verify_volume(&info)?;
    svc.during_annotation(|| {
        svc.db
            .call(move |c| db::save_annotation(c, id, node, rev, note))
    })?;
    let saved = svc.db.read(move |c| db::node(c, id, node))?;
    Ok(Event::Saved(
        saved.info.clone(),
        Box::new(db::detail(saved)),
    ))
}

pub fn run(home: PathBuf, fixture: bool, rx: Receiver<Work>, tx: Sender<Event>, wake: Waker) {
    let notify = Arc::new(move |event| {
        let _ = tx.send(event);
        wake.wake();
    });
    let jobs = notify.clone();
    let svc = match prepare(
        home,
        fixture,
        Arc::new(move |job| jobs(Event::Progress(job.clone()))),
    ) {
        Ok(s) => s,
        Err(e) => {
            notify(Event::Fatal(e));
            return;
        }
    };
    if !fixture {
        let status = svc.data_status();
        if let Some(message) = status.migration_error.or(status.migration_notice) {
            notify(Event::Migration(message));
        } else if status.is_fallback {
            notify(Event::Migration(
                "已使用备用数据目录，请在设置中核对。".into(),
            ));
        }
        let prefetch = svc.clone();
        std::thread::spawn(move || {
            let _ = prefetch.catalog();
        });
    }
    let connection = |diagnosis| {
        let provider = svc.provider();
        let path = if fixture {
            None
        } else {
            crate::client::detect(&svc)
        };
        Event::Connection(provider, svc.drives(), path, diagnosis)
    };
    let mut snapshot: Option<Snapshot> = None;
    let mut summary_cache: Option<(i64, u32, db::Summary)> = None;
    let mut class_cache: Option<(i64, u32, db::ClassificationSummary)> = None;
    let mut projects_cache: Option<(i64, u32, Vec<serde_json::Value>)> = None;
    let get_summary =
        |svc: &Service, s: &Snapshot, cache: &mut Option<(i64, u32, db::Summary)>| -> Result<db::Summary> {
            if let Some((cid, crev, cached)) = cache.as_ref()
                && *cid == s.id
                && *crev == s.revision
            {
                return Ok(cached.clone());
            }
            let id = s.id;
            let loaded = svc.db.read(move |c| db::summary(c, id, true))?;
            *cache = Some((s.id, s.revision, loaded.clone()));
            Ok(loaded)
        };
    let get_classification = |svc: &Service,
                              s: &Snapshot,
                              cache: &mut Option<(i64, u32, db::ClassificationSummary)>|
     -> Result<db::ClassificationSummary> {
        if let Some((cid, crev, cached)) = cache.as_ref()
            && *cid == s.id
            && *crev == s.revision
        {
            return Ok(cached.clone());
        }
        let id = s.id;
        let loaded = svc.db.read(move |c| db::classification_summary(c, id))?;
        *cache = Some((s.id, s.revision, loaded.clone()));
        Ok(loaded)
    };
    for work in rx {
        let result = (|| -> Result<Option<Event>> {
            let current = || {
                snapshot
                    .as_ref()
                    .ok_or_else(|| Error::new("no_snapshot", "请先采集目录"))
            };
            Ok(Some(match work {
                Work::Admin(request) => Event::Admin(crate::admin::handle(&svc, request)?),
                Work::Classify => {
                    let s = current()?;
                    Event::Classified(Box::new(get_classification(&svc, s, &mut class_cache)?))
                }
                Work::Projects => {
                    let s = current()?;
                    let values = if let Some((cid, crev, cached)) = projects_cache.as_ref()
                        && *cid == s.id
                        && *crev == s.revision
                    {
                        cached.clone()
                    } else {
                        let (id, rev) = (s.id, s.revision);
                        let data = svc.db.read(move |conn| db::project_usage(conn, id, rev))?;
                        let built: Vec<serde_json::Value> = data
                            .into_iter()
                            .map(serde_json::to_value)
                            .collect::<std::result::Result<_, _>>()?;
                        projects_cache = Some((id, rev, built.clone()));
                        built
                    };
                    Event::Projects(values)
                }
                Work::Residue(base, check) => {
                    let s = current()?;
                    let summary = get_summary(&svc, s, &mut summary_cache)?;
                    Event::Residue(crate::analysis::residue(
                        &svc,
                        s,
                        &summary,
                        base,
                        check,
                        fixture,
                    )?)
                }
                Work::Diagnose => connection(true),
                Work::Probe => Event::Probe(svc.provider()),
                Work::Client(request) => Event::Client(crate::client::handle(&svc, request, |n| {
                    notify(Event::ClientProgress(n));
                })),
                Work::Preferences(request) => Event::Preferences(match request {
                    None => svc.preferences.settings()?,
                    Some(value) => svc.preferences.save_settings(value)?,
                }),
                Work::Compare(before, after, search) => Event::Compared(
                    svc.db
                        .read(move |conn| growth::search_changes(conn, before, after, &search))?,
                ),
                Work::Breakdown(before, after, parent) => Event::Breakdown(
                    svc.db
                        .read(move |conn| growth::breakdown(conn, before, after, parent))?,
                ),
                Work::Map(parent) => {
                    let s = current()?;
                    let (id, rev) = (s.id, s.revision);
                    Event::Map(svc.db.read(move |conn| {
                        db::page(
                            conn,
                            id,
                            rev,
                            db::View {
                                sort: db::Sort::Largest,
                                mode: db::Mode::Branch,
                                parent,
                                ..Default::default()
                            },
                            None,
                            100,
                        )
                    })?)
                }
                Work::Large => Event::Large(svc.large_files(current()?.id)?),
                Work::Duplicates(minimum, progress) => Event::Duplicates(
                    db::duplicates::scan(&svc.db, current()?.id, minimum, &progress)?,
                ),
                Work::Software => {
                    let s = current()?;
                    let summary = get_summary(&svc, s, &mut summary_cache)?;
                    Event::Software(Box::new(crate::catalog::from_summary(&svc, summary)?))
                }
                Work::PathTrend(path) => {
                    let s = current()?;
                    let ids: Vec<_> = svc
                        .snapshots(s.scope.clone())?
                        .into_iter()
                        .filter(|a| {
                            a.id <= s.id
                                && a.state == "complete"
                                && a.source == s.source
                                && a.volume_id == s.volume_id
                                && a.size_source == s.size_source
                        })
                        .take(12)
                        .collect();
                    let needle = path.clone();
                    let points = svc.db.read(move |c| {
                        ids.iter()
                            .rev()
                            .map(|a| {
                                let bytes = match db::find_directory(c, a.id, &needle) {
                                    Ok(d) => d.bytes,
                                    Err(e)
                                        if matches!(e.code, "node_missing" | "ambiguous_path") =>
                                    {
                                        None
                                    }
                                    Err(e) => return Err(e),
                                };
                                Ok((
                                    format!(
                                        "#{}  {}",
                                        a.id,
                                        crate::zh::date(Some(a.started as i64))
                                    ),
                                    bytes,
                                ))
                            })
                            .collect::<Result<Vec<_>>>()
                    })?;
                    Event::PathTrend(path, points)
                }
                Work::Insights => Event::Insights(Box::new(svc.storage_insights(current()?.id)?)),
                Work::Refresh(epoch, scope, preview, filter) => {
                    if preview.is_none() {
                        notify(connection(false));
                    }
                    let all = svc.snapshots(scope)?;
                    snapshot = all
                        .iter()
                        .find(|s| Some(s.id) == preview)
                        .or_else(|| all.iter().find(|s| s.current && s.state == "complete"))
                        .or_else(|| all.iter().find(|s| s.state == "partial"))
                        .cloned();
                    let updates = if let Some(s) = &snapshot {
                        let scope = s.scope.clone();
                        let volume = s.volume_id.clone();
                        svc.db.read(move |c| db::directory_updates(c, &scope, &volume))?
                    } else {
                        Vec::new()
                    };
                    notify(Event::History(all, updates));
                    let rows = match &snapshot {
                        Some(s) => filter.read(&svc, s, &Load::Root)?,
                        None => Vec::new(),
                    };
                    Event::Rows(epoch, snapshot.clone(), Load::Root, rows)
                }
                Work::Page(epoch, load, filter) => {
                    let snap = current()?;
                    if matches!(load, Load::Root)
                        && filter.mode == db::Mode::Junk
                        && snap.state == "complete"
                        && filter.junk.is_none()
                        && filter.query.is_empty()
                    {
                        notify(Event::Summary(Box::new(get_classification(
                            &svc,
                            snap,
                            &mut class_cache,
                        )?)));
                    }
                    let rows = filter.read(&svc, snap, &load)?;
                    Event::Rows(epoch, snapshot.clone(), load, rows)
                }
                Work::Inspect(token, e, check_processes) => {
                    if check_processes
                        && let Some(snap) = snapshot.clone()
                    {
                        let svc = svc.clone();
                        let notify = notify.clone();
                        std::thread::spawn(move || {
                            notify(Event::Inspection(
                                token,
                                inspect(&svc, &snap, &e, true),
                            ));
                        });
                        return Ok(None);
                    }
                    Event::Inspection(
                        token,
                        current().and_then(|s| inspect(&svc, s, &e, check_processes)),
                    )
                }
                Work::Start(task, scope) => {
                    match task {
                        Task::Catalog => svc.refresh_catalog()?,
                        Task::Inventory => svc.start(&scope)?,
                        Task::DirectoryUpdate(node) => {
                            let s = current()?;
                            svc.start_directory_update(s.id, s.revision, node)?
                        }
                        Task::Rollup => svc.start_rollup(current()?.id)?,
                        Task::Reclassify => svc.start_reclassify(current()?.id)?,
                    };
                    return Ok(None);
                }
                Work::Cancel(id) => {
                    svc.cancel(id)?;
                    return Ok(None);
                }
                Work::Open(node) => {
                    svc.open_directory(current()?.id, node)?;
                    Event::Opened
                }
                Work::Save(node, rev, note) => {
                    let event = save(&svc, current()?.id, node, rev, note)?;
                    if let Event::Saved(s, _) = &event {
                        snapshot = Some(s.clone());
                    }
                    event
                }
                Work::Rule(rule) => {
                    svc.preferences.save_rule(*rule)?;
                    Event::RuleSaved
                }
            }))
        })();
        match result {
            Ok(Some(e)) => notify(e),
            Err(e) => notify(Event::Error(e)),
            Ok(None) => {}
        }
    }
}
