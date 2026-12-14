const COMMANDS: &[&str] = &[
    "get_provider_status",
    "list_drives",
    "query_directory_files",
    "query_large_files",
    "project_usage",
    "check_residue",
    "compare_files",
    "cancel_compare_files",
    "rollup_sizes_from_everything",
    "start_inventory",
    "get_job_status",
    "cancel_job",
    "list_snapshots",
    "compare_snapshots",
    "find_directory_by_path",
    "query_directories",
    "list_unexplained_software_groups",
    "get_directory_detail",
    "get_summary",
    "get_classification_summary",
    "refresh_software_catalog",
    "list_software",
    "set_user_annotation",
    "export_report",
    "get_app_data_status",
    "clear_analysis_cache",
    "get_settings",
    "save_settings",
    "list_explanation_rules",
    "save_custom_rule",
    "delete_custom_rule",
    "import_custom_rules",
    "export_custom_rules",
    "test_path_explanation",
    "reclassify_snapshot",
    "open_directory",
    "remove_snapshot",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("build Tauri application");
}
