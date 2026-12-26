//! In-app updates from GitHub Releases, with as little friction as possible.
//!
//! - **At launch** (Discord style), release builds check with a short timeout.
//!   If a newer version exists, the main window shows "Updating YapYap…" with
//!   download progress; the package's signature is verified against the
//!   public key in tauri.conf.json, then it installs silently and YapYap
//!   reopens on the new version. Offline or slow, launch carries on normally.
//! - **Silent install:** Windows runs the NSIS installer in quiet mode (no
//!   wizard, per-user so no elevation); macOS replaces the app bundle.
//! - **Never mid-dictation:** a restart waits until no dictation is recording
//!   or finishing, and none is waiting for the user.
//! - **No loops:** if a launch-time install didn't take (the same version is
//!   offered again on the next launch), YapYap shows a "Restart to update" bar
//!   instead of trying again by itself.
//! - **Tray "Check for updates…"** checks on demand. A found update downloads
//!   and then shows the "Restart to update" bar and tray item (VS Code style);
//!   "up to date" and errors appear in a dialog. Settings can check too, and
//!   shows the result itself.
//! - A downloaded update that hasn't been applied installs when YapYap quits.
//! - There is no periodic polling. Policy knobs are the constants below.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{menu::MenuItem, AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::{audio_capture, system};

pub const MENU_ID: &str = "check-updates";
pub const CHECK_LABEL: &str = "Check for updates…";
pub const STATUS_EVENT: &str = "update-status";

// ---- Update policy (aggressive for early access; tune down later) ----
/// Install an update found at launch before carrying on (Discord style).
/// With false, a launch-time find downloads quietly and shows the restart bar.
const INSTALL_AT_LAUNCH: bool = true;
/// How long a launch waits for the update check before carrying on.
const LAUNCH_CHECK_TIMEOUT: Duration = Duration::from_secs(5);
// There is no periodic polling: YapYap checks at launch and from the tray.
// ----------------------------------------------------------------------

const ATTEMPT_FILE: &str = "update-attempt.txt";
const BUSY_POLL: Duration = Duration::from_secs(1);

/// What the main window's update bar shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum UpdateStatus {
    /// Nothing to show.
    #[default]
    Idle,
    /// Downloading at launch, before YapYap reopens on the new version.
    Downloading { version: String, percent: u8 },
    /// Downloaded and verified; restarting applies it.
    Ready { version: String },
    /// Restart requested during dictation; it happens when dictation ends.
    Waiting { version: String },
    /// Installing now; the app is about to close.
    Installing { version: String },
}

struct Downloaded {
    update: Update,
    bytes: Vec<u8>,
}

pub struct UpdaterState<R: Runtime> {
    /// Held while checking or downloading, so checks never overlap.
    checking: AtomicBool,
    /// Set once installation starts, so it can only run once.
    installing: AtomicBool,
    downloaded: Mutex<Option<Downloaded>>,
    status: Mutex<UpdateStatus>,
    menu_item: MenuItem<R>,
}

impl<R: Runtime> UpdaterState<R> {
    pub fn new(menu_item: MenuItem<R>) -> Self {
        Self {
            checking: AtomicBool::new(false),
            installing: AtomicBool::new(false),
            downloaded: Mutex::new(None),
            status: Mutex::new(UpdateStatus::Idle),
            menu_item,
        }
    }

    fn ready_version(&self) -> Option<String> {
        self.downloaded
            .lock()
            .ok()?
            .as_ref()
            .map(|d| d.update.version.clone())
    }
}

/// Clears a flag when the holder ends, on every path.
struct FlagGuard<'a>(&'a AtomicBool);

impl Drop for FlagGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn try_hold(flag: &AtomicBool) -> Option<FlagGuard<'_>> {
    flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| FlagGuard(flag))
}

