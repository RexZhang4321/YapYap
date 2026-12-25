//! The tray (Windows) or menu bar (macOS) icon, the Mac app menu, and quitting.
use crate::{system, updater};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

const OPEN: &str = "show";
const SETTINGS: &str = "settings";
const QUIT: &str = "quit";
/// Asks the main window to show Settings.
const SETTINGS_EVENT: &str = "open-settings";

pub fn show_main_window(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        window.show()?;
        window.unminimize()?;
        window.set_focus()?;
    }
    Ok(())
}

/// Quits, after asking if that would lose a dictation.
pub fn quit(app: &AppHandle) {
    if !system::unfinished_work() {
        app.exit(0);
        return;
    }
    let handle = app.clone();
    app.dialog()
        .message("Your last dictation isn't finished. If you quit now, it's lost.")
        .title("Quit YapYap?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Quit".into(),
            "Keep it open".into(),
        ))
        .show(move |quit| {
            if quit {
                handle.exit(0);
            }
        });
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        OPEN => {
            let _ = show_main_window(app);
        }
        SETTINGS => {
            let _ = show_main_window(app);
            let _ = app.emit_to("main", SETTINGS_EVENT, ());
        }
        updater::MENU_ID => updater::on_menu_click(app),
        QUIT => quit(app),
        _ => {}
    }
}

/// Builds the icon and its menu. Returns the update item, which the updater renames.
pub fn build(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, OPEN, "Open YapYap", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, SETTINGS, "Settings…", true, None::<&str>)?;
    let updates = MenuItem::with_id(
        app,
        updater::MENU_ID,
        updater::CHECK_LABEL,
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, QUIT, "Quit YapYap", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &settings, &updates, &quit])?;
    app.manage(updater::UpdaterState::new(updates));

    let tray = TrayIconBuilder::new()
        .tooltip("YapYap")
        .menu(&menu)
        .on_menu_event(|app, event| on_menu(app, event.id.as_ref()));

    // A click opens the menu on a Mac and the window on Windows, as other apps do.
    #[cfg(target_os = "macos")]
    let tray = tray
        .icon(tauri::include_image!("icons/menu-bar.png"))
        .icon_as_template(true);
    #[cfg(not(target_os = "macos"))]
    let tray = tray
        .icon(app.default_window_icon().unwrap().clone())
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = show_main_window(tray.app_handle());
            }
        });
    tray.build(app)?;

    #[cfg(target_os = "macos")]
    app.set_menu(app_menu(app)?)?;
    Ok(())
}

/// The Edit menu gives text boxes their usual shortcuts, so it has to stay.
#[cfg(target_os = "macos")]
fn app_menu(app: &tauri::App) -> tauri::Result<Menu<tauri::Wry>> {
    use tauri::menu::{PredefinedMenuItem, Submenu};
    let separator = || PredefinedMenuItem::separator(app);
    let about = PredefinedMenuItem::about(app, None, None)?;
    let updates = MenuItem::with_id(
        app,
        updater::MENU_ID,
        updater::CHECK_LABEL,
        true,
        None::<&str>,
    )?;
    let settings = MenuItem::with_id(app, SETTINGS, "Settings…", true, Some("CmdOrCtrl+,"))?;
    let quit = MenuItem::with_id(app, QUIT, "Quit YapYap", true, Some("CmdOrCtrl+Q"))?;
    let yapyap = Submenu::with_items(
        app,
        "YapYap",
        true,
        &[
            &about,
            &updates,
            &separator()?,
            &settings,
            &separator()?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &separator()?,
            &quit,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &separator()?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;
    let menu = Menu::with_items(app, &[&yapyap, &edit, &window])?;
    app.on_menu_event(|app, event| on_menu(app, event.id.as_ref()));
    Ok(menu)
}
