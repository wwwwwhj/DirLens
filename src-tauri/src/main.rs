#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cleanup_exec;
mod cleanup_plan;
mod commands;
mod db;
mod everything;
mod growth;
mod model;
mod ownership;
mod report;
mod rules;
mod service;
mod settings;
mod software;

use tauri::{Manager, path::BaseDirectory};

// windows-implement expands against this crate name; reuse the existing windows-core re-export.
extern crate self as windows_core;
pub use windows::core::*;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let fixture =
                cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--fixture");
            let mut home = app.path().app_local_data_dir()?;
            if let Some(path) = std::env::var_os("FOLDER_INSPECTOR_ACCEPTANCE_DIR") {
                let path = std::path::PathBuf::from(path);
                if path.is_absolute() && path.is_dir() {
                    home = path;
                }
            }
            if fixture {
                home = home.join("fixture-only");
            }
            let dll = app.path().resolve(
                "vendor/everything/Everything64.dll",
                BaseDirectory::Resource,
            )?;
            let service = service::Service::new(home.clone(), dll, fixture)?;
            app.manage(service);
            app.manage(std::sync::Arc::new(cleanup_plan::Planner::default()));
            tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .data_directory(home.join("webview"))
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_provider_status,
            commands::list_drives,
            commands::query_directory_files,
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
            commands::build_cleanup_plan,
            commands::confirm_cleanup_plan,
            commands::execute_cleanup_plan,
            commands::get_cleanup_result,
        ])
        .run(tauri::generate_context!())
        .expect("运行目录说明器");
}
