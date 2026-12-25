//! The pill at the bottom of the screen. Its native window has one fixed size,
//! is transparent and lets clicks through; the WebView draws and animates the
//! pill inside it, so nothing on screen jumps when the pill grows.
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
#[cfg(any(not(target_os = "macos"), test))]
use tauri::{PhysicalPosition, PhysicalSize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Hidden,
    /// Recording: the bars follow the voice, beside any live words.
    Listening,
    /// Turning the recording into words.
    Working,
    /// The words are in place.
    Done,
    /// Something to read, such as why nothing was pasted.
    Notice,
}

/// Colours a notice: everything is fine, the user needs to act, or it passes by itself.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Voice,
    Warn,
    Quiet,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Learned {
    pub heard: String,
    pub meant: String,
}

// UTF-16 units, the budget the frontend counts in.
const MAX_TEXT: usize = 2048;
const MAX_HINT: usize = 256;
const MAX_LEARNED: usize = 256;
const MAX_KEYS: usize = 6;
const MAX_KEY: usize = 32;

// Logical pixels, matching tauri.conf.json: room for the widest pill, its shadow
// and its distance from the taskbar or Dock.
const WIDTH: f64 = 560.0;
const HEIGHT: f64 = 170.0;
/// The pill's own exit animation plays before the window goes.
const LEAVE: Duration = Duration::from_millis(220);

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub epoch: u32,
    pub revision: u32,
    pub phase: Phase,
    /// Live words, or a notice's sentence.
    pub text: String,
    /// A notice's second line, followed by `keys` drawn as key caps.
    pub hint: String,
    pub keys: Vec<String>,
    pub tone: Tone,
    pub learned: Option<Learned>,
}

impl Snapshot {
    fn validate(&self) -> Result<(), &'static str> {
        let fits = |text: &str, most: usize| text.encode_utf16().count() <= most;
        let bounded = fits(&self.text, MAX_TEXT)
            && fits(&self.hint, MAX_HINT)
            && self.keys.len() <= MAX_KEYS
            && self.keys.iter().all(|key| fits(key, MAX_KEY))
            && self.learned.as_ref().is_none_or(|learned| {
                fits(&learned.heard, MAX_LEARNED) && fits(&learned.meant, MAX_LEARNED)
            });
        let plain = self.hint.is_empty() && self.keys.is_empty() && self.learned.is_none();
        // Only a notice explains something, and nothing outlives a dictation.
        let consistent = match self.phase {
            Phase::Notice => true,
            Phase::Listening | Phase::Working => plain,
            Phase::Hidden | Phase::Done => plain && self.text.is_empty(),
        };
        if bounded && consistent {
            Ok(())
        } else {
            Err("overlay_payload_invalid")
        }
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

/// Bottom centre of the work area, in physical pixels.
#[cfg(any(not(target_os = "macos"), test))]
fn frame(
    origin: PhysicalPosition<i32>,
    area: PhysicalSize<u32>,
    scale: f64,
) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let size = PhysicalSize::new(
        ((WIDTH * scale).round() as u32).min(area.width),
        ((HEIGHT * scale).round() as u32).min(area.height),
    );
    let position = PhysicalPosition::new(
        origin.x + (area.width - size.width) as i32 / 2,
        origin.y + (area.height - size.height) as i32,
    );
    (position, size)
}

/// The Mac places its own panel, in points.
#[cfg(target_os = "macos")]
fn place(window: &WebviewWindow) -> tauri::Result<()> {
    native::place(window, (WIDTH, HEIGHT))
}

#[cfg(not(target_os = "macos"))]
fn place(window: &WebviewWindow) -> tauri::Result<()> {
    // Choose the foreground application's monitor, including its work area and
    // DPI. Fall back to the primary monitor when no foreground rect is available.
    let monitor = native::foreground_monitor(window)?;
    if let Some(monitor) = monitor.or(window.primary_monitor()?) {
        let area = monitor.work_area();
        let (position, size) = frame(area.position, area.size, monitor.scale_factor());
        window.set_position(position)?;
        // Moving to a monitor with another scale resizes the window; set the
        // size for the new one, and the position again in case that moved it.
        if window.inner_size()? != size {
            window.set_size(size)?;
            window.set_position(position)?;
        }
    }
    Ok(())
}

fn apply(app: &AppHandle, snapshot: Snapshot) -> Result<(), &'static str> {
    let state = app.state::<OverlayState>();
    let mut current = state.0.lock().map_err(|_| "overlay_unavailable")?;
    if !is_newer(&current, &snapshot) {
        return Ok(());
    }
    let window = app
        .get_webview_window("overlay")
        .ok_or("overlay_unavailable")?;
    let hidden = snapshot.phase == Phase::Hidden;
    if !hidden && current.phase == Phase::Hidden {
        place(&window).map_err(|_| "overlay_unavailable")?;
    }
    // Also clears the WebView's text on hiding, so discarded words are not
    // kept in its DOM and delayed events cannot restore them.
    window
        .emit("overlay-state", &snapshot)
        .map_err(|_| "overlay_unavailable")?;
    if hidden {
        leave_later(app, snapshot.epoch, snapshot.revision);
    } else {
        native::show_passive(&window).map_err(|_| "overlay_unavailable")?;
    }
    *current = snapshot;
    Ok(())
}

/// Hides the native window once the pill has animated away, unless something
/// newer is showing by then.
fn leave_later(app: &AppHandle, epoch: u32, revision: u32) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(LEAVE).await;
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let state = handle.state::<OverlayState>();
            let still_hidden = state.0.lock().is_ok_and(|current| {
                current.phase == Phase::Hidden
                    && (current.epoch, current.revision) == (epoch, revision)
            });
            if let Some(window) = handle
                .get_webview_window("overlay")
                .filter(|_| still_hidden)
            {
                let _ = hide(&window);
            }
        });
    });
}

