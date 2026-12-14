use crate::{
    db::{self, ClassificationSummary, Cursor, Page, Summary, View},
    growth::{self, Comparison, SnapshotRef},
    model::*,
    report::{self, Export, Format},
    rules::ExplanationRulesPayload,
    service::{AppData, Job, Service},
    settings::{AppSettings, CustomRule, CustomRuleInput, ImportRulesResult},
    software::{SoftwareRecord, decode},
};
use serde::Serialize;
use tauri::{AppHandle, State, async_runtime::spawn_blocking};
use tauri_plugin_dialog::DialogExt;

async fn background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(work)
        .await
        .map_err(|e| Error::new("worker", e.to_string()))?
}
#[tauri::command]
pub async fn get_provider_status(service: State<'_, Service>) -> Result<ProviderStatus> {
    let svc = service.inner().clone();
    background(move || Ok(svc.provider())).await
}
#[tauri::command]
pub async fn list_drives(service: State<'_, Service>) -> Result<Vec<DriveInfo>> {
    let service = service.inner().clone();
    background(move || Ok(service.drives())).await
}
#[tauri::command]
pub async fn compare_files(
    service: State<'_, Service>,
    snapshot_id: i64,
    paths: [String; 2],
    bytes: String,
    progress: tauri::ipc::Channel<u32>,
) -> Result<crate::duplicates::Verdict> {
    let service = service.inner().clone();
    background(move || {
        service.compare_files(snapshot_id, paths, bytes, |percent| {
            let _ = progress.send(percent);
        })
    })
    .await
}
#[tauri::command]
pub fn cancel_compare_files(service: State<'_, Service>) {
    service
        .check
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
}
#[tauri::command]
pub async fn check_residue(
    service: State<'_, Service>,
    snapshot_id: i64,
) -> Result<crate::software::ResidueHints> {
    let service = service.inner().clone();
    background(move || {
        let summary = service
            .db
            .read(move |conn| db::summary(conn, snapshot_id, true))?;
        summary.snapshot.require_current()?;
        if summary.snapshot.volume_id == "fixture" {
            return Ok(Default::default());
        }
        crate::service::verify_volume(&summary.snapshot)?;
        let ids = summary.group_bytes.into_iter().map(|row| row.0).collect();
        Ok(crate::software::residue_hints(&ids))
    })
    .await
}
#[tauri::command]
pub async fn project_usage(
    service: State<'_, Service>,
    snapshot_id: i64,
    revision: u32,
) -> Result<Vec<db::ProjectUsage>> {
    let db = service.db.clone();
    background(move || db.read(move |conn| db::project_usage(conn, snapshot_id, revision))).await
}
#[tauri::command]
pub async fn query_large_files(
    service: State<'_, Service>,
    snapshot_id: i64,
) -> Result<Vec<(String, String, Option<i64>)>> {
    let service = service.inner().clone();
    background(move || service.large_files(snapshot_id)).await
}
#[tauri::command]
pub async fn query_directory_files(
    service: State<'_, Service>,
    snapshot_id: i64,
    node_id: Option<i64>,
    sort: FileSort,
    offset: u32,
    limit: u32,
) -> Result<FilePage> {
    let service = service.inner().clone();
    background(move || service.directory_files(snapshot_id, node_id, sort, offset, limit)).await
}
#[tauri::command]
pub async fn rollup_sizes_from_everything(
    service: State<'_, Service>,
    snapshot_id: i64,
) -> Result<u32> {
    let service = service.inner().clone();
    background(move || service.start_rollup(snapshot_id)).await
}
#[tauri::command]
pub fn start_inventory(
    service: State<'_, Service>,
    scope: String,
    expected_volume: Option<String>,
) -> Result<u32> {
    match expected_volume {
        Some(id) => service.start_on_volume(&scope, Some(id)),
        None => service.start(&scope),
    }
}
#[tauri::command]
pub fn get_job_status(service: State<'_, Service>, job_id: u32) -> Result<Job> {
    service.job(job_id)
}
#[tauri::command]
pub fn cancel_job(service: State<'_, Service>, job_id: u32) -> Result<Job> {
    service.cancel(job_id)
}
#[tauri::command]
pub async fn list_snapshots(service: State<'_, Service>, scope: String) -> Result<Vec<Snapshot>> {
    let service = service.inner().clone();
    let scope = checked_scope(&scope)?;
    background(move || service.snapshots(scope)).await
}
#[tauri::command]
pub async fn compare_snapshots(
    service: State<'_, Service>,
    before: SnapshotRef,
    after: SnapshotRef,
    search: Option<String>,
) -> Result<Comparison> {
    let db = service.db.clone();
    background(move || {
        db.read(move |conn| match search {
            Some(term) if !term.is_empty() => growth::search_changes(conn, before, after, &term),
            _ => growth::compare(conn, before, after),
        })
    })
    .await
}
#[tauri::command]
pub async fn find_directory_by_path(
    service: State<'_, Service>,
    snapshot_id: i64,
    path: String,
) -> Result<Directory> {
    let db = service.db.clone();
    background(move || db.read(move |conn| db::find_directory(conn, snapshot_id, &path))).await
}
#[tauri::command]
pub async fn query_directories(
    service: State<'_, Service>,
    snapshot_id: i64,
    revision: u32,
    view: View,
    cursor: Option<Cursor>,
    limit: u32,
) -> Result<Page> {
    let db = service.db.clone();
    background(move || {
        db.read(move |conn| db::page(conn, snapshot_id, revision, view, cursor, limit))
    })
    .await
}
#[tauri::command]
pub async fn list_unexplained_software_groups(
    service: State<'_, Service>,
    snapshot_id: i64,
    revision: u32,
    view: View,
) -> Result<Vec<(String, String)>> {
    let db = service.db.clone();
    background(move || {
        db.read(move |conn| db::unexplained_software_groups(conn, snapshot_id, revision, view))
    })
    .await
}
#[tauri::command]
pub async fn get_directory_detail(
    service: State<'_, Service>,
    snapshot_id: i64,
    node_id: i64,
) -> Result<Detail> {
    let service = service.inner().clone();
    background(move || {
        let node = service
            .db
            .read(move |conn| db::node(conn, snapshot_id, node_id))?;
        Ok(db::detail(node))
    })
    .await
}
#[tauri::command]
pub async fn get_summary(
    service: State<'_, Service>,
    snapshot_id: i64,
    software: bool,
) -> Result<Summary> {
    let service = service.inner().clone();
    background(move || {
        let mut summary = service
            .db
            .read(move |conn| db::summary(conn, snapshot_id, software))?;
        if software {
            let catalog = service.catalog();
            // 枚举不完整时不推断登记消失。
            summary.catalog_incomplete = catalog.incomplete;
            if service.preferences.settings()?.path_software_inference {
                for product in &catalog.local {
                    if let Some((id, _)) = crate::ownership::identity("local:exe", &product.name) {
                        summary
                            .local_programs
                            .entry(id)
                            .or_default()
                            .push(db::ProgramEvidence {
                                version: product.version.clone(),
                                signer: product.signer.clone(),
                                shortcut: product.shortcut.is_some(),
                            });
                    }
                }
            }
            for record in &catalog.records {
                if let Some((id, _)) = crate::ownership::identity(&record.id, &record.name) {
                    let versions = summary.registered.entry(id).or_default();
                    if let Some(version) = &record.version
                        && !version.is_empty()
                        && !versions.contains(version)
                    {
                        versions.push(version.clone());
                    }
                }
            }
        }
        Ok(summary)
    })
    .await
}
#[tauri::command]
pub async fn get_classification_summary(
    service: State<'_, Service>,
    snapshot_id: i64,
) -> Result<ClassificationSummary> {
    let db = service.db.clone();
    background(move || db.read(move |conn| db::classification_summary(conn, snapshot_id))).await
}
#[tauri::command]
pub fn refresh_software_catalog(service: State<'_, Service>) -> Result<u32> {
    service.refresh_catalog()
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoftwarePage {
    pub observed: u64,
    pub records: Vec<Registration>,
    pub total: usize,
    pub limitations: Vec<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    #[serde(flatten)]
    record: SoftwareRecord,
    group_id: Option<String>,
}
#[tauri::command]
pub async fn list_software(
    service: State<'_, Service>,
    offset: usize,
    search: String,
) -> Result<SoftwarePage> {
    if search.len() > 1024 || offset > 20000 {
        return Err(Error::new("limits", "软件清单筛选超出上限"));
    }
    let service = service.inner().clone();
    background(move || {
        let catalog = service.catalog();
        let search = search.trim().to_lowercase();
        let mut total = 0;
        let mut records = Vec::new();
        for record in catalog
            .records
            .iter()
            .filter(|r| search.is_empty() || r.name.to_lowercase().contains(&search))
        {
            if total >= offset && records.len() < 80 {
                records.push(Registration {
                    record: record.clone(),
                    group_id: crate::ownership::identity(&record.id, &record.name).map(|v| v.0),
                });
            }
            total += 1;
        }
        Ok(SoftwarePage {
            observed: catalog.observed,
            records,
            total,
            limitations: catalog.limitations.clone(),
        })
    })
    .await
}
#[tauri::command]
pub async fn set_user_annotation(
    service: State<'_, Service>,
    snapshot_id: i64,
    node_id: i64,
    expected_revision: u32,
    annotation: Annotation,
) -> Result<SavedAnnotation> {
    if annotation.note.chars().count() > 1000 || annotation.owner.chars().count() > 120 {
        return Err(Error::new("limits", "备注最多 1000 字，归属最多 120 字"));
    }
    let service = service.inner().clone();
    background(move || {
        let entry = service
            .db
            .read(move |conn| db::node(conn, snapshot_id, node_id))?;
        entry.info.require_current()?;
        crate::service::verify_volume(&entry.info)?;
        let identity = if entry.info.volume_id == "fixture" {
            None
        } else {
            db::file_identity(&decode(&entry.native)).1
        };
        service.during_annotation(|| {
            service.db.call(move |conn| {
                db::save_annotation(
                    conn,
                    snapshot_id,
                    node_id,
                    expected_revision,
                    annotation,
                    identity,
                )
            })
        })
    })
    .await
}
#[tauri::command]
pub async fn export_report(
    app: AppHandle,
    service: State<'_, Service>,
    snapshot_id: i64,
    revision: u32,
    selection: report::Selection,
    format: Format,
) -> Result<Option<Export>> {
    if matches!(&selection, report::Selection::Directories(ids) if ids.len() > 200) {
        return Err(Error::new("limits", "一次最多选择 200 个目录"));
    }
    let service = service.inner().clone();
    background(move || {
        let extension = format.extension();
        let title = if matches!(&selection, report::Selection::File(_)) {
            "文件说明"
        } else {
            "目录说明"
        };
        let Some(target) = app
            .dialog()
            .file()
            .add_filter(extension.to_ascii_uppercase(), &[extension])
            .set_file_name(format!("{title}-{}-{snapshot_id}.{extension}", now()))
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let target = target
            .into_path()
            .map_err(|e| Error::new("export_target", e.to_string()))?;
        match selection {
            report::Selection::Directories(ids) => {
                report::export(&service.db, snapshot_id, revision, ids, format, &target)
            }
            report::Selection::File(file) => {
                report::export_file(&service, snapshot_id, revision, file, format, &target)
            }
        }
        .map(Some)
    })
    .await
}
#[tauri::command]
pub async fn get_app_data_status(service: State<'_, Service>) -> Result<AppData> {
    let svc = service.inner().clone();
    background(move || Ok(svc.data_status())).await
}
#[tauri::command]
pub async fn clear_analysis_cache(service: State<'_, Service>) -> Result<()> {
    let svc = service.inner().clone();
    background(move || svc.clear()).await
}

#[tauri::command]
pub async fn get_settings(service: State<'_, Service>) -> Result<AppSettings> {
    let store = service.preferences.clone();
    background(move || store.settings()).await
}

#[tauri::command]
pub async fn save_settings(
    service: State<'_, Service>,
    settings: AppSettings,
) -> Result<AppSettings> {
    let store = service.preferences.clone();
    background(move || store.save_settings(settings)).await
}

#[tauri::command]
pub async fn list_explanation_rules(
    service: State<'_, Service>,
) -> Result<ExplanationRulesPayload> {
    let svc = service.inner().clone();
    background(move || svc.explanation_rules()).await
}

#[tauri::command]
pub async fn save_custom_rule(
    service: State<'_, Service>,
    rule: CustomRuleInput,
) -> Result<CustomRule> {
    let store = service.preferences.clone();
    background(move || store.save_rule(rule)).await
}

#[tauri::command]
pub async fn delete_custom_rule(service: State<'_, Service>, id: String) -> Result<()> {
    let store = service.preferences.clone();
    background(move || store.delete_rule(&id)).await
}

#[tauri::command]
pub async fn import_custom_rules(
    service: State<'_, Service>,
    json: String,
    replace: bool,
) -> Result<ImportRulesResult> {
    let store = service.preferences.clone();
    background(move || store.import_rules(&json, replace)).await
}

#[tauri::command]
pub async fn export_custom_rules(service: State<'_, Service>) -> Result<String> {
    let store = service.preferences.clone();
    background(move || store.export_rules()).await
}

#[tauri::command]
pub async fn test_path_explanation(
    service: State<'_, Service>,
    path: String,
    is_file: bool,
) -> Result<Attribution> {
    let svc = service.inner().clone();
    background(move || svc.test_path_explanation(&path, is_file)).await
}

#[tauri::command]
pub async fn reclassify_snapshot(service: State<'_, Service>, snapshot_id: i64) -> Result<u32> {
    let svc = service.inner().clone();
    background(move || svc.start_reclassify(snapshot_id)).await
}

#[tauri::command]
pub async fn open_directory(
    service: State<'_, Service>,
    snapshot_id: i64,
    node_id: Option<i64>,
) -> Result<()> {
    let service = service.inner().clone();
    background(move || service.open_directory(snapshot_id, node_id)).await
}

#[tauri::command]
pub async fn remove_snapshot(
    service: State<'_, Service>,
    snapshot_id: i64,
    revision: u32,
) -> Result<()> {
    let service = service.inner().clone();
    background(move || service.remove_snapshot(snapshot_id, revision)).await
}

#[tauri::command]
pub async fn pick_data_directory(
    app: AppHandle,
    service: State<'_, Service>,
) -> Result<Option<crate::storage::DataDirProposal>> {
    let service = service.inner().clone();
    background(move || {
        let Some(picked) = app
            .dialog()
            .file()
            .set_title("选择 DirLens 数据目录")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let path = picked
            .into_path()
            .map_err(|e| Error::new("storage_path", e.to_string()))?;
        service.propose_data_dir(path).map(Some)
    })
    .await
}

#[tauri::command]
pub async fn schedule_data_dir_migration(
    service: State<'_, Service>,
    target_path: Option<String>,
    copy_existing: bool,
) -> Result<AppData> {
    let service = service.inner().clone();
    background(move || service.schedule_data_dir_migration(target_path, copy_existing)).await
}

#[tauri::command]
pub async fn cancel_data_dir_migration(service: State<'_, Service>) -> Result<AppData> {
    let service = service.inner().clone();
    background(move || service.cancel_data_dir_migration()).await
}

#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}
