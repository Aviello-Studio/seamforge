#![deny(unsafe_code)]

mod commands;
pub(crate) mod decode;
pub mod playback;
mod runtime;

#[cfg(test)]
mod ipc_contract_tests;

use tauri::{Manager, RunEvent};

use crate::runtime::AppState;

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            commands::load_audio,
            commands::apply_trim,
            commands::cancel_trim,
            commands::clear_audio,
            commands::analyze_loops,
            commands::cancel_analysis,
            commands::update_loop_params,
            commands::preview_seam_params,
            commands::snap_to_zero_crossing,
            commands::play_loop,
            commands::audition_seam,
            commands::play_trim_preview,
            commands::pause_playback,
            commands::seek_playback,
            commands::get_playback_state,
            commands::set_playback_volume,
            commands::export_loop,
            commands::mix_commands::load_secondary_audio,
            commands::mix_commands::clear_secondary_audio,
            commands::mix_commands::analyze_full_track_loop,
            commands::mix_commands::update_full_loop_params,
            commands::mix_commands::preview_full_loop_params,
            commands::mix_commands::analyze_transition,
            commands::mix_commands::render_transition_mix,
            commands::mix_commands::analyze_mashup,
            commands::mix_commands::render_mashup_mix,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SeamForge application");

    let _ = app.run_return(|app_handle, event| match event {
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { .. },
            ..
        } if label == "main" => {
            app_handle.state::<AppState>().shutdown();
        }
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } if label == "main" => {
            app_handle.state::<AppState>().shutdown();
            #[cfg(target_os = "macos")]
            app_handle.exit(0);
        }
        RunEvent::Exit => {
            app_handle.state::<AppState>().shutdown();
        }
        _ => {}
    });
}
