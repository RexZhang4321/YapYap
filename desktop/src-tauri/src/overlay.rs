use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Hidden,
    Recording,
    Processing,
    Ready,
    Error,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Preview {
    #[default]
    Off,
    Connecting,
    Listening,
    Finishing,
    Completed,
    Failed,
}

const MAX_OVERLAY_TEXT: usize = 2048; // Same UTF-16 budget as the frontend.
const MAX_OVERLAY_NOTICE: usize = 512;
const MAX_OVERLAY_KEY: usize = 64;

// Base overlay size in logical pixels, matching tauri.conf.json. The overlay
// may grow to fit a long message, up to these fractions of the work area.
const BASE_WIDTH: f64 = 440.0;
const BASE_HEIGHT: f64 = 148.0;
const MAX_WIDTH_FRACTION: f64 = 0.6;
const MAX_HEIGHT_FRACTION: f64 = 0.4;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub epoch: u32,
    pub revision: u32,
    pub phase: Phase,
    pub text: String,
    pub preview: Preview,
    #[serde(rename = "hasGap")]
    pub has_gap: bool,
    pub notice: String,
    #[serde(rename = "pasteKey")]
    pub paste_key: String,
    #[serde(rename = "escapeKey")]
    pub escape_key: bool,
}

impl Snapshot {
    fn validate(&self) -> Result<(), &'static str> {
        if self.text.encode_utf16().count() > MAX_OVERLAY_TEXT
            || self.notice.encode_utf16().count() > MAX_OVERLAY_NOTICE
            || self.paste_key.encode_utf16().count() > MAX_OVERLAY_KEY
            || (self.phase == Phase::Hidden
                && (!self.notice.is_empty() || !self.paste_key.is_empty() || self.escape_key))
            || ((self.phase == Phase::Hidden || self.preview == Preview::Off)
                && (!self.text.is_empty() || self.has_gap))
            || (self.phase == Phase::Hidden && self.preview != Preview::Off)
        {
            return Err("overlay_payload_invalid");
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct OverlayState(pub Mutex<Snapshot>);

#[tauri::command]
pub fn claim_overlay(state: tauri::State<'_, OverlayState>) -> Result<Snapshot, &'static str> {
    let mut current = state.0.lock().map_err(|_| "overlay_unavailable")?;
    current.epoch = current.epoch.checked_add(1).ok_or("overlay_unavailable")?;
    current.revision = 0;
    Ok(current.clone())
}

fn is_newer(current: &Snapshot, next: &Snapshot) -> bool {
    next.epoch == current.epoch && next.revision > current.revision
}

#[tauri::command]
pub fn overlay_snapshot(state: tauri::State<'_, OverlayState>) -> Result<Snapshot, &'static str> {
    state
        .0
        .lock()
        .map(|value| value.clone())
        .map_err(|_| "overlay_unavailable")
}

// Native window operations implement the same contract on every desktop.
#[cfg(windows)]
#[path = "overlay/windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "overlay/macos.rs"]
mod native;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "overlay/unsupported.rs"]
mod native;

// Bottom-center the overlay in the monitor's work area.
fn place(
    window: &WebviewWindow,
    monitor: &tauri::window::Monitor,
    size: PhysicalSize<u32>,
) -> tauri::Result<()> {
    let area = monitor.work_area();
    let margin = (24.0 * monitor.scale_factor()).round() as i32;
    window.set_position(PhysicalPosition::new(
        area.position.x + (area.size.width as i32 - size.width as i32).max(0) / 2,
        area.position.y + (area.size.height as i32 - size.height as i32 - margin).max(0),
    ))
}

fn position(window: &WebviewWindow) -> tauri::Result<()> {
    // Choose the foreground application's monitor, including its work area and
    // DPI. Fall back to the primary monitor when no foreground rect is available.
    let monitor = native::foreground_monitor(window)?;
    if let Some(monitor) = monitor.or(window.primary_monitor()?) {
        place(window, &monitor, window.outer_size()?)?;
    }
    Ok(())
}

// Clamp a requested size (logical px) between the base size and a fraction of
// the work area (physical px). Never shrinks below the base size, even on a
// work area too small to hold the cap.
fn fitted(width: f64, height: f64, area: PhysicalSize<u32>, scale: f64) -> PhysicalSize<u32> {
    let clamp = |requested: f64, base: f64, available: u32, fraction: f64| {
        let base = base * scale;
        let limit = (available as f64 * fraction).floor().max(base);
        (requested * scale).ceil().clamp(base, limit) as u32
    };
    PhysicalSize::new(
        clamp(width, BASE_WIDTH, area.width, MAX_WIDTH_FRACTION),
        clamp(height, BASE_HEIGHT, area.height, MAX_HEIGHT_FRACTION),
    )
}

fn resize(app: &tauri::AppHandle, width: f64, height: f64) -> Result<(), &'static str> {
    let state = app.state::<OverlayState>();
    let current = state.0.lock().map_err(|_| "overlay_unavailable")?;
    // A hidden overlay keeps its base size for the next show.
    if current.phase == Phase::Hidden {
        return Ok(());
    }
    let window = app
        .get_webview_window("overlay")
        .ok_or("overlay_unavailable")?;
    let fit = || -> tauri::Result<()> {
        let Some(monitor) = window.current_monitor()?.or(window.primary_monitor()?) else {
            return Ok(());
        };
        let size = fitted(
            width,
            height,
            monitor.work_area().size,
            window.scale_factor()?,
        );
        if window.inner_size()? != size {
            window.set_size(size)?;
            place(&window, &monitor, size)?;
        }
        Ok(())
    };
    fit().map_err(|_| "overlay_unavailable")
}

/// The overlay WebView asks for the size its content needs; the native side
/// bounds it, so the overlay cannot cover more than part of the screen.
#[tauri::command]
pub async fn fit_overlay(
    app: tauri::AppHandle,
    width: f64,
    height: f64,
) -> Result<(), &'static str> {
    if !width.is_finite() || !height.is_finite() {
        return Err("overlay_payload_invalid");
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(resize(&handle, width, height));
    })
    .map_err(|_| "overlay_unavailable")?;
    receive.await.map_err(|_| "overlay_unavailable")?
}

