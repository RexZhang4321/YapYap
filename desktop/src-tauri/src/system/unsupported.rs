use super::{Access, Permission, TypingSetting};
use tauri::AppHandle;

pub(super) fn access(_: Permission) -> Access {
    Access::Blocked
}
pub(super) fn typing_setting() -> Option<TypingSetting> {
    None
}
pub(super) fn request_access(_: &AppHandle, _: Permission) -> Access {
    Access::Blocked
}
pub(super) fn open(_: &str) -> bool {
    false
}
pub(super) fn opens_at_login(_: &AppHandle) -> Option<bool> {
    None
}
pub(super) fn set_open_at_login(_: &AppHandle, _: bool) -> Result<(), &'static str> {
    Err("login_item_unavailable")
}
pub(super) fn opened_at_login() -> bool {
    false
}