/// Call once during setup, before anything shows.
pub fn prepare(window: &WebviewWindow) -> tauri::Result<()> {
    window.set_ignore_cursor_events(true)?;
    #[cfg(target_os = "macos")]
    native::prepare(window, (WIDTH, HEIGHT))?;
    Ok(())
}

pub fn hide(window: &WebviewWindow) -> tauri::Result<()> {
    native::hide(window)
}

/// The recording's loudness (RMS, 0 to 1) for the bars, about 20 times a second.
pub fn voice_level(app: &AppHandle, rms: f32) {
    let listening = app
        .state::<OverlayState>()
        .0
        .lock()
        .is_ok_and(|current| current.phase == Phase::Listening);
    if listening {
        let _ = app.emit_to("overlay", "voice-level", rms);
    }
}

#[tauri::command]
pub async fn update_overlay(app: AppHandle, snapshot: Snapshot) -> Result<(), &'static str> {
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
    fn snapshots_are_bounded_and_reject_unknown_fields() {
        let valid = r#"{"epoch":1,"revision":1,"phase":"listening","text":"你好 😀","hint":"","keys":[],"tone":"voice","learned":null}"#;
        assert!(serde_json::from_str::<Snapshot>(valid)
            .unwrap()
            .validate()
            .is_ok());
        for invalid in [
            r#"{"epoch":1,"revision":1,"phase":"listening"}"#.to_string(),
            valid.replace("listening", "unknown"),
            valid.replace("\"voice\"", "\"loud\""),
            valid.replace("null}", "null,\"apiKey\":\"fixture\"}"),
        ] {
            assert!(serde_json::from_str::<Snapshot>(&invalid).is_err());
        }
        let mut snapshot = Snapshot {
            phase: Phase::Listening,
            text: "😀".repeat(MAX_TEXT / 2),
            ..Snapshot::default()
        };
        assert!(snapshot.validate().is_ok());
        snapshot.text.push('a');
        assert_eq!(snapshot.validate(), Err("overlay_payload_invalid"));
        let notice = Snapshot {
            phase: Phase::Notice,
            text: "Nowhere to paste that.".into(),
            hint: "Click a text box, then press".into(),
            keys: vec!["Ctrl".into(), "Alt".into(), "F8".into()],
            tone: Tone::Warn,
            ..Snapshot::default()
        };
        assert!(notice.validate().is_ok());
        for broken in [
            Snapshot {
                hint: "a".repeat(MAX_HINT + 1),
                ..notice.clone()
            },
            Snapshot {
                keys: vec!["F8".into(); MAX_KEYS + 1],
                ..notice.clone()
            },
            Snapshot {
                keys: vec!["a".repeat(MAX_KEY + 1)],
                ..notice.clone()
            },
            Snapshot {
                learned: Some(Learned {
                    heard: "a".repeat(MAX_LEARNED + 1),
                    meant: "b".into(),
                }),
                ..notice.clone()
            },
        ] {
            assert!(broken.validate().is_err());
        }
    }

    #[test]
    fn nothing_is_kept_once_a_dictation_is_over() {
        for phase in [Phase::Hidden, Phase::Done] {
            let empty = Snapshot {
                phase,
                ..Snapshot::default()
            };
            assert!(empty.validate().is_ok());
            let words = Snapshot {
                text: "kept words".into(),
                ..empty.clone()
            };
            assert!(words.validate().is_err());
        }
        // Keys, a hint and a learned word belong to notices only.
        for phase in [Phase::Hidden, Phase::Listening, Phase::Working, Phase::Done] {
            let snapshot = Snapshot {
                phase,
                ..Snapshot::default()
            };
            for extra in [
                Snapshot {
                    hint: "press".into(),
                    ..snapshot.clone()
                },
                Snapshot {
                    keys: vec!["F8".into()],
                    ..snapshot.clone()
                },
                Snapshot {
                    learned: Some(Learned::default()),
                    ..snapshot.clone()
                },
            ] {
                assert!(extra.validate().is_err());
            }
        }
    }

    #[test]
    fn window_sits_centred_on_the_bottom_of_the_work_area() {
        // A second monitor to the left, with a taskbar already excluded.
        let (position, size) = frame(
            PhysicalPosition::new(-1920, 0),
            PhysicalSize::new(1920, 1040),
            1.0,
        );
        assert_eq!(size, PhysicalSize::new(560, 170));
        assert_eq!(position, PhysicalPosition::new(-1240, 870));
        // Sizes are logical; the work area is physical.
        let (position, size) = frame(
            PhysicalPosition::new(0, 50),
            PhysicalSize::new(3840, 2060),
            2.0,
        );
        assert_eq!(size, PhysicalSize::new(1120, 340));
        assert_eq!(position, PhysicalPosition::new(1360, 1770));
        // Never larger than a tiny screen.
        let (position, size) = frame(
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(500, 120),
            1.0,
        );
        assert_eq!(size, PhysicalSize::new(500, 120));
        assert_eq!(position, PhysicalPosition::new(0, 0));
    }

    #[test]
    fn old_page_updates_cannot_override_a_reload_or_newer_state() {
        let current = Snapshot {
            epoch: 2,
            revision: 1,
            ..Snapshot::default()
        };
        let next = |epoch, revision| Snapshot {
            epoch,
            revision,
            phase: Phase::Listening,
            ..Snapshot::default()
        };
        assert!(!is_newer(&current, &next(1, 100)));
        assert!(!is_newer(&current, &next(2, 1)));
        assert!(is_newer(&current, &next(2, 2)));
    }
}
