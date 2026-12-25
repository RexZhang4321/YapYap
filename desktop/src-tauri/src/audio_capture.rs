//! Native microphone capture. Both platforms append mono Float32 samples to one
//! in-memory buffer. The webview receives level and lifecycle events only;
//! live upload and the final WAV are sliced from that buffer. The microphone is
//! open only between start and stop.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use crate::pcm_buffer::PcmBuffer;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::{Channel, InvokeResponseBody, Response};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCaptureStarted {
    sample_rate: f64,
    channel_count: u32,
    device_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCaptureStopped {
    callbacks: u64,
    frame_count: u64,
    sample_rate: f64,
}

const LEVEL_INTERVAL: Duration = Duration::from_millis(50);

/// Receives the loudness for the overlay's bars.
type Meter = Box<dyn Fn(f32) + Send + Sync>;

pub(crate) struct SharedCapture {
    buffer: Mutex<PcmBuffer>,
    sink: Mutex<Option<Channel<InvokeResponseBody>>>,
    last_level: Mutex<Option<Instant>>,
    meter: Option<Meter>,
}

impl SharedCapture {
    fn new(events: Channel<InvokeResponseBody>, meter: Option<Meter>) -> Self {
        Self {
            buffer: Mutex::new(PcmBuffer::new()),
            sink: Mutex::new(Some(events)),
            last_level: Mutex::new(None),
            meter,
        }
    }

    fn set_rate(&self, rate: u32) -> Result<(), String> {
        self.buffer
            .lock()
            .map_err(|_| "microphone_busy".to_string())?
            .set_rate(rate)
    }

