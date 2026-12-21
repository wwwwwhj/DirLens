#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(clippy::disallowed_methods)]

use dir_lens::{service, storage};
mod commands;
use std::sync::Arc;
use tauri::{Emitter, Manager, path::BaseDirectory};

fn report_startup_error(detail: impl std::fmt::Display) {
    eprintln!("启动 DirLens 目录镜失败: {detail}");
    #[cfg(windows)]
    if std::env::var_os("DIR_LENS_ACCEPTANCE_DIR").is_none() {
        use std::{ffi::OsStr, os::windows::ffi::OsStrExt};
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::PCWSTR,
        };
        let title: Vec<u16> = OsStr::new("DirLens 目录镜 - 启动失败")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let body: Vec<u16> = OsStr::new(&format!("无法启动 DirLens 目录镜。\n\n{detail}"))
            .encode_wide()
            .chain(Some(0))
            .collect();
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(body.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let fixture = cfg!(debug_assertions) && std::env::args_os().any(|arg| arg == "--fixture");
    let mut home = app.path().home_dir()?.join(".dir-lens");
    let mut acceptance_mode = false;
    if let Some(path) = std::env::var_os("DIR_LENS_ACCEPTANCE_DIR") {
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
    let handle = app.handle().clone();
    let emitter: service::JobEmitter = Arc::new(move |job| {
        let _ = handle.emit("job-updated", job);
    });
    let service = service::Service::with_storage(storage, dll, fixture, Some(emitter))?;
    app.manage(service.clone());
    tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
        .data_directory(webview_dir)
        .build()?;
    if !fixture {
        // 窗口创建后再预取系统软件登记，避免与 WebView 冷启动争用资源。目录查询仍由用户手动启动。
        tauri::async_runtime::spawn_blocking(move || {
            // 失败不阻塞启动，采集时仍会通过同一把初始化锁按需获取清单。
            let _ = service.catalog();
        });
    }
    Ok(())
}

fn main() {
    if let Err(err) = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Tauri 的 Ready 回调会把 setup 返回的错误转成 panic，需在这里报告可预期的启动失败。
            if let Err(err) = setup(app) {
                report_startup_error(err);
                std::process::exit(1);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_provider_status,
            commands::list_drives,
            commands::query_directory_files,
            commands::query_large_files,
            commands::query_storage_insights,
            commands::inspect_entry_runtime,
            commands::project_usage,
            commands::check_residue,
            commands::rollup_sizes_from_everything,
            commands::start_inventory,
            commands::get_job_status,
            commands::cancel_job,
            commands::list_snapshots,
            commands::compare_snapshots,
            commands::find_directory_by_path,
            commands::query_directories,
            commands::get_directory_detail,
            commands::get_summary,
            commands::get_classification_summary,
            commands::refresh_software_catalog,
            commands::list_software,
            commands::set_user_annotation,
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
    {
        report_startup_error(&err);
        std::process::exit(1);
    }
}