fn apply(app: &tauri::AppHandle, snapshot: Snapshot) -> Result<(), &'static str> {
    let state = app.state::<OverlayState>();
    let mut current = state.0.lock().map_err(|_| "overlay_unavailable")?;
    if !is_newer(&current, &snapshot) {
        return Ok(());
    }
    let window = app
        .get_webview_window("overlay")
        .ok_or("overlay_unavailable")?;
    if snapshot.phase == Phase::Hidden {
        hide(&window).map_err(|_| "overlay_unavailable")?;
    } else {
        if current.phase == Phase::Hidden {
            position(&window).map_err(|_| "overlay_unavailable")?;
        }
        window
            .emit("overlay-state", &snapshot)
            .map_err(|_| "overlay_unavailable")?;
        native::show_passive(&window).map_err(|_| "overlay_unavailable")?;
    }
    // Clear the hidden WebView's text too, so discarded previews are not kept
    // in its DOM and delayed events cannot restore them.
    if snapshot.phase == Phase::Hidden {
        window
            .emit("overlay-state", &snapshot)
            .map_err(|_| "overlay_unavailable")?;
    }
    *current = snapshot;
    Ok(())
}

pub fn hide(window: &WebviewWindow) -> tauri::Result<()> {
    native::hide(window)?;
    // Return to the base size so the next show is positioned for it.
    window.set_size(LogicalSize::new(BASE_WIDTH, BASE_HEIGHT))
}