    fn push_samples(&self, samples: &[f32]) {
        let outcome = {
            let mut buffer = match self.buffer.lock() {
                Ok(buffer) => buffer,
                Err(_) => return,
            };
            buffer.append(samples)
        };
        let Some(outcome) = outcome else {
            return;
        };
        if outcome.hit_cap && self.mark_overflow() {
            self.send_json(r#"{"type":"ended","reason":"limit"}"#);
        }
        if outcome.stored && self.level_due() {
            let rms = if outcome.rms.is_finite() {
                outcome.rms
            } else {
                0.0
            };
            if let Some(meter) = &self.meter {
                meter(rms);
            }
            self.send_json(&serde_json::json!({"type": "level", "rms": rms}).to_string());
        }
    }

    fn mark_overflow(&self) -> bool {
        let Ok(mut buffer) = self.buffer.lock() else {
            return false;
        };
        if buffer.overflow_notified() {
            return false;
        }
        buffer.mark_overflow();
        true
    }

    fn level_due(&self) -> bool {
        let Ok(mut last) = self.last_level.lock() else {
            return false;
        };
        let now = Instant::now();
        let due = level_due(*last, now);
        if due {
            *last = Some(now);
        }
        due
    }

    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    fn ended(&self) {
        self.send_json(r#"{"type":"ended"}"#);
    }

    fn send_json(&self, json: &str) {
        let Ok(sink) = self.sink.lock() else {
            return;
        };
        if let Some(channel) = sink.as_ref() {
            let _ = channel.send(InvokeResponseBody::Json(json.to_owned()));
        }
    }
}

fn level_due(last: Option<Instant>, now: Instant) -> bool {
    match last {
        Some(last) => now.saturating_duration_since(last) >= LEVEL_INTERVAL,
        None => true,
    }
}

static SESSION: Mutex<Option<Arc<SharedCapture>>> = Mutex::new(None);
/// When the last recording stopped. Transcription, cleanup and insertion run
/// for a while after that, so the updater treats this window as busy too.
static LAST_STOP: Mutex<Option<Instant>> = Mutex::new(None);
const AFTER_STOP_BUSY: Duration = Duration::from_secs(45);

/// Whether a dictation is recording or was released recently enough that its
/// transcript may still be on the way. The updater waits for this to clear
/// before it restarts the app.
pub(crate) fn dictation_busy() -> bool {
    let recording = SESSION
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .is_some_and(|capture| capture.buffer.lock().is_ok_and(|buffer| buffer.accepting()));
    let recently_stopped = LAST_STOP
        .lock()
        .ok()
        .and_then(|last| *last)
        .is_some_and(|at| at.elapsed() < AFTER_STOP_BUSY);
    recording || recently_stopped
}

fn session() -> Result<Arc<SharedCapture>, String> {
    SESSION
        .lock()
        .map_err(|_| "microphone_busy".to_string())?
        .clone()
        .ok_or_else(|| "microphone_not_recording".to_string())
}

pub(crate) fn begin(
    events: Channel<InvokeResponseBody>,
    meter: Option<Meter>,
) -> Result<Arc<SharedCapture>, String> {
    let mut guard = SESSION.lock().map_err(|_| "microphone_busy".to_string())?;
    if guard.is_some() {
        return Err("microphone_busy".into());
    }
    let capture = Arc::new(SharedCapture::new(events, meter));
    *guard = Some(capture.clone());
    Ok(capture)
}

/// Drop a session that never started recording, overwriting any samples first.
pub(crate) fn abandon() {
    if let Ok(mut guard) = SESSION.lock() {
        if let Some(capture) = guard.take() {
            if let Ok(mut buffer) = capture.buffer.lock() {
                buffer.release();
            }
        }
    }
}

pub(crate) fn finish_stop() -> Result<NativeCaptureStopped, String> {
    let capture = session()?;
    let (callbacks, frames, rate) = {
        let mut buffer = capture
            .buffer
            .lock()
            .map_err(|_| "microphone_busy".to_string())?;
        if !buffer.accepting() {
            return Err("microphone_not_recording".into());
        }
        buffer.close();
        if let Ok(mut last) = LAST_STOP.lock() {
            *last = Some(Instant::now());
        }
        (buffer.callbacks(), buffer.frame_count(), buffer.rate())
    };
    capture.send_json(&serde_json::json!({"type": "flushed", "callbacks": callbacks}).to_string());
    Ok(NativeCaptureStopped {
        callbacks,
        frame_count: frames as u64,
        sample_rate: f64::from(rate),
    })
}

fn capture_wav() -> Result<Vec<u8>, String> {
    let capture = session()?;
    let buffer = capture
        .buffer
        .lock()
        .map_err(|_| "microphone_busy".to_string())?;
    buffer.encode_wav()
}

fn take_live(flush: bool) -> Result<Vec<u8>, String> {
    let Ok(capture) = session() else {
        return Ok(Vec::new());
    };
    let mut buffer = capture
        .buffer
        .lock()
        .map_err(|_| "microphone_busy".to_string())?;
    buffer.take_live(flush)
}

/// Starts capture. `events` receives JSON only: `level` while samples arrive,
/// `ended` when the device is lost (`"reason":"limit"` when the recording hits its size cap), and
/// `flushed` after the last sample on stop.
#[tauri::command]
pub async fn start_native_capture(
    app: tauri::AppHandle,
    device_name: Option<String>,
    events: Channel<InvokeResponseBody>,
) -> Result<NativeCaptureStarted, String> {
    let meter: Meter = Box::new(move |rms| crate::overlay::voice_level(&app, rms));
    let capture = begin(events, Some(meter))?;
    let started = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        {
            macos::start(device_name, capture)
        }
        #[cfg(windows)]
        {
            windows::start(device_name, capture)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (device_name, capture);
            Err("microphone_native_unsupported".into())
        }
    })
    .await
    .unwrap_or_else(|_| Err("microphone_start_failed".to_string()));
    if started.is_err() {
        abandon();
    }
    started
}

#[tauri::command]
pub async fn stop_native_capture() -> Result<NativeCaptureStopped, String> {
    tauri::async_runtime::spawn_blocking(|| {
        #[cfg(target_os = "macos")]
        let stopped = macos::stop();
        #[cfg(windows)]
        let stopped = windows::stop();
        #[cfg(not(any(target_os = "macos", windows)))]
        let stopped = Err("microphone_native_unsupported".to_string());
        match stopped {
            Ok(()) => finish_stop(),
            Err(error) if error == "microphone_not_recording" => Err(error),
            Err(error) => {
                let _ = finish_stop();
                Err(error)
            }
        }
    })
    .await
    .map_err(|_| "microphone_stop_failed".to_string())?
}

/// PCM16 mono WAV of the retained recording, for playback, Download WAV, and
/// the existing final-transcription command.
#[tauri::command]
pub fn native_capture_wav() -> Result<Response, String> {
    Ok(Response::new(capture_wav()?))
}

/// Next 24 kHz PCM16 slice of audio not yet returned for live upload.
#[tauri::command]
pub fn take_native_live_audio(flush: bool) -> Result<Response, String> {
    Ok(Response::new(take_live(flush)?))
}

