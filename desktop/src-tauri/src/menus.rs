//! The tray (Windows) or menu bar (macOS) icon, the Mac app menu, and quitting.
use crate::{system, updater};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// YapYap keeps running without its window.
pub fn hide_main_window(window: &tauri::Window) {
    #[cfg(target_os = "macos")]
    if leaves_full_screen_first(window) {
        return;
    }
    let _ = window.hide();
}

/// Hiding a window in full screen leaves the user on its empty Space. So it
/// goes back to the desktop first, and hides when it has arrived there.
#[cfg(target_os = "macos")]
fn leaves_full_screen_first(window: &tauri::Window) -> bool {
    use block2::RcBlock;
    use core_foundation::{base::TCFType, string::CFString};
    use objc2::{class, msg_send, runtime::AnyObject};
    use std::{cell::Cell, ptr, rc::Rc};
    const FULL_SCREEN: usize = 1 << 14;
    let Ok(native) = window.ns_window() else {
        return false;
    };
    let native = native as *mut AnyObject;
    unsafe {
        let style: usize = msg_send![native, styleMask];
        if style & FULL_SCREEN == 0 {
            return false;
        }
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let observer = Rc::new(Cell::new(ptr::null_mut::<AnyObject>()));
        let token = observer.clone();
        let arrived = RcBlock::new(move |_: *mut AnyObject| {
            let nobody = ptr::null_mut::<AnyObject>();
            let _: () = msg_send![native, orderOut: nobody];
            let _: () = msg_send![center, removeObserver: token.replace(nobody)];
        });
        let name = CFString::from_static_string("NSWindowDidExitFullScreenNotification");
        let added: *mut AnyObject = msg_send![center,
            addObserverForName: name.as_CFTypeRef() as *mut AnyObject,
            object: native,
            queue: ptr::null_mut::<AnyObject>(),
            usingBlock: &*arrived];
        // The center keeps the observer until it is removed.
        observer.set(added);
        let _: () = msg_send![native, toggleFullScreen: ptr::null_mut::<AnyObject>()];
    }
    true
}

/// Quits, after asking if that would lose a dictation.
pub fn quit(app: &AppHandle) {
    /// The question stays up while other ways to quit can still be used.
    static ASKING: AtomicBool = AtomicBool::new(false);
    if !system::unfinished_work() {
        app.exit(0);
        return;
    }
    if ASKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let handle = app.clone();
    app.dialog()
        .message("Your last dictation isn't finished. If you quit now, it's lost.")
        .title(concat!("Quit ", app_name!(), "?"))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Quit".into(),
            "Keep it open".into(),
        ))
        .show(move |quit| {
            ASKING.store(false, Ordering::Release);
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

/// The Dock's Quit and logging out don't go through our menu. They ask the app's
/// delegate, so it asks too while a dictation isn't finished.
#[cfg(target_os = "macos")]
fn ask_before_terminating(app: &AppHandle) {
    use objc2::{
        class, ffi, msg_send,
        runtime::{AnyClass, AnyObject, Imp, Sel},
        sel,
    };
    static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();
    extern "C-unwind" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        const CANCEL: usize = 0;
        const NOW: usize = 1;
        match APP.get() {
            Some(app) if system::unfinished_work() => {
                quit(app);
                CANCEL
            }
            _ => NOW,
        }
    }
    if APP.set(app.clone()).is_err() {
        return;
    }
    unsafe {
        let application: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![application, delegate];
        if delegate.is_null() {
            return;
        }
        let class: *const AnyClass = (*delegate).class();
        let ask: extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize =
            should_terminate;
        // Leaves the class alone if it ever answers this itself.
        ffi::class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<
                extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
                Imp,
            >(ask),
            c"Q@:@".as_ptr(),
        );
    }
}

pub fn build(app: &tauri::App) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    ask_before_terminating(app.handle());
    // One handler for every menu: Tauri gives each handler all clicks.
    app.on_menu_event(|app, event| on_menu(app, event.id.as_ref()));
    let open = MenuItem::with_id(app, OPEN, concat!("Open ", app_name!()), true, None::<&str>)?;
    let settings = MenuItem::with_id(app, SETTINGS, "Settings…", true, None::<&str>)?;
    let updates = MenuItem::with_id(
        app,
        updater::MENU_ID,
        updater::CHECK_LABEL,
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, QUIT, concat!("Quit ", app_name!()), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &settings, &updates, &quit])?;
    #[cfg(feature = "dev-build")]
    menu.remove(&updates)?;
    #[cfg(target_os = "macos")]
    app.set_menu(app_menu(app, &updates)?)?;
    app.manage(updater::UpdaterState::new(updates));

    let tray = TrayIconBuilder::new().tooltip(app_name!()).menu(&menu);

    // A click opens the menu on a Mac and the window on Windows, as other apps do.
    #[cfg(target_os = "macos")]
    let tray = tray
        .icon(tauri::include_image!("icons/menu-bar.png"))
        .icon_as_template(true);
    // Icons in the menu bar have no colour to tell the two apart.
    #[cfg(all(target_os = "macos", feature = "dev-build"))]
    let tray = tray.title("Dev");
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
    Ok(())
}

/// The Edit menu gives text boxes their usual shortcuts, so it has to stay.
/// `updates` is the tray's item, so the updater renames both at once.
#[cfg(target_os = "macos")]
fn app_menu(app: &tauri::App, updates: &MenuItem<tauri::Wry>) -> tauri::Result<Menu<tauri::Wry>> {
    use tauri::menu::{PredefinedMenuItem, Submenu};
    let separator = || PredefinedMenuItem::separator(app);
    let about = PredefinedMenuItem::about(app, None, None)?;
    let settings = MenuItem::with_id(app, SETTINGS, "Settings…", true, Some("CmdOrCtrl+,"))?;
    let quit = MenuItem::with_id(
        app,
        QUIT,
        concat!("Quit ", app_name!()),
        true,
        Some("CmdOrCtrl+Q"),
    )?;
    let yapyap = Submenu::with_items(
        app,
        app_name!(),
        true,
        &[
            &about,
            updates,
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
    #[cfg(feature = "dev-build")]
    yapyap.remove(updates)?;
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
    Menu::with_items(app, &[&yapyap, &edit, &window])
}