#[tauri::command]
pub async fn update_overlay(app: tauri::AppHandle, snapshot: Snapshot) -> Result<(), &'static str> {
    snapshot.validate()?;
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(apply(&handle, snapshot));
    })
    .map_err(|_| "overlay_unavailable")?;
    receive.await.map_err(|_| "overlay_unavailable")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_accept_bounded_preview_only_and_reject_unknown_fields() {
        assert!(
            serde_json::from_str::<Snapshot>(r#"{"epoch":1,"revision":1,"phase":"unknown"}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<Snapshot>(
            r#"{"epoch":1,"revision":1,"phase":"recording","text":"你好 😀","preview":"listening","hasGap":false,"notice":"","pasteKey":"","escapeKey":true}"#
        )
        .is_ok());
        let value = serde_json::to_value(Snapshot {
            epoch: 1,
            revision: 2,
            phase: Phase::Error,
            ..Snapshot::default()
        })
        .unwrap();
        assert_eq!(value.as_object().unwrap().len(), 9);
        assert_eq!(value["phase"], "error");
        assert!(serde_json::from_str::<Snapshot>(
            r#"{"epoch":1,"revision":1,"phase":"recording","text":"","preview":"off","hasGap":false,"notice":"","pasteKey":"","escapeKey":false,"apiKey":"fixture"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<Snapshot>(
            r#"{"epoch":1,"revision":1,"phase":"recording","text":"","preview":"unknown","hasGap":false,"notice":"","pasteKey":"","escapeKey":false}"#
        ).is_err());
        let mut snapshot = Snapshot {
            phase: Phase::Recording,
            preview: Preview::Listening,
            text: "😀".repeat(MAX_OVERLAY_TEXT / 2),
            ..Snapshot::default()
        };
        assert!(snapshot.validate().is_ok());
        snapshot.text.push('a');
        assert_eq!(snapshot.validate(), Err("overlay_payload_invalid"));
        snapshot.text = "retained preview".into();
        snapshot.phase = Phase::Hidden;
        assert!(snapshot.validate().is_err());
        snapshot.phase = Phase::Recording;
        snapshot.preview = Preview::Off;
        assert!(snapshot.validate().is_err());
        snapshot.text.clear();
        snapshot.has_gap = true;
        assert!(snapshot.validate().is_err());
        snapshot.has_gap = false;
        assert!(snapshot.validate().is_ok());
        snapshot.phase = Phase::Error;
        snapshot.notice = "OpenAI rejected the key.".into();
        snapshot.paste_key = "Option+V".into();
        snapshot.escape_key = true;
        assert!(snapshot.validate().is_ok());
        snapshot.notice = "a".repeat(MAX_OVERLAY_NOTICE + 1);
        assert!(snapshot.validate().is_err());
        snapshot.notice.clear();
        snapshot.phase = Phase::Hidden;
        assert!(snapshot.validate().is_err());
    }

    #[test]
    fn fitted_size_stays_between_base_and_work_area_fraction() {
        let area = PhysicalSize::new(1920, 1040);
        assert_eq!(fitted(0.0, 0.0, area, 1.0), PhysicalSize::new(440, 148));
        assert_eq!(fitted(700.5, 200.0, area, 1.0), PhysicalSize::new(701, 200));
        assert_eq!(
            fitted(5000.0, 5000.0, area, 1.0),
            PhysicalSize::new(1152, 416)
        );
        // Requests are logical; limits are physical.
        let hidpi = PhysicalSize::new(3840, 2160);
        assert_eq!(
            fitted(600.0, 148.0, hidpi, 2.0),
            PhysicalSize::new(1200, 296)
        );
        assert_eq!(
            fitted(5000.0, 5000.0, hidpi, 2.0),
            PhysicalSize::new(2304, 864)
        );
        // A tiny work area never shrinks the overlay below its base size.
        assert_eq!(
            fitted(5000.0, 5000.0, PhysicalSize::new(500, 200), 1.0),
            PhysicalSize::new(440, 148)
        );
    }

    #[test]
    fn old_page_updates_cannot_override_a_reload_or_newer_discard() {
        let current = Snapshot {
            epoch: 2,
            revision: 1,
            phase: Phase::Hidden,
            ..Snapshot::default()
        };
        assert!(!is_newer(
            &current,
            &Snapshot {
                epoch: 1,
                revision: 100,
                phase: Phase::Recording,
                text: "old preview".into(),
                preview: Preview::Listening,
                ..Snapshot::default()
            }
        ));
        assert!(!is_newer(
            &current,
            &Snapshot {
                epoch: 2,
                revision: 1,
                phase: Phase::Recording,
                ..Snapshot::default()
            }
        ));
        assert!(is_newer(
            &current,
            &Snapshot {
                epoch: 2,
                revision: 2,
                phase: Phase::Recording,
                ..Snapshot::default()
            }
        ));
    }
}
