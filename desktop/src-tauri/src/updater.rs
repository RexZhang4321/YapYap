//! In-app updates from GitHub Releases.
//!
//! The updater plugin downloads `latest.json` from the configured endpoint and
//! verifies every package against the public key in tauri.conf.json before it
//! installs anything. This module decides *when* to ask:
//!
//! - Release builds check shortly after launch and then twice a day, because
//!   YapYap usually lives in the tray for days.
//! - The tray's "Check for updates…" item checks on demand and reports the
//!   result either way.
//! - A found update is offered in a dialog only while the main window has
//!   focus. A dialog that appears while someone dictates into another app
//!   could take the keyboard focus that insertion depends on, so automatic
//!   checks wait for the user to open YapYap (or use the tray item, which now
//!   names the new version) before asking.
//!
//! Nothing installs without the user choosing "Install and restart".

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{menu::MenuItem, AppHandle, Manager, Runtime};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const MENU_ID: &str = "check-updates";
pub const CHECK_LABEL: &str = "Check for updates…";
const STARTUP_DELAY: Duration = Duration::from_secs(20);
const RECHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_NOTES_CHARS: usize = 600;

pub struct UpdaterState<R: Runtime> {
    busy: AtomicBool,
    prompted: AtomicBool,
    pending: Mutex<Option<Update>>,
    menu_item: MenuItem<R>,
}

impl<R: Runtime> UpdaterState<R> {
    pub fn new(menu_item: MenuItem<R>) -> Self {
        Self {
            busy: AtomicBool::new(false),
            prompted: AtomicBool::new(false),
            pending: Mutex::new(None),
            menu_item,
        }
    }

    fn set_menu(&self, label: &str, enabled: bool) {
        let _ = self.menu_item.set_text(label);
        let _ = self.menu_item.set_enabled(enabled);
    }
}

/// Clears the busy flag when a check or install ends, on every path.
struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn try_busy(flag: &AtomicBool) -> Option<BusyGuard<'_>> {
    flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| BusyGuard(flag))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Automatic,
    Manual,
}

/// Starts the background schedule. Debug builds never check, so `tauri dev`
/// doesn't offer to replace itself with the released app.
pub fn start_background_checks<R: Runtime>(app: &AppHandle<R>) {
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        loop {
            check(&app, Origin::Automatic).await;
            tokio::time::sleep(RECHECK_INTERVAL).await;
        }
    });
}

/// Handles the tray item: offers an update that was already found, or checks.
pub fn on_menu_click<R: Runtime>(app: &AppHandle<R>) {
    let has_pending = app
        .try_state::<UpdaterState<R>>()
        .is_some_and(|state| state.pending.lock().is_ok_and(|p| p.is_some()));
    if has_pending {
        prompt(app);
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move { check(&app, Origin::Manual).await });
}

/// Called when the main window gains focus: the safe moment to ask about an
/// update that an automatic check found.
pub fn on_main_window_focused<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return;
    };
    let has_pending = state.pending.lock().is_ok_and(|p| p.is_some());
    if has_pending && !state.prompted.load(Ordering::SeqCst) {
        prompt(app);
    }
}

fn main_window_focused<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.get_webview_window("main")
        .and_then(|window| window.is_focused().ok())
        .unwrap_or(false)
}

async fn check<R: Runtime>(app: &AppHandle<R>, origin: Origin) {
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return;
    };
    let Some(_busy) = try_busy(&state.busy) else {
        // A check or download is already running; its result will show.
        return;
    };
    if origin == Origin::Manual {
        state.set_menu("Checking for updates…", false);
    }

    let result = match app.updater() {
        Ok(updater) => updater.check().await,
        Err(error) => Err(error),
    };

    match result {
        Ok(Some(update)) => {
            let label = format!("Install YapYap {}…", update.version);
            state.set_menu(&label, true);
            let is_new = state
                .pending
                .lock()
                .map(|mut pending| {
                    let is_new = pending.as_ref().map(|p| &p.version) != Some(&update.version);
                    *pending = Some(update);
                    is_new
                })
                .unwrap_or(false);
            if is_new {
                state.prompted.store(false, Ordering::SeqCst);
            }
            drop(_busy);
            if origin == Origin::Manual || main_window_focused(app) {
                prompt(app);
            }
        }
        Ok(None) => {
            state.set_menu(CHECK_LABEL, true);
            if origin == Origin::Manual {
                message(
                    app,
                    "YapYap is up to date",
                    &format!(
                        "You have the latest version, {}.",
                        app.package_info().version
                    ),
                    MessageDialogKind::Info,
                );
            }
        }
        Err(error) => {
            state.set_menu(CHECK_LABEL, true);
            // Automatic checks fail quietly (offline, GitHub unreachable) and
            // try again on the next schedule.
            eprintln!("update check failed: {error}");
            if origin == Origin::Manual {
                message(
                    app,
                    "Couldn't check for updates",
                    &format!("{error}\n\nCheck your internet connection and try again."),
                    MessageDialogKind::Error,
                );
            }
        }
    }
}

fn release_notes(update: &Update) -> String {
    let notes = update.body.as_deref().unwrap_or("").trim();
    if notes.is_empty() {
        return String::new();
    }
    let mut short: String = notes.chars().take(MAX_NOTES_CHARS).collect();
    if short.len() < notes.len() {
        short.push('…');
    }
    format!("\n\nWhat's new:\n{short}")
}

fn prompt<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return;
    };
    // Ask once per version on focus; the tray item keeps offering it after "Later".
    state.prompted.store(true, Ordering::SeqCst);
    let Some(update) = state.pending.lock().ok().and_then(|p| p.clone()) else {
        return;
    };
    let text = format!(
        "YapYap {} is available. You have {}.{}\n\nInstalling closes YapYap and opens the new version. Your key and settings stay as they are.",
        update.version,
        update.current_version,
        release_notes(&update),
    );
    let app_for_answer = app.clone();
    let mut dialog = app
        .dialog()
        .message(text)
        .title("Update available")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Install and restart".into(),
            "Later".into(),
        ));
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(move |install_now| {
        if install_now {
            tauri::async_runtime::spawn(async move { install(&app_for_answer, update).await });
        }
    });
}

async fn install<R: Runtime>(app: &AppHandle<R>, update: Update) {
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return;
    };
    let Some(_busy) = try_busy(&state.busy) else {
        return;
    };
    state.set_menu("Downloading update…", false);
    // On Windows this hands over to the installer, which closes YapYap and
    // reopens it; the call doesn't return on success.
    match update.download_and_install(|_, _| {}, || {}).await {
        Ok(()) => app.restart(),
        Err(error) => {
            eprintln!("update install failed: {error}");
            let label = format!("Install YapYap {}…", update.version);
            state.set_menu(&label, true);
            message(
                app,
                "Couldn't install the update",
                &format!(
                    "{error}\n\nYapYap is unchanged. Try again from the tray menu, or download the new version from GitHub."
                ),
                MessageDialogKind::Error,
            );
        }
    }
}

fn message<R: Runtime>(app: &AppHandle<R>, title: &str, text: &str, kind: MessageDialogKind) {
    let mut dialog = app.dialog().message(text).title(title).kind(kind);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(|_| {});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_guard_allows_one_holder_and_releases_on_drop() {
        let flag = AtomicBool::new(false);
        let first = try_busy(&flag);
        assert!(first.is_some());
        assert!(try_busy(&flag).is_none());
        drop(first);
        assert!(try_busy(&flag).is_some());
    }
}
