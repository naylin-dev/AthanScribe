mod commands;
mod state;

use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_os::init())
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .map_err(|err| format!("could not resolve app data dir: {err}"))?;
            let state = AppState::initialize(app_data_dir)
                .map_err(|err| format!("could not initialize app state: {err}"))?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::list_jobs,
            commands::create_and_start_job,
            commands::cancel_job,
            commands::get_job_transcript,
            commands::update_segment_text,
            commands::update_segment_speaker,
            commands::convert_myanmar_text,
            commands::convert_myanmar_texts,
            commands::detect_myanmar_encoding,
            commands::check_audio_tools,
            commands::check_backend_tools,
            commands::list_models,
            commands::inspect_hf_repo,
            commands::register_hf_download_model,
            commands::check_model_updates,
            commands::update_hf_download_model,
            commands::repick_hf_download_model,
            commands::register_custom_model,
            commands::remove_custom_model,
            commands::get_model_install_info,
            commands::uninstall_model,
            commands::download_model,
            commands::cancel_model_download,
            commands::probe_audio_file,
            commands::export_transcript,
        ])
        .run(tauri::generate_context!())
        .expect("error while running AthanScribe");
}
