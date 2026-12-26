//! What the operating system decides for YapYap: microphone and typing
//! permission, opening at sign-in, and the few web pages it may open.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::AppHandle;

/// Passed by the login item, so signing in doesn't open a window.
pub const BACKGROUND_ARG: &str = "--background";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
// Each platform reports the states it can tell apart.
#[allow(dead_code)]
pub enum Access {
    Ready,
    /// The system will ask the user when access is requested.
    Ask,
    /// Only the user can change this, in the system's settings.
    Blocked,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Microphone,
    /// Pasting into other apps.
    Typing,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)]
pub enum TypingSetting {
    /// A list with a switch for each app: "Accessibility", or on macOS 27
    /// "Device Control and Data Access".
    Accessibility,
    /// "System & App Protection Override", macOS 27.3 and later: the user adds
    /// YapYap with the + button and chooses the apps.
    Override,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemStatus {
    microphone: Access,
    typing: Access,
    /// The Mac setting that allows typing, which was renamed. None on Windows.
    typing_setting: Option<TypingSetting>,
    /// None where YapYap can't open at sign-in.
    opens_at_login: Option<bool>,
}

/// The only websites YapYap opens, in the user's browser. The frontend names
/// one; it never sends an address.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Page {
    OpenaiKeys,
    OpenaiBilling,
}

impl Page {
    fn address(self) -> &'static str {
        match self {
            Page::OpenaiKeys => "https://platform.openai.com/api-keys",
            Page::OpenaiBilling => {
                "https://platform.openai.com/settings/organization/billing/overview"
            }
        }
    }
}

// Each platform implements the same contract. Calls may block briefly.
#[cfg(windows)]
#[path = "system/windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "system/macos.rs"]
mod native;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "system/unsupported.rs"]
mod native;

#[tauri::command(async)]
pub fn system_status(app: AppHandle) -> SystemStatus {
    SystemStatus {
        microphone: native::access(Permission::Microphone),
        typing: native::access(Permission::Typing),
        typing_setting: native::typing_setting(),
        opens_at_login: native::opens_at_login(&app),
    }
}

/// Gets the user to allow it in the way the system offers: its own question,
/// or the right page of its settings. Blocks while a question is open, and
/// returns what applies by then.
#[tauri::command(async)]
pub fn request_access(app: AppHandle, kind: Permission) -> Access {
    native::request_access(&app, kind)
}

#[tauri::command(async)]
pub fn open_page(page: Page) -> Result<(), &'static str> {
    if native::open(page.address()) {
        Ok(())
    } else {
        Err("page_unavailable")
    }
}

/// Returns what the system says afterwards, which can differ from the request.
#[tauri::command(async)]
pub fn set_open_at_login(app: AppHandle, enabled: bool) -> Result<bool, &'static str> {
    native::set_open_at_login(&app, enabled)?;
    native::opens_at_login(&app).ok_or("login_item_unavailable")
}

/// Whether this launch came from signing in. Call it during setup.
pub fn opened_at_login() -> bool {
    native::opened_at_login()
}

/// Whether quitting now would lose a recording or its words.
static UNFINISHED: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub fn set_unfinished_work(active: bool) {
    UNFINISHED.store(active, Ordering::Release);
}

pub fn unfinished_work() -> bool {
    UNFINISHED.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_can_only_name_known_pages() {
        for (name, expected) in [
            ("openai-keys", "https://platform.openai.com/api-keys"),
            (
                "openai-billing",
                "https://platform.openai.com/settings/organization/billing/overview",
            ),
        ] {
            let page: Page = serde_json::from_value(name.into()).unwrap();
            assert_eq!(page.address(), expected);
        }
        for name in ["https://example.com", "file:///etc/passwd", "cmd", ""] {
            assert!(serde_json::from_value::<Page>(name.into()).is_err());
        }
    }

    #[test]
    fn status_uses_stable_words() {
        let status = SystemStatus {
            microphone: Access::Ask,
            typing: Access::Blocked,
            typing_setting: Some(TypingSetting::Override),
            opens_at_login: Some(false),
        };
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({"microphone": "ask", "typing": "blocked", "typingSetting": "override", "opensAtLogin": false})
        );
    }
}