/// Overwrite and free the retained recording. Refuses while a capture is still open.
#[tauri::command]
pub fn clear_native_capture() -> Result<(), String> {
    let mut guard = SESSION.lock().map_err(|_| "microphone_busy".to_string())?;
    let Some(capture) = guard.as_ref() else {
        return Ok(());
    };
    {
        let mut buffer = capture
            .buffer
            .lock()
            .map_err(|_| "microphone_busy".to_string())?;
        if buffer.accepting() {
            return Err("microphone_busy".into());
        }
        buffer.release();
    }
    *guard = None;
    Ok(())
}

#[derive(Serialize)]
pub struct Microphones {
    /// The one "System default" means right now.
    default: Option<String>,
    names: Vec<String>,
}

/// Names of the connected microphones. Listing them doesn't open one.
#[tauri::command(async)]
pub fn list_microphones() -> Microphones {
    #[cfg(target_os = "macos")]
    let (default, listed) = macos::microphones();
    #[cfg(windows)]
    let (default, listed) = windows::microphones();
    #[cfg(not(any(target_os = "macos", windows)))]
    let (default, listed): (Option<String>, Vec<String>) = (None, Vec::new());
    let mut names: Vec<String> = Vec::new();
    for name in listed {
        // Two identical devices can't be told apart by name; list one.
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    Microphones { default, names }
}

/// What the user decided about the microphone, or None if they weren't asked yet.
#[cfg(target_os = "macos")]
pub(crate) fn microphone_allowed() -> Option<bool> {
    macos::permission()
}

/// Shows the system's own question and waits for the answer.
#[cfg(target_os = "macos")]
pub(crate) fn request_microphone() {
    let _ = macos::ensure_permission();
}

/// Averages deinterleaved channels into mono Float32.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) fn mono_samples(channels: &[&[f32]]) -> Vec<f32> {
    let frames = channels
        .iter()
        .map(|channel| channel.len())
        .min()
        .unwrap_or(0);
    let scale = 1.0 / channels.len().max(1) as f32;
    let mut samples = Vec::with_capacity(frames);
    for frame in 0..frames {
        let sum: f32 = channels.iter().map(|channel| channel[frame]).sum();
        samples.push(sum * scale);
    }
    samples
}

/// Averages interleaved frames into mono Float32, dropping a trailing partial frame.
#[cfg_attr(not(any(test, windows)), allow(dead_code))]
pub(crate) fn mono_interleaved(frames: &[f32], channels: usize) -> Vec<f32> {
    let channels = channels.max(1);
    let count = frames.len() / channels;
    let mut mono = Vec::with_capacity(count);
    for frame in 0..count {
        let start = frame * channels;
        let sum: f32 = frames[start..start + channels].iter().copied().sum();
        mono.push(sum / channels as f32);
    }
    mono
}

/// Map a backend's text to a fixed code. The text itself is never returned.
pub(crate) fn classify_backend_error(description: &str) -> &'static str {
    let text = description.to_ascii_lowercase();
    if text.contains("access is denied")
        || text.contains("0x80070005")
        || text.contains("e_accessdenied")
        || text.contains("privacy")
    {
        "microphone_denied"
    } else if text.contains("0x80070490")
        || text.contains("element not found")
        || text.contains("device not found")
    {
        "microphone_device_missing"
    } else if text.contains("no longer available")
        || text.contains("not available")
        || text.contains("no device")
    {
        "microphone_unavailable"
    } else {
        "microphone_start_failed"
    }
}

/// Matches a WebView microphone label to a native input name. WebViews use the
/// device name, sometimes with a suffix, so prefer exact then prefix matches.
#[cfg_attr(not(any(test, target_os = "macos", windows)), allow(dead_code))]
pub(crate) fn choose_device<'a, T>(label: &str, devices: &'a [(T, String)]) -> Option<&'a T> {
    devices
        .iter()
        .find(|(_, name)| name == label)
        .or_else(|| {
            devices
                .iter()
                .filter(|(_, name)| !name.is_empty() && label.starts_with(name.as_str()))
                .max_by_key(|(_, name)| name.len())
        })
        .map(|(id, _)| id)
}

