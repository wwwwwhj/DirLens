#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod db;
mod duplicates;
mod everything;
mod growth;
mod model;
mod ownership;
mod report;
mod rules;
mod service;
mod settings;
mod software;
mod storage;

use tauri::{Manager, path::BaseDirectory};

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let fixture =
                cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--fixture");
            let mut home = app.path().home_dir()?.join(".dir-lens");
            let mut acceptance_mode = false;
            if let Some(path) = std::env::var_os("DIR_LENS_ACCEPTANCE_DIR")
                .or_else(|| std::env::var_os("FOLDER_INSPECTOR_ACCEPTANCE_DIR"))
            {
                let path = std::path::PathBuf::from(path);
                if path.is_absolute() && path.is_dir() {
                    home = path;
                    acceptance_mode = true;
                }
            }
            if fixture {
                home = home.join("fixture-only");
            }
            let legacy_dirs = if !acceptance_mode && !fixture {
                let mut dirs = Vec::new();
                if let Ok(local) = app.path().app_local_data_dir() {
                    let legacy_fi = local
                        .parent()
                        .map(|p| p.join("local.folder-inspector.desktop"));
                    dirs.push(local);
                    if let Some(dir) = legacy_fi {
                        dirs.push(dir);
                    }
                }
                dirs
            } else {
                Vec::new()
            };
            let storage = storage::initialize(home, &legacy_dirs, acceptance_mode, fixture)?;
            let webview_dir = storage.data_dir.join("webview");
            let dll = app.path().resolve(
                "vendor/everything/Everything64.dll",
                BaseDirectory::Resource,
            )?;
            let service = service::Service::with_storage(storage, dll, fixture)?;
            app.manage(service);
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .data_directory(webview_dir)
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_provider_status,
            commands::list_drives,
            commands::query_directory_files,
            commands::query_large_files,
            commands::project_usage,
            commands::check_residue,
            commands::compare_files,
            commands::cancel_compare_files,
            commands::rollup_sizes_from_everything,
            commands::start_inventory,
            commands::get_job_status,
            commands::cancel_job,
            commands::list_snapshots,
            commands::compare_snapshots,
            commands::find_directory_by_path,
            commands::query_directories,
            commands::list_unexplained_software_groups,
            commands::get_directory_detail,
            commands::get_summary,
            commands::get_classification_summary,
            commands::refresh_software_catalog,
            commands::list_software,
            commands::set_user_annotation,
            commands::export_report,
            commands::get_app_data_status,
            commands::clear_analysis_cache,
            commands::get_settings,
            commands::save_settings,
            commands::list_explanation_rules,
            commands::save_custom_rule,
            commands::delete_custom_rule,
            commands::import_custom_rules,
            commands::export_custom_rules,
            commands::test_path_explanation,
            commands::reclassify_snapshot,
            commands::open_directory,
            commands::remove_snapshot,
            commands::pick_data_directory,
            commands::schedule_data_dir_migration,
            commands::cancel_data_dir_migration,
            commands::restart_app,
        ])
        .run(tauri::generate_context!())
        .expect("运行 DirLens 目录镜");
}
