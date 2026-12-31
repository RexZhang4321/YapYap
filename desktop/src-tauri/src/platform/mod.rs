//! Compile-time selection of native platform implementations.
#[cfg(target_os = "macos")]
pub(crate) mod app_control_macos;
pub(crate) mod app_identity;
pub(crate) mod clipboard_shared;
pub(crate) mod field_reader;
#[cfg(windows)]
mod focus_windows;
#[cfg(windows)]
pub(crate) mod insertion_windows;
#[cfg(windows)]
pub(crate) use insertion_windows as insertion;
#[cfg(target_os = "macos")]
pub(crate) mod insertion_macos;
pub(crate) mod insertion_shared;
#[cfg(target_os = "macos")]
pub(crate) use insertion_macos as insertion;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "../insertion_unsupported.rs"]
pub(crate) mod insertion;
#[cfg(target_os = "macos")]
pub(crate) mod screen_macos;
pub(crate) mod screen_text;
