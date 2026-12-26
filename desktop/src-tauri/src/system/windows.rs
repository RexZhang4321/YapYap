//! Windows has no per-app question for desktop apps: the microphone follows the
//! privacy switches, and pasting needs no permission.
use super::{Access, Permission, TypingSetting, BACKGROUND_ARG};
use std::ptr::{null, null_mut};
use tauri::AppHandle;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const MICROPHONE_SETTINGS: &str = "ms-settings:privacy-microphone";
const CONSENT: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager and Settings record that the user turned a login item off.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn read(root: HKEY, key: &str, name: &str, kind: u32) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(name));
    let mut buffer = vec![0u8; 4096];
    let mut size = buffer.len() as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            kind,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (status == ERROR_SUCCESS).then(|| {
        buffer.truncate(size as usize);
        buffer
    })
}

fn read_text(root: HKEY, key: &str, name: &str) -> Option<String> {
    let units: Vec<u16> = read(root, key, name, RRF_RT_REG_SZ)?
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16(&units).ok()
}

fn remove(key: &str, name: &str) {
    let (key, name) = (wide(key), wide(name));
    unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
    }
}

/// The three switches in Settings > Privacy & security > Microphone: for the
/// device, for this user's apps, and for desktop apps.
fn microphone_access() -> Access {
    let desktop = format!(r"{CONSENT}\NonPackaged");
    let blocked = [
        (HKEY_LOCAL_MACHINE, CONSENT),
        (HKEY_CURRENT_USER, CONSENT),
        (HKEY_CURRENT_USER, desktop.as_str()),
    ]
    .into_iter()
    .any(|(root, key)| {
        read_text(root, key, "Value").is_some_and(|value| value.eq_ignore_ascii_case("deny"))
    });
    if blocked {
        Access::Blocked
    } else {
        Access::Ready
    }
}

pub(super) fn access(kind: Permission) -> Access {
    match kind {
        Permission::Microphone => microphone_access(),
        Permission::Typing => Access::Ready,
    }
}

pub(super) fn typing_setting() -> Option<TypingSetting> {
    None
}

pub(super) fn request_access(_: &AppHandle, kind: Permission) -> Access {
    let access = access(kind);
    if access == Access::Blocked {
        open(MICROPHONE_SETTINGS);
    }
    access
}

pub(super) fn open(address: &str) -> bool {
    let (verb, address) = (wide("open"), wide(address));
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            address.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    // Values up to 32 are errors.
    result as usize > 32
}

/// The uninstaller removes the login item with this name.
fn item_name(app: &AppHandle) -> String {
    app.package_info().name.clone()
}

/// An odd first byte means the user turned the item off in Task Manager.
fn turned_off(approval: Option<Vec<u8>>) -> bool {
    approval.is_some_and(|bytes| bytes.first().is_some_and(|state| state & 1 == 1))
}

fn login_item(name: &str) -> bool {
    read_text(HKEY_CURRENT_USER, RUN, name).is_some()
        && !turned_off(read(HKEY_CURRENT_USER, APPROVED, name, RRF_RT_REG_BINARY))
}

fn set_login_item(name: &str, command: Option<&str>) -> Result<(), &'static str> {
    if let Some(command) = command {
        let (key, value, data) = (wide(RUN), wide(name), wide(command));
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err("login_item_failed");
        }
    } else {
        remove(RUN, name);
    }
    // Forget an earlier "off" in Task Manager: this is the user's newer choice.
    remove(APPROVED, name);
    Ok(())
}

pub(super) fn opens_at_login(app: &AppHandle) -> Option<bool> {
    Some(login_item(&item_name(app)))
}

pub(super) fn set_open_at_login(app: &AppHandle, enabled: bool) -> Result<(), &'static str> {
    let command = if enabled {
        let path = std::env::current_exe().map_err(|_| "login_item_failed")?;
        Some(format!("\"{}\" {BACKGROUND_ARG}", path.display()))
    } else {
        None
    };
    set_login_item(&item_name(app), command.as_deref())
}

pub(super) fn opened_at_login() -> bool {
    std::env::args().any(|arg| arg == BACKGROUND_ARG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_manager_choice_is_respected() {
        assert!(!turned_off(None));
        assert!(!turned_off(Some(vec![])));
        assert!(!turned_off(Some(vec![2, 0, 0, 0])));
        assert!(!turned_off(Some(vec![6, 0, 0, 0])));
        assert!(turned_off(Some(vec![3, 0, 0, 0, 1, 2, 3, 4])));
        assert!(turned_off(Some(vec![7])));
    }

    #[test]
    #[ignore = "Adds a disposable login item for this user and removes it again"]
    fn login_item_can_be_added_turned_off_and_removed() {
        let name = format!("yapyap-test-{}", std::process::id());
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = set_login_item(&self.0, None);
            }
        }
        let _cleanup = Cleanup(name.clone());
        assert!(!login_item(&name));
        let command = r#""C:\Program Files\YapYap test\none.exe" --background"#;
        set_login_item(&name, Some(command)).unwrap();
        assert!(login_item(&name));
        assert_eq!(
            read_text(HKEY_CURRENT_USER, RUN, &name).as_deref(),
            Some(command)
        );
        set_login_item(&name, None).unwrap();
        assert!(!login_item(&name));
        // Removing it twice is not an error.
        set_login_item(&name, None).unwrap();
    }
}
