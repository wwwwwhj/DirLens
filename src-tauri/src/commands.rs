use crate::{
    cleanup_exec::CleanupResult,
    cleanup_plan::{self, CleanupPlan, ConfirmationReceipt, Planner},
    db::{self, ClassificationSummary, Cursor, Page, Summary, View},
    model::*,
    report::{self, Export, Format},
    service::{AppData, Job, Service},
    software::{SoftwareRecord, decode},
};
use serde::Serialize;
use std::sync::Arc;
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
) -> Result<u64> {
    let service = service.inner().clone();
    background(move || service.start_rollup(snapshot_id)).await
}
#[tauri::command]
pub fn start_inventory(service: State<'_, Service>, scope: String) -> Result<u32> {
    service.start(&scope)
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
    let db = service.db.clone();
    let scope = checked_scope(&scope)?;
    background(move || db.call(move |conn| db::snapshots(conn, &scope))).await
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
        db.call(move |conn| db::page(conn, snapshot_id, revision, view, cursor, limit))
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
            .call(move |conn| db::node(conn, snapshot_id, node_id))?;
        let policy = cleanup_plan::policy_version(&node, &service.catalog());
        let mut detail = db::detail(node);
        detail.cleanup_policy = policy;
        Ok(detail)
    })
    .await
}
#[tauri::command]
pub async fn get_summary(
    service: State<'_, Service>,
    snapshot_id: i64,
    software: bool,
) -> Result<Summary> {
    let db = service.db.clone();
    background(move || db.call(move |conn| db::summary(conn, snapshot_id, software))).await
}
#[tauri::command]
pub async fn get_classification_summary(
    service: State<'_, Service>,
    snapshot_id: i64,
) -> Result<ClassificationSummary> {
    let db = service.db.clone();
    background(move || db.call(move |conn| db::classification_summary(conn, snapshot_id))).await
}
#[tauri::command]
pub fn refresh_software_catalog(service: State<'_, Service>) -> Result<u32> {
    service.refresh_catalog()
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoftwarePage {
    pub observed: u64,
    pub records: Vec<SoftwareRecord>,
    pub total: usize,
    pub limitations: Vec<String>,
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
                records.push(record.clone());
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
            .call(move |conn| db::node(conn, snapshot_id, node_id))?;
        let (_, identity) = db::file_identity(&decode(&entry.native));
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
    selection: Vec<i64>,
    format: Format,
) -> Result<Option<Export>> {
    if selection.len() > 200 {
        return Err(Error::new("limits", "一次最多选择 200 个目录"));
    }
    let db = service.db.clone();
    background(move || {
        let extension = format.extension();
        let Some(target) = app.dialog().file().add_filter(extension.to_ascii_uppercase(), &[extension])
            .set_file_name(format!("目录说明-{}-{snapshot_id}.{extension}", now())).blocking_save_file()
            else { return Ok(None); };
        let target = target.into_path().map_err(|e| Error::new("export_target", e.to_string()))?;
        use std::path::{Component, Prefix};
        if !matches!(target.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))) {
            return Err(Error::new("export_target", "请选择本机驱动器的报告文件"));
        }
        report::export(&db, snapshot_id, revision, selection, format, &target).map(Some)
    }).await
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
pub async fn build_cleanup_plan(
    service: State<'_, Service>,
    planner: State<'_, Arc<Planner>>,
    snapshot_id: i64,
    node_ids: Vec<i64>,
    policy_version: String,
) -> Result<Arc<CleanupPlan>> {
    let service = service.inner().clone();
    let planner = planner.inner().clone();
    background(move || {
        planner.build(
            &service.db,
            &service.catalog(),
            snapshot_id,
            node_ids,
            &policy_version,
        )
    })
    .await
}

#[tauri::command]
pub async fn confirm_cleanup_plan(
    service: State<'_, Service>,
    planner: State<'_, Arc<Planner>>,
    plan_id: u32,
    expected_revision: u32,
) -> Result<ConfirmationReceipt> {
    let db = service.db.clone();
    let planner = planner.inner().clone();
    background(move || planner.confirm(&db, plan_id, expected_revision)).await
}

#[tauri::command]
pub async fn execute_cleanup_plan(
    service: State<'_, Service>,
    planner: State<'_, Arc<Planner>>,
    plan_id: u32,
    receipt_id: String,
) -> Result<u32> {
    let service = service.inner().clone();
    let planner = planner.inner().clone();
    background(move || {
        planner.execute(&service.db, plan_id, &receipt_id, |plan| {
            service.start_cleanup(plan)
        })
    })
    .await
}

#[tauri::command]
pub fn get_cleanup_result(service: State<'_, Service>, job_id: u32) -> Result<CleanupResult> {
    service.cleanup_result(job_id)
}