fn menu_label(status: &UpdateStatus) -> (String, bool) {
    match status {
        UpdateStatus::Idle => (CHECK_LABEL.into(), true),
        UpdateStatus::Downloading { .. } => ("Updating…".into(), false),
        UpdateStatus::Ready { version } => (format!("Restart to update to {version}"), true),
        UpdateStatus::Waiting { .. } => ("Updating after this dictation…".into(), false),
        UpdateStatus::Installing { .. } => ("Updating…".into(), false),
    }
}

fn set_status<R: Runtime>(app: &AppHandle<R>, status: UpdateStatus) {
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return;
    };
    if let Ok(mut current) = state.status.lock() {
        *current = status.clone();
    }
    let (label, enabled) = menu_label(&status);
    let _ = state.menu_item.set_text(label);
    let _ = state.menu_item.set_enabled(enabled);
    let _ = app.emit_to("main", STATUS_EVENT, status);
}

/// Runs the launch-time check. Debug builds never check, so `tauri dev`
/// doesn't replace itself with the released app.
pub fn start_background_checks<R: Runtime>(app: &AppHandle<R>) {
    if cfg!(any(debug_assertions, feature = "dev-build")) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        clear_attempt_if_current(&app);
        check_and_download(&app, Trigger::Launch).await;
    });
}

/// The tray item: restarts into a ready update, or checks now.
pub fn on_menu_click<R: Runtime>(app: &AppHandle<R>) {
    let ready = app
        .try_state::<UpdaterState<R>>()
        .and_then(|state| state.ready_version());
    if ready.is_some() {
        request_restart(app);
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match check_and_download(&app, Trigger::Manual).await {
            Checked::Latest => message(
                &app,
                "YapYap is up to date",
                &format!(
                    "You have the latest version, {}.",
                    app.package_info().version
                ),
                MessageDialogKind::Info,
            ),
            Checked::Failed => message(
                &app,
                "Couldn't check for updates",
                "Check your internet connection and try again.",
                MessageDialogKind::Error,
            ),
            // The bar in the main window and the tray item take over.
            Checked::Ready { .. } | Checked::Busy => {}
        }
    });
}

/// The result of one check, for whoever asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Checked {
    /// Nothing newer.
    Latest,
    /// Downloaded and verified; restarting applies it.
    Ready { version: String },
    /// Offline, GitHub unreachable, or a bad download.
    Failed,
    /// Another check is running, or an update is installing.
    Busy,
}

/// Settings' "Check again". Finds and downloads an update like the tray item.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Checked {
    check_and_download(&app, Trigger::Manual).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Launch,
    Manual,
}

fn attempt_path<R: Runtime>(app: &AppHandle<R>) -> Option<std::path::PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join(ATTEMPT_FILE))
}

/// The version a launch-time install last tried to apply.
fn attempted_version<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    let text = std::fs::read_to_string(attempt_path(app)?).ok()?;
    Some(text.trim().to_owned()).filter(|v| !v.is_empty())
}

fn record_attempt<R: Runtime>(app: &AppHandle<R>, version: &str) {
    if let Some(path) = attempt_path(app) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, version);
    }
}

