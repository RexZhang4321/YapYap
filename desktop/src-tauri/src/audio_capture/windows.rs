//! WASAPI capture through cpal. The stream is created and dropped on one thread
//! so the COM objects stay there. Samples are appended to the shared buffer;
//! this module never sends PCM to the webview and never writes it to disk.
//!
//! cpal's Windows host is WASAPI shared mode: the mode desktop apps are expected
//! to use. It follows the system microphone privacy setting and does not take
//! the endpoint away from other programs. A direct IAudioClient binding would
//! repeat the format negotiation and lifetime handling cpal already covers.

use super::{classify_backend_error, mono_interleaved, NativeCaptureStarted, SharedCapture};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};

struct Running {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

pub(crate) fn start(
    device_name: Option<String>,
    session: Arc<SharedCapture>,
) -> Result<NativeCaptureStarted, String> {
    let (ready_tx, ready_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("yapyap-wasapi".into())
        .spawn(move || worker(device_name, session, ready_tx, stop_rx))
        .map_err(|_| "microphone_start_failed".to_string())?;
    let started = ready_rx
        .recv()
        .unwrap_or_else(|_| Err("microphone_start_failed".into()));
    match started {
        Ok(started) => {
            let mut running = RUNNING.lock().map_err(|_| "microphone_busy".to_string())?;
            *running = Some(Running {
                stop: stop_tx,
                thread,
            });
            Ok(started)
        }
        Err(error) => {
            let _ = stop_tx.send(());
            let _ = thread.join();
            Err(error)
        }
    }
}

pub(crate) fn stop() -> Result<(), String> {
    let running = RUNNING
        .lock()
        .map_err(|_| "microphone_busy".to_string())?
        .take()
        .ok_or("microphone_not_recording".to_string())?;
    let _ = running.stop.send(());
    running
        .thread
        .join()
        .map_err(|_| "microphone_stop_failed".to_string())
}

fn worker(
    device_name: Option<String>,
    session: Arc<SharedCapture>,
    ready: mpsc::Sender<Result<NativeCaptureStarted, String>>,
    stop: mpsc::Receiver<()>,
) {
    let opened = catch_unwind(AssertUnwindSafe(|| open_stream(device_name, &session)));
    match opened {
        Ok(Ok((stream, started))) => {
            let _ = ready.send(Ok(started));
            let _ = stop.recv();
            drop(stream);
        }
        Ok(Err(error)) => {
            let _ = ready.send(Err(error));
        }
        Err(_) => {
            let _ = ready.send(Err("microphone_start_failed".into()));
        }
    }
}

fn open_stream(
    device_name: Option<String>,
    session: &Arc<SharedCapture>,
) -> Result<(Stream, NativeCaptureStarted), String> {
    let host = cpal::host_from_id(cpal::HostId::Wasapi).map_err(|_| "microphone_unavailable")?;
    let (device, device_name) = select_device(&host, device_name)?;
    let supported = device
        .default_input_config()
        .map_err(|error| classify_backend_error(&error.to_string()).to_string())?;
    let sample_rate = supported.sample_rate().0;
    if !(8_000..=192_000).contains(&sample_rate) {
        return Err("microphone_unavailable".into());
    }
    let channels = supported.channels();
    if channels == 0 {
        return Err("microphone_unavailable".into());
    }
    session.set_rate(sample_rate)?;
    let started = NativeCaptureStarted {
        sample_rate: f64::from(sample_rate),
        channel_count: u32::from(channels),
        device_name,
    };
    let config = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, &config, session, channels)?,
        SampleFormat::I16 => build::<i16>(&device, &config, session, channels)?,
        SampleFormat::U16 => build::<u16>(&device, &config, session, channels)?,
        SampleFormat::I32 => build::<i32>(&device, &config, session, channels)?,
        SampleFormat::F64 => build::<f64>(&device, &config, session, channels)?,
        _ => return Err("microphone_start_failed".into()),
    };
    stream
        .play()
        .map_err(|error| classify_backend_error(&error.to_string()).to_string())?;
    Ok((stream, started))
}

pub(crate) fn microphones() -> (Option<String>, Vec<String>) {
    // cpal's COM objects belong to the thread that made them.
    thread::spawn(|| {
        let host = cpal::host_from_id(cpal::HostId::Wasapi).ok()?;
        let default = host
            .default_input_device()
            .and_then(|device| device.name().ok());
        let names = host
            .input_devices()
            .map(|devices| devices.filter_map(|device| device.name().ok()).collect())
            .unwrap_or_default();
        Some((default, names))
    })
    .join()
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn select_device(
    host: &cpal::Host,
    label: Option<String>,
) -> Result<(cpal::Device, String), String> {
    let Some(label) = label.filter(|label| !label.is_empty()) else {
        let device = host
            .default_input_device()
            .ok_or("microphone_unavailable")?;
        let name = device
            .name()
            .unwrap_or_else(|_| "System default microphone".into());
        return Ok((device, name));
    };
    let mut listed = Vec::new();
    for device in host
        .input_devices()
        .map_err(|_| "microphone_unavailable".to_string())?
    {
        if let Ok(name) = device.name() {
            listed.push((device, name));
        }
    }
    let names: Vec<(usize, String)> = listed
        .iter()
        .enumerate()
        .map(|(index, (_, name))| (index, name.clone()))
        .collect();
    let index = super::choose_device(&label, &names)
        .copied()
        .ok_or("microphone_device_missing")?;
    let (device, name) = listed.swap_remove(index);
    Ok((device, name))
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    session: &Arc<SharedCapture>,
    channels: u16,
) -> Result<Stream, String>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = usize::from(channels);
    let session = session.clone();
    let reported = Arc::new(AtomicBool::new(false));
    let on_error = {
        let session = session.clone();
        let reported = reported.clone();
        move |_error| {
            if reported.swap(true, Ordering::Relaxed) {
                return;
            }
            session.ended();
        }
    };
    device
        .build_input_stream(
            config,
            move |data: &[T], _| push_input(&session, data, channels),
            on_error,
            None,
        )
        .map_err(|error| classify_backend_error(&error.to_string()).to_string())
}

fn push_input<T>(session: &SharedCapture, data: &[T], channels: usize)
where
    T: Sample,
    f32: FromSample<T>,
{
    if data.is_empty() || channels == 0 {
        return;
    }
    let samples: Vec<f32> = data
        .iter()
        .copied()
        .map(|sample| sample.to_sample())
        .collect();
    session.push_samples(&mono_interleaved(&samples, channels));
}
