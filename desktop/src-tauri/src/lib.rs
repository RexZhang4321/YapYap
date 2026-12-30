use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{window::Color, Manager, Theme, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_window_state::StateFlags;

/// What the app calls itself. The dev build has its own name, key and settings,
/// so nobody takes it for the released app next to it.
#[cfg(not(feature = "dev-build"))]
macro_rules! app_name {
    () => {
        "YapYap"
    };
}
#[cfg(feature = "dev-build")]
macro_rules! app_name {
    () => {
        "YapYap Dev"
    };
}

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
mod screen_words;
#[cfg(test)]
mod screen_words_probe;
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
#[cfg(windows)]
mod windows_shortcuts;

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

/// What shows before the page is drawn, and at the edges while the window
/// grows. The same colours as `--win` in styles.css.
fn paint_behind_page(window: &WebviewWindow, theme: Theme) {
    let color = match theme {
        Theme::Dark => Color(0x17, 0x21, 0x24, 0xff),
        _ => Color(0xff, 0xff, 0xff, 0xff),
    };
    let _ = window.set_background_color(Some(color));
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
        screen_words::read_screen_words,
        screen_words::forget_screen_words,
        screen_words::last_screen_words,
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
    #[cfg(windows)]
    let builder = builder.plugin(windows_shortcuts::init());
    #[cfg(not(any(windows, target_os = "macos")))]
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
            menus::build(app)?;
            let in_background = system::opened_at_login();
            app.manage(Launch { in_background });
            // Their pages call commands as soon as they load, which can be before
            // the next window exists. So everything commands need comes first.
            for mut config in app.config().app.windows.clone() {
                config.title = config.title.replace("YapYap", app_name!());
                let window = WebviewWindowBuilder::from_config(app, &config)?.build()?;
                if window.label() == "overlay" {
                    overlay::prepare(&window)?;
                } else {
                    paint_behind_page(&window, window.theme().unwrap_or(Theme::Light));
                }
            }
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
            let overlay = window.label() == "overlay";
            let webview = || window.app_handle().get_webview_window(window.label());
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    if !overlay {
                        menus::hide_main_window(window);
                    } else if let Some(webview) = webview() {
                        let _ = overlay::hide(&webview);
                    }
                }
                WindowEvent::ThemeChanged(theme) if !overlay => {
                    if let Some(webview) = webview() {
                        paint_behind_page(&webview, *theme);
                    }
                }
                _ => {}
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
            "read_screen_words",
            "forget_screen_words",
            "last_screen_words",
        ] {
            assert!(!super::command_available("overlay", command));
            assert!(super::command_available("main", command));
        }
    }
}