/// A successful update leaves the attempt file naming the running version.
fn clear_attempt_if_current<R: Runtime>(app: &AppHandle<R>) {
    let current = app.package_info().version.to_string();
    if attempted_version(app).as_deref() == Some(current.as_str()) {
        if let Some(path) = attempt_path(app) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Whether a launch-time install may run for this version: not when the last
/// launch already tried it and we're still on the old version.
fn launch_install_allowed(attempted: Option<&str>, offered: &str) -> bool {
    attempted != Some(offered)
}

fn percent(received: u64, total: Option<u64>) -> u8 {
    match total {
        Some(total) if total > 0 => ((received.min(total) * 100) / total) as u8,
        _ => 0,
    }
}

async fn check_and_download<R: Runtime>(app: &AppHandle<R>, trigger: Trigger) -> Checked {
    // An update would install the released app.
    if cfg!(feature = "dev-build") {
        return Checked::Latest;
    }
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return Checked::Failed;
    };
    let Some(_checking) = try_hold(&state.checking) else {
        return Checked::Busy;
    };
    if state.installing.load(Ordering::SeqCst) {
        return Checked::Busy;
    }
    if trigger == Trigger::Manual {
        let _ = state.menu_item.set_text("Checking for updates…");
        let _ = state.menu_item.set_enabled(false);
    }

    let outcome = async {
        let updater = app.updater()?;
        let check = updater.check();
        let found = if trigger == Trigger::Launch {
            // Don't hold up a launch on a slow or missing network.
            match tokio::time::timeout(LAUNCH_CHECK_TIMEOUT, check).await {
                Ok(result) => result?,
                Err(_) => return Ok(None),
            }
        } else {
            check.await?
        };
        let Some(update) = found else {
            return Ok(None);
        };
        if state.ready_version().as_deref() == Some(update.version.as_str()) {
            return Ok(Some(update.version));
        }
        let show_progress = INSTALL_AT_LAUNCH
            && trigger == Trigger::Launch
            && launch_install_allowed(attempted_version(app).as_deref(), &update.version);
        let version = update.version.clone();
        let mut received = 0u64;
        let mut shown = u8::MAX;
        // download() verifies the signature before returning the bytes.
        let bytes = update
            .download(
                |chunk, total| {
                    received += chunk as u64;
                    let now = percent(received, total);
                    if show_progress && now != shown {
                        shown = now;
                        set_status(
                            app,
                            UpdateStatus::Downloading {
                                version: version.clone(),
                                percent: now,
                            },
                        );
                    }
                },
                || {},
            )
            .await?;
        let version = update.version.clone();
        if let Ok(mut downloaded) = state.downloaded.lock() {
            *downloaded = Some(Downloaded { update, bytes });
        }
        Ok::<_, tauri_plugin_updater::Error>(Some(version))
    }
    .await;

    match outcome {
        Ok(Some(version)) => {
            set_status(
                app,
                UpdateStatus::Ready {
                    version: version.clone(),
                },
            );
            if INSTALL_AT_LAUNCH
                && trigger == Trigger::Launch
                && launch_install_allowed(attempted_version(app).as_deref(), &version)
            {
                record_attempt(app, &version);
                drop(_checking);
                request_restart(app);
            }
            Checked::Ready { version }
        }
        Ok(None) => {
            restore_status(app);
            Checked::Latest
        }
        Err(error) => {
            restore_status(app);
            // Launch checks fail quietly (offline, GitHub unreachable).
            eprintln!("update check failed: {error}");
            Checked::Failed
        }
    }
}

/// Puts the menu and bar back to whatever the current status is.
fn restore_status<R: Runtime>(app: &AppHandle<R>) {
    let current = app
        .try_state::<UpdaterState<R>>()
        .and_then(|state| state.status.lock().ok().map(|s| s.clone()))
        .unwrap_or_default();
    let current = match current {
        UpdateStatus::Downloading { .. } => UpdateStatus::Idle,
        other => other,
    };
    set_status(app, current);
}

fn restart_would_lose_words() -> bool {
    audio_capture::dictation_busy() || system::unfinished_work()
}

/// Restart into the downloaded update now, or as soon as dictation ends.
pub fn request_restart<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return;
    };
    let Some(version) = state.ready_version() else {
        return;
    };
    if let Ok(status) = state.status.lock() {
        if !matches!(*status, UpdateStatus::Ready { .. }) {
            return; // already waiting or installing
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if restart_would_lose_words() {
            set_status(
                &app,
                UpdateStatus::Waiting {
                    version: version.clone(),
                },
            );
            while restart_would_lose_words() {
                tokio::time::sleep(BUSY_POLL).await;
            }
        }
        install(&app, true);
    });
}