#[cfg(test)]
fn retained_has_signal() -> bool {
    session()
        .ok()
        .and_then(|capture| capture.buffer.lock().ok().map(|buffer| buffer.has_signal()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{level_due, retained_has_signal, *};
    use crate::pcm_buffer::valid_rate;

    #[test]
    fn mono_samples_average_channels_and_stop_at_the_shortest() {
        let left = [0.5f32, -1.0, 0.25];
        let right = [0.5f32, 1.0];
        assert_eq!(mono_samples(&[&left, &right]), vec![0.5, 0.0]);
        assert!(mono_samples(&[]).is_empty());
        assert_eq!(mono_samples(&[&left]), left);
    }

    #[test]
    fn interleaved_stereo_averages_whole_frames_only() {
        assert_eq!(
            mono_interleaved(&[0.0, 1.0, 0.5, 0.5, 1.0], 2),
            vec![0.5, 0.5]
        );
        assert_eq!(mono_interleaved(&[0.25, -0.25], 1), vec![0.25, -0.25]);
    }

    #[test]
    fn device_choice_prefers_exact_then_longest_prefix() {
        let devices = vec![
            (1, "MacBook Pro Microphone".to_string()),
            (2, "USB Mic".to_string()),
            (3, "USB Mic Pro".to_string()),
        ];
        assert_eq!(choose_device("MacBook Pro Microphone", &devices), Some(&1));
        assert_eq!(choose_device("USB Mic Pro (0d8c:0014)", &devices), Some(&3));
        assert_eq!(choose_device("USB Mic", &devices), Some(&2));
        assert_eq!(choose_device("Unplugged headset", &devices), None);
    }

    #[test]
    fn windows_capture_errors_use_fixed_codes() {
        assert_eq!(
            classify_backend_error("Access is denied. (0x80070005)"),
            "microphone_denied"
        );
        assert_eq!(
            classify_backend_error("Element not found (0x80070490)"),
            "microphone_device_missing"
        );
        assert_eq!(
            classify_backend_error("The device is no longer available"),
            "microphone_unavailable"
        );
        assert_eq!(
            classify_backend_error("unspecified backend failure"),
            "microphone_start_failed"
        );
    }

    #[test]
    fn level_events_are_limited_to_twenty_per_second() {
        let start = Instant::now();
        assert!(level_due(None, start));
        assert!(!level_due(Some(start), start + Duration::from_millis(49)));
        assert!(level_due(Some(start), start + Duration::from_millis(50)));
    }

    #[test]
    fn session_owns_the_pcm_and_does_not_emit_samples() {
        abandon();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let channel = Channel::new(move |body| {
            sink.lock().unwrap().push(body);
            Ok(())
        });
        let heard = Arc::new(Mutex::new(Vec::new()));
        let meter = heard.clone();
        let meter: Meter = Box::new(move |rms| meter.lock().unwrap().push(rms));
        let capture = begin(channel, Some(meter)).expect("session opens");
        let busy = Channel::new(|_| Ok(()));
        assert_eq!(begin(busy, None).err().as_deref(), Some("microphone_busy"));
        capture.set_rate(valid_rate(48_000.0).unwrap()).unwrap();
        capture.push_samples(&[0.5, -0.5, 0.25, 0.25]);
        let live = take_live(false).unwrap();
        assert_eq!(live, vec![0, 0, 255, 31]);
        assert!(retained_has_signal());
        capture.push_samples(&[1.0]);
        let stopped = finish_stop().expect("stop closes the buffer");
        assert_eq!(stopped.callbacks, 2);
        assert_eq!(stopped.frame_count, 5);
        assert_eq!(stopped.sample_rate, 48_000.0);
        let before = capture_wav().unwrap();
        capture.push_samples(&[1.0, 1.0]);
        assert_eq!(capture_wav().unwrap(), before);
        assert!(before.starts_with(b"RIFF"));
        assert_eq!(
            finish_stop().err().as_deref(),
            Some("microphone_not_recording")
        );
        clear_native_capture().unwrap();
        assert_eq!(
            capture_wav().err().as_deref(),
            Some("microphone_not_recording")
        );
        assert!(take_live(true).unwrap().is_empty());
        let heard = heard.lock().unwrap();
        assert!(!heard.is_empty() && heard.iter().all(|rms| *rms > 0.0));
        let events = seen.lock().unwrap();
        assert!(events
            .iter()
            .all(|body| matches!(body, InvokeResponseBody::Json(_))));
        assert!(events.iter().any(
            |body| matches!(body, InvokeResponseBody::Json(json) if json.contains("\"level\""))
        ));
        assert!(events.iter().any(
            |body| matches!(body, InvokeResponseBody::Json(json) if json.contains("\"flushed\""))
        ));
    }
}
