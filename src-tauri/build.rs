const COMMANDS: &[&str] = &[
    "get_provider_status",
    "start_inventory",
    "get_job_status",
    "cancel_job",
    "list_snapshots",
    "query_directories",
    "get_directory_detail",
    "get_summary",
    "refresh_software_catalog",
    "list_software",
    "set_user_annotation",
    "export_report",
    "get_app_data_status",
    "clear_analysis_cache",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("build Tauri application");
}
