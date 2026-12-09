const COMMANDS: &[&str] = &[
    "get_provider_status",
    "list_drives",
    "query_directory_files",
    "rollup_sizes_from_everything",
    "start_inventory",
    "get_job_status",
    "cancel_job",
    "list_snapshots",
    "query_directories",
    "get_directory_detail",
    "get_summary",
    "get_classification_summary",
    "refresh_software_catalog",
    "list_software",
    "set_user_annotation",
    "export_report",
    "get_app_data_status",
    "clear_analysis_cache",
    "build_cleanup_plan",
    "confirm_cleanup_plan",
    "execute_cleanup_plan",
    "get_cleanup_result",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("build Tauri application");
}
