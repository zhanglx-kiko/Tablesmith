pub mod commands;
pub mod engine;
pub mod error;
pub mod export;
pub mod import;
pub mod logging;
pub mod ops;
pub mod security;
pub mod tasks;
pub mod types;

#[cfg(test)]
mod integration_tests;
#[cfg(test)]
mod perf_sla_tests;

use std::path::PathBuf;

use tauri::{Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::commands::AppState;
use crate::engine::pool::DbPool;
use crate::security::strip_win_verbatim_prefix;
use crate::types::{TRUSTED_FILES_DROPPED_EVENT, TrustedFilesDroppedPayload};

fn resolve_app_data_dir(app: &tauri::App) -> PathBuf {
    if let Some(override_dir) = std::env::var_os("TABLESMITH_APP_DATA_DIR")
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }
    if let Ok(dir) = app.path().app_data_dir() {
        return dir;
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("com.zhanglx.tablesmith");
    }
    std::env::temp_dir().join("com.zhanglx.tablesmith")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let app_data_dir = resolve_app_data_dir(app);
            logging::init_logger(&app_data_dir);

            // Register bundled offline font directory for Typst SandboxedReportWorld
            if let Ok(res_dir) = app.path().resource_dir() {
                let fonts_dir = res_dir.join("resources").join("fonts");
                if fonts_dir.is_dir() {
                    export::pdf_typst::register_bundled_font_dir(fonts_dir);
                } else {
                    let alt = res_dir.join("fonts");
                    if alt.is_dir() {
                        export::pdf_typst::register_bundled_font_dir(alt);
                    }
                }
            }

            let pool = match DbPool::open_classified(app_data_dir) {
                Ok(p) => p,
                Err(open_err) => {
                    logging::log_event(
                        "ERROR",
                        "startup",
                        "workspace_open",
                        "-",
                        0,
                        0,
                        open_err.log_code(),
                    );
                    app.dialog()
                        .message(open_err.user_message())
                        .title("表匠 Tablesmith — 工作区无法打开")
                        .kind(MessageDialogKind::Error)
                        .buttons(MessageDialogButtons::Ok)
                        .blocking_show();
                    std::process::exit(1);
                }
            };
            let pool_for_exit = pool.clone();

            let app_state = AppState::new(pool);
            let auth_for_drop = app_state.authorized_paths.clone();
            app.manage(app_state);

            if let Some(window) = app.get_webview_window("main") {
                let window_for_drop = window.clone();
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) => {
                        let mut registered = Vec::with_capacity(paths.len());
                        let mut errors = Vec::new();
                        for p in paths {
                            match auth_for_drop.register_trusted_file(p) {
                                Ok(canon) => {
                                    registered
                                        .push(strip_win_verbatim_prefix(&canon.to_string_lossy()));
                                }
                                Err(err) => {
                                    let label = p
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "拖入路径".to_string());
                                    errors.push(format!("{label}：{}", err.message));
                                }
                            }
                        }
                        // Notify frontend strictly AFTER all dropped files are registered in
                        // `AuthorizedReadRegistry`, eliminating the race with `tauri://drag-drop`.
                        let _ = window_for_drop.emit(
                            TRUSTED_FILES_DROPPED_EVENT,
                            TrustedFilesDroppedPayload {
                                paths: registered,
                                errors,
                            },
                        );
                    }
                    tauri::WindowEvent::Destroyed => {
                        pool_for_exit.cleanup_tmp_dir();
                    }
                    _ => {}
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // 1. Workspace Management (1-4)
            commands::workspace::workspace_init,
            commands::workspace::workspace_set_active,
            commands::workspace::dataset_remove,
            commands::workspace::workspace_vacuum,
            // 2. Multi-Source Fidelity Import (5-10)
            commands::import::pick_open_files,
            commands::import::import_file_to_workspace,
            commands::import::import_clipboard_text,
            commands::import::read_file_bytes,
            commands::import::import_raw_workbook,
            commands::import::append_sheet_formulas,
            // 3. Virtual Grid Query, Search & Copy (11-14)
            commands::query::query_sheet_page,
            commands::query::query_column_distinct_values,
            commands::query::search_sheet,
            commands::query::copy_sheet_range,
            // 4. Health Check & Controlled Edits (15-21)
            commands::health_edit::run_health_check,
            commands::health_edit::apply_cell_edit,
            commands::health_edit::undo_cell_edit,
            commands::health_edit::redo_cell_edit,
            commands::health_edit::restore_cell_original,
            commands::health_edit::clear_all_cell_edits,
            commands::health_edit::list_cell_edits,
            // 5. Process, AST, Pivot & Recipe (22-32)
            commands::process::get_sheet_steps,
            commands::process::preview_expression,
            commands::process::apply_step,
            commands::process::undo_step,
            commands::process::reset_steps,
            commands::process::commit_steps_to_sheet,
            commands::process::read_recipe_file,
            commands::process::replay_recipe,
            commands::process::pivot_drill_detail,
            commands::process::save_result_as_sheet,
            commands::process::close_temp_sheet,
            // 6. Compare, Join/Union, Charts & KPI (33-36)
            commands::compare_chart::compare_sheets,
            commands::compare_chart::join_or_union_sheets,
            commands::compare_chart::query_chart_series,
            commands::compare_chart::query_kpi_metrics,
            // 7. Safe Export & Task Control (37-44)
            commands::export::pick_export_dir,
            commands::export::export_dataset,
            commands::export::export_vector_pdf,
            commands::export::save_text_artifact,
            commands::export::save_binary_file,
            commands::export::get_unique_filepath,
            commands::export::show_in_folder,
            commands::export::cancel_task,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Tablesmith desktop application");
}