/// Installs the ready update, if any. With `reopen`, YapYap starts again on
/// the new version; without it (quitting), it stays closed.
/// Returns false when there was nothing to install or it failed.
fn install<R: Runtime>(app: &AppHandle<R>, reopen: bool) -> bool {
    let Some(state) = app.try_state::<UpdaterState<R>>() else {
        return false;
    };
    if state.installing.swap(true, Ordering::SeqCst) {
        return false;
    }
    let Some(Downloaded { update, bytes }) =
        state.downloaded.lock().ok().and_then(|mut d| d.take())
    else {
        state.installing.store(false, Ordering::SeqCst);
        return false;
    };
    let version = update.version.clone();
    if reopen {
        set_status(
            app,
            UpdateStatus::Installing {
                version: version.clone(),
            },
        );
    }
    // On Windows this starts the quiet installer and exits the process; the
    // installer reopens YapYap only when asked to.
    let update = update.restart_after_install(reopen);
    match update.install(&bytes) {
        Ok(()) => {
            if reopen {
                app.restart();
            }
            true
        }
        Err(error) => {
            eprintln!("update install failed: {error}");
            state.installing.store(false, Ordering::SeqCst);
            if reopen {
                // Keep the package so the user can try again.
                if let Ok(mut downloaded) = state.downloaded.lock() {
                    *downloaded = Some(Downloaded { update, bytes });
                }
                set_status(app, UpdateStatus::Ready { version });
                message(
                    app,
                    "Couldn't install the update",
                    &format!("{error}\n\nYapYap is unchanged. Try again from the tray menu."),
                    MessageDialogKind::Error,
                );
            }
            false
        }
    }
}

/// Called as the app exits: a ready update is installed silently, without
/// reopening YapYap, so the next launch is on the new version.
pub fn install_on_exit<R: Runtime>(app: &AppHandle<R>) {
    install(app, false);
}

/// The current status, for the update bar when the main window loads.
#[tauri::command]
pub fn update_status<R: Runtime>(app: AppHandle<R>) -> UpdateStatus {
    app.try_state::<UpdaterState<R>>()
        .and_then(|state| state.status.lock().ok().map(|s| s.clone()))
        .unwrap_or_default()
}

/// The update bar's "Restart to update" button.
#[tauri::command]
pub fn restart_to_update<R: Runtime>(app: AppHandle<R>) {
    request_restart(&app);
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
    fn flag_guard_allows_one_holder_and_releases_on_drop() {
        let flag = AtomicBool::new(false);
        let first = try_hold(&flag);
        assert!(first.is_some());
        assert!(try_hold(&flag).is_none());
        drop(first);
        assert!(try_hold(&flag).is_some());
    }

    #[test]
    fn status_serializes_for_the_update_bar() {
        let ready = UpdateStatus::Ready {
            version: "0.2.0".into(),
        };
        assert_eq!(
            serde_json::to_string(&ready).unwrap(),
            r#"{"state":"ready","version":"0.2.0"}"#
        );
        assert_eq!(
            serde_json::to_string(&UpdateStatus::Idle).unwrap(),
            r#"{"state":"idle"}"#
        );
    }

    #[test]
    fn launch_install_runs_once_per_offered_version() {
        assert!(launch_install_allowed(None, "0.2.0"));
        assert!(launch_install_allowed(Some("0.1.1"), "0.2.0"));
        assert!(!launch_install_allowed(Some("0.2.0"), "0.2.0"));
    }

    #[test]
    fn download_percent_is_bounded() {
        assert_eq!(percent(50, Some(200)), 25);
        assert_eq!(percent(300, Some(200)), 100);
        assert_eq!(percent(10, None), 0);
        assert_eq!(percent(10, Some(0)), 0);
    }

    #[test]
    fn tray_item_names_the_pending_action() {
        assert_eq!(menu_label(&UpdateStatus::Idle), (CHECK_LABEL.into(), true));
        assert_eq!(
            menu_label(&UpdateStatus::Ready {
                version: "0.2.0".into()
            }),
            ("Restart to update to 0.2.0".into(), true)
        );
        assert!(
            !menu_label(&UpdateStatus::Waiting {
                version: "0.2.0".into()
            })
            .1
        );
    }
}
