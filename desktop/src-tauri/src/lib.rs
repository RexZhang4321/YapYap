use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, WindowEvent};
use tauri_plugin_window_state::StateFlags;

mod audio_capture;
mod cleanup;
mod correction_watch;
mod credentials;
#[cfg(target_os = "macos")]
mod macos_shortcuts;
mod menus;
mod models;
mod pcm_buffer;
mod personalization;
mod recording_export;
use menus::show_main_window;
use platform::insertion;
mod openai;
mod overlay;
mod platform;
mod streaming;
mod system;
mod transcription;
#[cfg(desktop)]
mod updater;
mod user_activity;

fn command_available(webview: &str, command: &str) -> bool {
    webview == "main" || (webview == "overlay" && command == "overlay_snapshot")
}

/// Set once the main window has had its chance to appear.
static PRESENTED: AtomicBool = AtomicBool::new(false);
/// How long the frontend may take to draw before the window shows regardless.
const PRESENT_ANYWAY: std::time::Duration = std::time::Duration::from_secs(3);

/// The window starts hidden and appears here, fully drawn. Signing in to the
/// computer opens YapYap without its window.
fn present_main_window(app: &tauri::AppHandle, in_background: bool) {
    if !PRESENTED.swap(true, Ordering::AcqRel) && !in_background {
        let _ = show_main_window(app);
    }
}

struct Launch {
    in_background: bool,
}

/// The frontend has drawn its first screen.
#[tauri::command]
fn main_ready(app: tauri::AppHandle, launch: tauri::State<'_, Launch>) {
    present_main_window(&app, launch.in_background);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let commands: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        overlay::claim_overlay,
        main_ready,
        overlay::overlay_snapshot,
        overlay::update_overlay,
        system::system_status,
        system::request_access,
        system::open_page,
        system::set_open_at_login,
        system::set_unfinished_work,
        insertion::capture_dictation_target,
        insertion::discard_dictation_target,
        insertion::insert_dictation_text,
        insertion::copy_text,
        credentials::has_api_key,
        credentials::unlock_api_key,
        credentials::save_api_key,
        credentials::delete_api_key,
        credentials::validate_api_key,
        transcription::transcribe_recording,
        recording_export::download_recording,
        cleanup::cleanup_transcript,
        personalization::capture_dictation_context,
        personalization::personalize_transcript,
        personalization::forget_learned,
        correction_watch::watch_corrections,
        personalization::get_personalization,
        personalization::save_personalization,
        streaming::start_live_stream,
        streaming::append_live_audio,
        streaming::finish_live_stream,
        streaming::cancel_live_stream,
        streaming::prewarm_live_stream,
        audio_capture::start_native_capture,
        audio_capture::stop_native_capture,
        audio_capture::native_capture_wav,
        audio_capture::take_native_live_audio,
        audio_capture::clear_native_capture,
        audio_capture::list_microphones,
        updater::update_status,
        updater::check_for_updates,
        updater::restart_to_update
    ];
    let builder = tauri::Builder::default();
    // Register first so duplicate launches exit before creating windows,
    // registering shortcuts, or initializing another dictation session.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
        if !args.iter().any(|arg| arg == system::BACKGROUND_ARG) {
            let _ = show_main_window(app);
        }
    }));

    #[cfg(target_os = "macos")]
    let builder = builder.plugin(macos_shortcuts::init());
    #[cfg(not(target_os = "macos"))]
    let builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());

    // Used from Rust only; no capability grants these plugins to a WebView.
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        // Reopens the main window where the user left it.
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::POSITION | StateFlags::SIZE)
                .with_denylist(&["overlay"])
                .build(),
        );

    builder
        .manage(insertion::InsertionState::default())
        .manage(streaming::LiveState::default())
        .manage(overlay::OverlayState::default())
        .invoke_handler(move |invoke| {
            // App commands have no generated plugin ACL. Restrict the second
            // WebView explicitly; it may read bounded overlay state only.
            if !command_available(invoke.message.webview().label(), invoke.message.command()) {
                invoke.resolver.reject("command_unavailable");
                return true;
            }
            commands(invoke)
        })
        .setup(|app| {
            if let Ok(dir) = app.path().app_data_dir() {
                personalization::init(dir);
            }
            if let Some(window) = app.get_webview_window("overlay") {
                window.set_ignore_cursor_events(true)?;
            }
            menus::build(app)?;
            let in_background = system::opened_at_login();
            app.manage(Launch { in_background });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(PRESENT_ANYWAY).await;
                present_main_window(&handle, in_background);
            });
            updater::start_background_checks(app.handle());
            streaming::watch_user_activity();
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if window.label() == "overlay" {
                    // Resolve the WebView window for the explicit native hide.
                    if let Some(overlay_window) = window.app_handle().get_webview_window("overlay")
                    {
                        let _ = overlay::hide(&overlay_window);
                    }
                } else {
                    let _ = window.hide();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            // A downloaded update that wasn't applied installs on the way out.
            if let tauri::RunEvent::Exit = _event {
                updater::install_on_exit(_app);
            }
            // Clicking the Dock icon reopens the main window. The overlay can be
            // the only visible window, so `has_visible_windows` is not consulted.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                let _ = show_main_window(_app);
            }
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn overlay_reads_only_its_snapshot() {
        assert!(super::command_available("overlay", "overlay_snapshot"));
        assert!(!super::command_available("unknown", "overlay_snapshot"));
        for command in [
            "save_api_key",
            "has_api_key",
            "unlock_api_key",
            "capture_dictation_target",
            "insert_dictation_text",
            "copy_text",
            "open_page",
            "request_access",
            "update_overlay",
            "claim_overlay",
        ] {
            assert!(!super::command_available("overlay", command));
            assert!(super::command_available("main", command));
        }
    }
}
