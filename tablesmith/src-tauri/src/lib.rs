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

use tauri::Manager;

use crate::commands::AppState;
use crate::engine::pool::DbPool;

fn resolve_app_data_dir(app: &tauri::App) -> PathBuf {
    if let Some(override_dir) = std::env::var_os("TABLESMITH_APP_DATA_DIR") {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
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
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .setup(|app| {
            let app_data_dir = resolve_app_data_dir(app);
            logging::init_logger(&app_data_dir);

            // Register bundled offline SIL OFL-1.1 font directory for Typst SandboxedReportWorld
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

            let pool = DbPool::open(app_data_dir)
                .map_err(|e| Box::new(std::io::Error::other(e.message)) as Box<dyn std::error::Error>)?;
            let pool_for_exit = pool.clone();

            app.manage(AppState::new(pool));

            if let Some(window) = app.get_webview_window("main") {
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Destroyed) {
                        pool_for_exit.cleanup_tmp_dir();
                    }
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
            // 2. Multi-Source Fidelity Import (5-9)
            commands::import::import_file_to_workspace,
            commands::import::import_clipboard_text,
            commands::import::read_file_bytes,
            commands::import::import_raw_workbook,
            commands::import::append_sheet_formulas,
            // 3. Virtual Grid Query, Search & Copy (10-13)
            commands::query::query_sheet_page,
            commands::query::query_column_distinct_values,
            commands::query::search_sheet,
            commands::query::copy_sheet_range,
            // 4. Health Check & Controlled Edits (14-20)
            commands::health_edit::run_health_check,
            commands::health_edit::apply_cell_edit,
            commands::health_edit::undo_cell_edit,
            commands::health_edit::redo_cell_edit,
            commands::health_edit::restore_cell_original,
            commands::health_edit::clear_all_cell_edits,
            commands::health_edit::list_cell_edits,
            // 5. Process, AST, Pivot & Recipe (21-31)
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
            // 6. Compare, Join/Union, Charts & KPI (32-35)
            commands::compare_chart::compare_sheets,
            commands::compare_chart::join_or_union_sheets,
            commands::compare_chart::query_chart_series,
            commands::compare_chart::query_kpi_metrics,
            // 7. Safe Export & Task Control (36-43)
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
