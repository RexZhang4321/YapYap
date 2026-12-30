//! Provisional STT only. Credentials and authenticated sockets remain native.
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, SystemTime};
use tauri::ipc::{Channel, InvokeBody, Request};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot, watch, Notify},
    time::{timeout, Instant},
};
use tokio_tungstenite::{
    tungstenite::{client::IntoClientRequest, protocol::WebSocketConfig, Error, Message},
    WebSocketStream,
};

const MAX_CHUNK: usize = 9_600; // 200 ms of 24 kHz mono PCM16.
const QUEUE_SIZE: usize = 32;
const MAX_EVENT: usize = 1024 * 1024;
const NETWORK_TIMEOUT: Duration = Duration::from_secs(10);
/// A configured socket is replaced well before any provider session limit.
const WARM_REFRESH: Duration = Duration::from_secs(10 * 60);
/// Client pings prove the idle socket still reaches the provider.
const WARM_PING: Duration = Duration::from_secs(10);
/// Wall-clock age after which a warm socket is not trusted (sleep, network change).
const WARM_STALE: Duration = Duration::from_secs(25);
const WARM_HANDOFF: Duration = Duration::from_millis(250);
const WARM_RETRY_MAX: Duration = Duration::from_secs(10 * 60);

type Socket = WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveEvent {
    stream_id: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    /// On `ready` only: whether a pre-warmed connection was used, and how long
    /// connecting plus session configuration took after the stream was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    warm: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup_ms: Option<u64>,
}

impl LiveEvent {
    fn status(id: &str, kind: &'static str) -> Self {
        Self {
            stream_id: id.into(),
            kind,
            item_id: None,
            text: None,
            code: None,
            warm: None,
            setup_ms: None,
        }
    }
}

enum Input {
    Audio(Vec<u8>),
    Finish,
}
struct Worker {
    id: String,
    sender: mpsc::Sender<Input>,
    cancel: watch::Sender<bool>,
    finishing: AtomicBool,
    finished: AtomicBool,
    done: Notify,
}

/// Enough for a new dictation to start while earlier ones finish.
const MAX_STREAMS: usize = 4;

#[derive(Default)]
pub struct LiveState(Mutex<Vec<Arc<Worker>>>);
impl LiveState {
    /// Adds a stream, unless too many are open or the id is taken.
    fn open(&self, worker: Arc<Worker>) -> Result<(), String> {
        let mut active = self
            .0
            .lock()
            .map_err(|_| "live_operation_failed".to_string())?;
        active.retain(|open| !open.finished.load(Ordering::Acquire));
        if active.len() >= MAX_STREAMS || active.iter().any(|open| open.id == worker.id) {
            return Err("live_busy".into());
        }
        active.push(worker);
        Ok(())
    }
}
impl Drop for LiveState {
    fn drop(&mut self) {
        if let Ok(active) = self.0.get_mut() {
            for worker in active {
                let _ = worker.cancel.send(true);
            }
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn worker(state: &LiveState, id: &str) -> Result<Arc<Worker>, String> {
    state
        .0
        .lock()
        .map_err(|_| "live_operation_failed".to_string())?
        .iter()
        .find(|w| w.id == id && !w.finished.load(Ordering::Acquire))
        .cloned()
        .ok_or_else(|| "live_stale_stream".into())
}

fn prepare_live_start(
    stream_id: String,
    state: &LiveState,
    snapshot_hints: impl FnOnce() -> crate::personalization::Hints,
) -> Result<
    (
        Arc<Worker>,
        mpsc::Receiver<Input>,
        watch::Receiver<bool>,
        crate::personalization::Hints,
    ),
    String,
> {
    if !valid_id(&stream_id) {
        return Err("live_stale_stream".into());
    }
    let (sender, receiver) = mpsc::channel(QUEUE_SIZE);
    let (cancel, cancelled) = watch::channel(false);
    let worker = Arc::new(Worker {
        id: stream_id,
        sender,
        cancel,
        finishing: AtomicBool::new(false),
        finished: AtomicBool::new(false),
        done: Notify::new(),
    });
    state.open(worker.clone())?;
    let hints = snapshot_hints();
    Ok((worker, receiver, cancelled, hints))
}

#[tauri::command]
pub fn start_live_stream(
    stream_id: String,
    events: Channel<LiveEvent>,
    state: tauri::State<'_, LiveState>,
) -> Result<(), String> {
    // Capture the active app's profile and hints synchronously before spawning
    // so this stream stays bound to the app it started in, even if another
    // dictation starts in a different app before this connection is ready.
    let (worker, receiver, mut cancelled, hints) = prepare_live_start(
        stream_id,
        &state,
        crate::personalization::refresh_profile_and_hints,
    )?;
    ACTIVE.fetch_add(1, Ordering::AcqRel);
    tauri::async_runtime::spawn(async move {
        let id = worker.id.clone();
        let emit = |event: LiveEvent| {
            events
                .send(event)
                .map_err(|_| "live_view_closed".to_string())
        };
        // Dropping the connect/send/receive future closes its owned socket and buffers.
        // Cancellation does not depend on queue capacity or provider responsiveness.
        tokio::select! {
            biased;
            _ = cancelled.changed() => {},
            result = async {
                let requested = Instant::now();
                let (socket, configured) = match take_warm().await {
                    Some((socket, warm_hints)) => (socket, Some(warm_hints)),
                    None => (OpenAiStreamingSTT.connect().await?, None),
                };
                let setup = Setup { warm: configured.is_some(), requested, hints, configured };
                stream(socket, receiver, &id, &emit, setup).await
            } => {
                if let Err(code) = result {
                    let mut event = LiveEvent::status(&id, "error"); event.code = Some(code);
                    let _ = emit(event);
                } else { let _ = emit(LiveEvent::status(&id, "closed")); }
            }
        }
        worker.finished.store(true, Ordering::Release);
        worker.done.notify_waiters();
        // Ready the next dictation's connection once this one is done.
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
        prewarm();
    });
    Ok(())
}

#[tauri::command]
pub fn append_live_audio(
    request: Request<'_>,
    state: tauri::State<'_, LiveState>,
) -> Result<(), String> {
    let id = request
        .headers()
        .get("x-live-stream")
        .and_then(|v| v.to_str().ok())
        .ok_or("live_stale_stream")?;
    let worker = worker(&state, id)?;
    if worker.finishing.load(Ordering::Acquire) {
        return Err("live_stale_stream".into());
    }
    let audio = match request.body() {
        InvokeBody::Raw(audio)
            if !audio.is_empty() && audio.len() <= MAX_CHUNK && audio.len() % 2 == 0 =>
        {
            audio
        }
        _ => return Err("live_audio_invalid".into()),
    };
    worker
        .sender
        .try_send(Input::Audio(audio.clone()))
        .map_err(|error| {
            match error {
                mpsc::error::TrySendError::Full(_) => "live_backlog",
                _ => "live_disconnected",
            }
            .into()
        })
}

#[tauri::command]
pub fn finish_live_stream(
    stream_id: String,
    state: tauri::State<'_, LiveState>,
) -> Result<(), String> {
    let worker = worker(&state, &stream_id)?;
    if worker.finishing.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    worker
        .sender
        .try_send(Input::Finish)
        .map_err(|_| "live_backlog".into())
}

#[tauri::command]
pub async fn cancel_live_stream(
    stream_id: String,
    state: tauri::State<'_, LiveState>,
) -> Result<(), String> {
    let worker = match worker(&state, &stream_id) {
        Ok(worker) => worker,
        Err(_) => return Ok(()),
    };
    let _ = worker.cancel.send(true);
    // Register before checking the flag, avoiding a lost completion notification.
    let done = worker.done.notified();
    tokio::pin!(done);
    done.as_mut().enable();
    if !worker.finished.load(Ordering::Acquire) {
        timeout(NETWORK_TIMEOUT, done)
            .await
            .map_err(|_| "live_timeout".to_string())?;
    }
    Ok(())
}

trait StreamingSTT {
    async fn connect(
        &self,
    ) -> Result<WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, String>;
}
struct OpenAiStreamingSTT;
impl StreamingSTT for OpenAiStreamingSTT {
    async fn connect(
        &self,
    ) -> Result<WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, String>
    {
        let request = tauri::async_runtime::spawn_blocking(|| {
            crate::credentials::with_api_key(|key| {
                let mut request = "wss://api.openai.com/v1/realtime?intent=transcription"
                    .into_client_request()
                    .map_err(|_| "live_operation_failed".to_string())?;
                let header = zeroize::Zeroizing::new(format!("Bearer {key}"));
                let mut value = header
                    .parse::<tokio_tungstenite::tungstenite::http::HeaderValue>()
                    .map_err(|_| "key_format".to_string())?;
                value.set_sensitive(true);
                request.headers_mut().insert("Authorization", value);
                Ok(request)
            })
        })
        .await
        .map_err(|_| "live_operation_failed".to_string())??;
        let mut config = WebSocketConfig::default();
        config.max_message_size = Some(MAX_EVENT);
        config.max_frame_size = Some(MAX_EVENT);
        // native-tls validates the hostname and certificate using the platform trust store.
        // This client does not follow redirects. Never render a handshake error.
        timeout(
            NETWORK_TIMEOUT,
            tokio_tungstenite::connect_async_with_config(request, Some(config), true),
        )
        .await
        .map_err(|_| "live_timeout".to_string())?
        .map(|(socket, _)| socket)
        .map_err(socket_error)
    }
}

fn socket_error(error: Error) -> String {
    match error {
        Error::Http(response) => match response.status().as_u16() {
            401 => "live_unauthorized",
            403 => "live_forbidden",
            404 => "live_model_unavailable",
            429 => "live_rate_limited",
            300..=399 => "live_redirect",
            500..=599 => "live_provider_unavailable",
            _ => "live_request_rejected",
        },
        Error::Tls(_) => "live_tls_failed",
        Error::Capacity(_) => "live_response_too_large",
        _ => "live_disconnected",
    }
    .into()
}

fn configuration() -> Message {
    configuration_with(&crate::personalization::hints())
}

fn configuration_with(hints: &crate::personalization::Hints) -> Message {
    configuration_for(hints, None)
}

/// Builds a `session.update` message for `hints`. When reconfiguring a
/// pre-warmed socket (`previous` is `Some`), fields that were previously set
/// and are now empty are explicitly cleared (`""` / `[]`), because OpenAI's
/// `session.update` keeps existing values for omitted fields.
fn configuration_for(
    hints: &crate::personalization::Hints,
    previous: Option<&crate::personalization::Hints>,
) -> Message {
    let mut transcription = json!({"model":crate::models::LIVE_STT,"delay":"low"});
    if let Some(prompt) = &hints.prompt {
        transcription["prompt"] = json!(prompt);
    } else if previous.is_some_and(|prev| prev.prompt.is_some()) {
        transcription["prompt"] = json!("");
    }
    if !hints.keywords.is_empty() {
        transcription["keywords"] = json!(hints.keywords);
    } else if previous.is_some_and(|prev| !prev.keywords.is_empty()) {
        transcription["keywords"] = json!([]);
    }
    Message::Text(
        json!({"type":"session.update","session":{"type":"transcription","audio":{"input":{
            "format":{"type":"audio/pcm","rate":24000},
            "transcription":transcription,"turn_detection":null
        }}}})
        .to_string()
        .into(),
    )
}

fn provider_event(value: &Value, id: &str) -> Result<Option<LiveEvent>, String> {
    let kind = match value["type"].as_str() {
        Some("session.updated" | "transcription_session.updated") => "ready",
        Some("conversation.item.input_audio_transcription.delta") => "delta",
        Some("conversation.item.input_audio_transcription.completed") => "completed",
        Some("error" | "conversation.item.input_audio_transcription.failed") => {
            // Classify only a small code allowlist; no provider message/body leaves Rust.
            return Err(match value["error"]["code"].as_str().unwrap_or("") {
                "invalid_api_key" => "live_unauthorized",
                "model_not_found" => "live_model_unavailable",
                "rate_limit_exceeded" | "insufficient_quota" => "live_rate_limited",
                _ => "live_request_rejected",
            }
            .into());
        }
        _ => return Ok(None),
    };
    let mut event = LiveEvent::status(id, kind);
    if kind != "ready" {
        let item = value["item_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .ok_or("live_response_invalid")?;
        let text = value[if kind == "delta" {
            "delta"
        } else {
            "transcript"
        }]
        .as_str()
        .ok_or("live_response_invalid")?;
        if text.len() > MAX_EVENT {
            return Err("live_response_too_large".into());
        }
        event.item_id = Some(item.into());
        event.text = Some(text.into());
    }
    Ok(Some(event))
}

struct Setup {
    warm: bool,
    requested: Instant,
    /// Snapshot of this dictation's hints captured when the stream started.
    hints: crate::personalization::Hints,
    /// The hints a pre-warmed socket was configured with. If different from
    /// `hints`, a new `session.update` is sent (clearing any removed fields).
    configured: Option<crate::personalization::Hints>,
}
impl Setup {
    fn ready(&self, id: &str) -> LiveEvent {
        let mut event = LiveEvent::status(id, "ready");
        event.warm = Some(self.warm);
        event.setup_ms = Some(self.requested.elapsed().as_millis() as u64);
        event
    }
}

/// Sends the session configuration and waits for the provider to acknowledge it.
/// Any other provider event before that is ignored; errors are classified as usual.
async fn configure<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
) -> Result<crate::personalization::Hints, String> {
    let hints = crate::personalization::hints();
    let config = configuration_with(&hints);
    timeout(NETWORK_TIMEOUT, async {
        socket.send(config).await.map_err(socket_error)?;
        loop {
            match socket
                .next()
                .await
                .ok_or("live_disconnected")?
                .map_err(socket_error)?
            {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text)
                        .map_err(|_| "live_response_invalid".to_string())?;
                    if provider_event(&value, "warm")?.is_some_and(|event| event.kind == "ready") {
                        return Ok(hints);
                    }
                }
                Message::Close(_) => return Err("live_disconnected".to_string()),
                Message::Binary(_) => return Err("live_response_invalid".to_string()),
                _ => {}
            }
        }
    })
    .await
    .map_err(|_| "live_timeout".to_string())?
}

#[derive(Debug, PartialEq)]
enum Kept {
    /// Handed to a dictation.
    Taken,
    /// Old enough to replace before the provider expires it.
    Refresh,
    /// Closed, failed, or no longer wanted.
    Dropped,
}

/// Holds an idle, configured socket: answers provider pings, pings the provider
/// to detect dead connections, and hands the socket over on request.
async fn keep_warm<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    mut requests: oneshot::Receiver<oneshot::Sender<WebSocketStream<S>>>,
    alive: Arc<Mutex<SystemTime>>,
    refresh: Duration,
    ping_every: Duration,
) -> Kept {
    let expires = Instant::now() + refresh;
    let mut ping = tokio::time::interval_at(Instant::now() + ping_every, ping_every);
    let mark_alive = || {
        if let Ok(mut at) = alive.lock() {
            *at = SystemTime::now();
        }
    };
    loop {
        tokio::select! {
            biased;
            request = &mut requests => {
                return match request {
                    Ok(reply) => {
                        if reply.send(socket).is_ok() { Kept::Taken } else { Kept::Dropped }
                    }
                    Err(_) => {
                        let _ = timeout(Duration::from_millis(500), socket.close(None)).await;
                        Kept::Dropped
                    }
                };
            }
            _ = tokio::time::sleep_until(expires) => {
                let _ = timeout(Duration::from_millis(500), socket.close(None)).await;
                return Kept::Refresh;
            }
            message = socket.next() => match message {
                Some(Ok(Message::Pong(_))) => mark_alive(),
                Some(Ok(Message::Ping(_))) => {
                    mark_alive();
                    if !matches!(timeout(NETWORK_TIMEOUT, socket.flush()).await, Ok(Ok(()))) {
                        return Kept::Refresh;
                    }
                }
                Some(Ok(Message::Text(_))) => mark_alive(),
                // Provider closed or the network failed: reconnect later.
                _ => return Kept::Refresh,
            },
            _ = ping.tick() => {
                if !matches!(timeout(NETWORK_TIMEOUT, socket.send(Message::Ping(Default::default()))).await, Ok(Ok(()))) {
                    return Kept::Refresh;
                }
            }
        }
    }
}

struct Warm {
    epoch: u64,
    hints: crate::personalization::Hints,
    take: oneshot::Sender<oneshot::Sender<Socket>>,
    alive: Arc<Mutex<SystemTime>>,
}

/// The single pre-warmed connection. No audio is ever sent on it until a
/// dictation takes it, so an idle socket carries no transcription usage.
static WARM: Mutex<Option<Warm>> = Mutex::new(None);
/// Whether the UI wants live transcription ready (key saved, live preview in use).
static WANTED: AtomicBool = AtomicBool::new(false);
/// A connect is in flight; prevents duplicate warm sockets.
static WARMING: AtomicBool = AtomicBool::new(false);
/// Bumped when the key changes, so a socket opened with an old key is discarded.
static EPOCH: AtomicU64 = AtomicU64::new(0);
static FAILURES: AtomicU64 = AtomicU64::new(0);
/// The user has used the keyboard or mouse recently (see `watch_user_activity`).
static USER_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Dictations in progress; the next connection is opened only after they end.
static ACTIVE: AtomicU64 = AtomicU64::new(0);

const ACTIVITY_POLL: Duration = Duration::from_secs(1);
/// A connection stays ready until the user has been idle this long.
const ACTIVE_WINDOW: Duration = Duration::from_secs(3 * 60);

fn keep_ready(idle: Option<Duration>) -> bool {
    idle.is_some_and(|idle| idle < ACTIVE_WINDOW)
}

/// Keeps a connection ready only while the user is at the computer: any
/// keyboard or mouse input in the last `ACTIVE_WINDOW`, in any app. Once they
/// have been idle that long, the connection is closed. Polls only a last-input
/// timestamp, and only while live transcription is wanted.
pub(crate) fn watch_user_activity() {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(ACTIVITY_POLL).await;
            if !WANTED.load(Ordering::Acquire) {
                USER_ACTIVE.store(false, Ordering::Release);
                continue;
            }
            let ready = keep_ready(crate::user_activity::idle_for());
            USER_ACTIVE.store(ready, Ordering::Release);
            if ready {
                prewarm();
            } else {
                discard_warm();
            }
        }
    });
}

fn fresh(alive: SystemTime, now: SystemTime) -> bool {
    now.duration_since(alive).is_ok_and(|age| age <= WARM_STALE)
}

fn discard_warm() {
    // Dropping the request sender makes the keeper close its socket.
    if let Ok(mut slot) = WARM.lock() {
        slot.take();
    }
}

fn warm_available() -> bool {
    WARM.lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|warm| !warm.take.is_closed()))
        .unwrap_or(false)
}

async fn take_warm() -> Option<(Socket, crate::personalization::Hints)> {
    let warm = WARM.lock().ok()?.take()?;
    if warm.epoch != EPOCH.load(Ordering::Acquire) {
        return None;
    }
    let alive = *warm.alive.lock().ok()?;
    if !fresh(alive, SystemTime::now()) {
        return None;
    }
    let (reply, socket) = oneshot::channel();
    warm.take.send(reply).ok()?;
    let socket = timeout(WARM_HANDOFF, socket).await.ok()?.ok()?;
    Some((socket, warm.hints))
}

/// Permanent failures stop retrying until the key or preference changes.
fn retryable(code: &str) -> bool {
    !(code.starts_with("key_")
        || code.starts_with("credential")
        || matches!(
            code,
            "live_unauthorized"
                | "live_forbidden"
                | "live_model_unavailable"
                | "live_request_rejected"
                | "live_tls_failed"
        ))
}

/// Opens and configures a connection in the background, unless one is ready,
/// one is being opened, or live transcription is not wanted.
fn prewarm() {
    if !WANTED.load(Ordering::Acquire)
        || !USER_ACTIVE.load(Ordering::Acquire)
        || ACTIVE.load(Ordering::Acquire) > 0
        || warm_available()
        || WARMING.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    tauri::async_runtime::spawn(async move {
        let connected = async {
            let mut socket = OpenAiStreamingSTT.connect().await?;
            let hints = configure(&mut socket).await?;
            Ok::<_, String>((socket, hints))
        }
        .await;
        let (socket, hints) = match connected {
            Ok(connected) => connected,
            Err(code) => {
                WARMING.store(false, Ordering::Release);
                if EPOCH.load(Ordering::Acquire) != epoch {
                    // The key changed while connecting; start over with the new one.
                    prewarm();
                } else if retryable(&code) {
                    let failures = FAILURES.fetch_add(1, Ordering::AcqRel).min(5) as u32;
                    let delay = (Duration::from_secs(15) * 2u32.pow(failures)).min(WARM_RETRY_MAX);
                    tokio::time::sleep(delay).await;
                    if EPOCH.load(Ordering::Acquire) == epoch {
                        prewarm();
                    }
                }
                return;
            }
        };
        FAILURES.store(0, Ordering::Release);
        let (take, requests) = oneshot::channel();
        let alive = Arc::new(Mutex::new(SystemTime::now()));
        {
            let Ok(mut slot) = WARM.lock() else {
                WARMING.store(false, Ordering::Release);
                return;
            };
            if EPOCH.load(Ordering::Acquire) != epoch || !WANTED.load(Ordering::Acquire) {
                WARMING.store(false, Ordering::Release);
                drop(slot);
                prewarm();
                return;
            }
            *slot = Some(Warm {
                epoch,
                hints,
                take,
                alive: alive.clone(),
            });
            WARMING.store(false, Ordering::Release);
        }
        if keep_warm(socket, requests, alive, WARM_REFRESH, WARM_PING).await == Kept::Refresh {
            prewarm();
        }
    });
}

/// The UI reports whether a live connection should be kept ready: a key is
/// saved and live transcription is in use. Turning it off closes the socket.
#[tauri::command]
pub fn prewarm_live_stream(enabled: bool) {
    WANTED.store(enabled, Ordering::Release);
    if enabled {
        prewarm();
    } else {
        discard_warm();
    }
}

/// Called after the saved key changes: a socket authenticated with the old key
/// is closed, and a new one is opened if still wanted.
pub(crate) fn key_changed() {
    EPOCH.fetch_add(1, Ordering::AcqRel);
    FAILURES.store(0, Ordering::Release);
    discard_warm();
    prewarm();
}

async fn stream<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    mut audio: mpsc::Receiver<Input>,
    id: &str,
    emit: &impl Fn(LiveEvent) -> Result<(), String>,
    setup: Setup,
) -> Result<(), String> {
    // A pre-warmed socket has already been configured and acknowledged, unless
    // this dictation's snapshotted hints differ from what it was warmed with.
    let mut ready = setup.configured.as_ref() == Some(&setup.hints);
    if ready {
        emit(setup.ready(id))?;
    } else {
        let config = configuration_for(&setup.hints, setup.configured.as_ref());
        timeout(NETWORK_TIMEOUT, socket.send(config))
            .await
            .map_err(|_| "live_timeout".to_string())?
            .map_err(socket_error)?;
    }
    let mut finishing = false;
    let mut bytes_sent = 0;
    let mut deadline = Instant::now() + NETWORK_TIMEOUT;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline), if !ready || finishing => return Err("live_timeout".into()),
            message = socket.next() => {
                let message = message.ok_or("live_disconnected")?.map_err(socket_error)?;
                match message {
                    Message::Text(text) => {
                        let value: Value = serde_json::from_str(&text).map_err(|_| "live_response_invalid".to_string())?;
                        if let Some(mut event) = provider_event(&value, id)? {
                            if event.kind == "ready" {
                                if ready { continue; }
                                ready = true;
                                event = setup.ready(id);
                            }
                            let completed = event.kind == "completed";
                            emit(event)?;
                            if finishing && completed {
                                let _ = timeout(Duration::from_millis(500), socket.close(None)).await;
                                return Ok(());
                            }
                        }
                    }
                    Message::Close(_) => return Err("live_disconnected".into()),
                    Message::Ping(_) => { timeout(NETWORK_TIMEOUT, socket.flush()).await.map_err(|_| "live_timeout".to_string())?.map_err(socket_error)?; }
                    Message::Binary(_) => return Err("live_response_invalid".into()),
                    _ => {}
                }
            }
            input = audio.recv(), if ready && !finishing => {
                let message = match input {
                    Some(Input::Audio(bytes)) => {
                        bytes_sent += bytes.len();
                        Message::Text(json!({"type":"input_audio_buffer.append","audio":STANDARD.encode(bytes)}).to_string().into())
                    }
                    Some(Input::Finish) => {
                        if bytes_sent < 4_800 { let _ = timeout(Duration::from_millis(500), socket.close(None)).await; return Ok(()); }
                        finishing = true; deadline = Instant::now() + NETWORK_TIMEOUT;
                        Message::Text(json!({"type":"input_audio_buffer.commit"}).to_string().into())
                    }
                    None => return Ok(()),
                };
                timeout(NETWORK_TIMEOUT, socket.send(message)).await.map_err(|_| "live_timeout".to_string())?.map_err(socket_error)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configuration_preserves_requested_model_and_disables_server_vad() {
        let value: Value = serde_json::from_str(configuration().to_text().unwrap()).unwrap();
        assert_eq!(
            value["session"]["audio"]["input"]["transcription"]["model"],
            crate::models::LIVE_STT
        );
        assert_eq!(value["session"]["audio"]["input"]["format"]["rate"], 24_000);
        assert!(value["session"]["audio"]["input"]["turn_detection"].is_null());
    }
    #[tokio::test]
    async fn start_snapshots_app_profile_even_if_another_dictation_starts_before_connect() {
        let state = LiveState::default();
        let mut store = crate::personalization::Store::for_test(
            crate::personalization::Personalization::default(),
            Some("code"),
        );

        // Dictation A starts in Slack (chat), refreshing the store from "code".
        let (_worker_a, receiver_a, _cancel_a, hints_a) =
            prepare_live_start("stream-a".into(), &state, || {
                store.refresh_profile(|| Some("slack.exe".into()));
                store.hints()
            })
            .unwrap();

        // Before A connects, dictation B starts in T3 Code (assistant).
        let (_worker_b, receiver_b, _cancel_b, hints_b) =
            prepare_live_start("stream-b".into(), &state, || {
                store.refresh_profile(|| Some("t3 code (beta).exe".into()));
                store.hints()
            })
            .unwrap();

        // A connects after B already overwrote the store, yet A still sends chat.
        let (client_a, mut server_a) = sockets().await;
        let task_a = tokio::spawn(async move {
            stream(
                client_a,
                receiver_a,
                "stream-a",
                &|_| Ok(()),
                Setup {
                    warm: false,
                    requested: Instant::now(),
                    hints: hints_a,
                    configured: None,
                },
            )
            .await
        });
        let sent_a: Value =
            serde_json::from_str(server_a.next().await.unwrap().unwrap().to_text().unwrap())
                .unwrap();
        let ta = &sent_a["session"]["audio"]["input"]["transcription"];
        assert_eq!(ta["prompt"], "A short, casual chat message.");
        assert!(ta.get("keywords").is_none());
        let _ = server_a.close(None).await;
        let _ = task_a.await;

        let (client_b, mut server_b) = sockets().await;
        let task_b = tokio::spawn(async move {
            stream(
                client_b,
                receiver_b,
                "stream-b",
                &|_| Ok(()),
                Setup {
                    warm: false,
                    requested: Instant::now(),
                    hints: hints_b,
                    configured: None,
                },
            )
            .await
        });
        let sent_b: Value =
            serde_json::from_str(server_b.next().await.unwrap().unwrap().to_text().unwrap())
                .unwrap();
        let tb = &sent_b["session"]["audio"]["input"]["transcription"];
        assert!(tb["prompt"].as_str().unwrap().contains("AI assistant"));
        assert!(tb["keywords"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "TypeScript"));
        let _ = server_b.close(None).await;
        let _ = task_b.await;

        // Invalid stream ids and duplicate ids must not clobber the active profile.
        let mut touched = false;
        assert_eq!(
            prepare_live_start("bad id!".into(), &state, || {
                touched = true;
                Default::default()
            })
            .err()
            .as_deref(),
            Some("live_stale_stream")
        );
        assert_eq!(
            prepare_live_start("stream-a".into(), &state, || {
                touched = true;
                Default::default()
            })
            .err()
            .as_deref(),
            Some("live_busy")
        );
        assert!(!touched);
    }

    #[test]
    fn configuration_sends_personal_hints_only_when_present() {
        let empty: Value =
            serde_json::from_str(configuration_with(&Default::default()).to_text().unwrap())
                .unwrap();
        let t = &empty["session"]["audio"]["input"]["transcription"];
        assert!(t.get("prompt").is_none() && t.get("keywords").is_none());
        let hints = crate::personalization::Hints {
            prompt: Some("A short, casual chat message.".into()),
            keywords: vec!["YapYap".into(), "Tauri".into()],
        };
        let value: Value =
            serde_json::from_str(configuration_with(&hints).to_text().unwrap()).unwrap();
        let t = &value["session"]["audio"]["input"]["transcription"];
        assert_eq!(t["prompt"], "A short, casual chat message.");
        assert_eq!(t["keywords"], json!(["YapYap", "Tauri"]));
    }
    #[test]
    fn transcript_events_preserve_unicode_and_redact_failure_messages() {
        let event = provider_event(&json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"item_1","delta":"你好 🦆 src/main.ts"}), "s1").unwrap().unwrap();
        assert_eq!(event.text.unwrap(), "你好 🦆 src/main.ts");
        assert_eq!(
            provider_event(
                &json!({"type":"error","error":{"code":"unknown","message":"private fixture"}}),
                "s1"
            )
            .err()
            .unwrap(),
            "live_request_rejected"
        );
        assert!(provider_event(&json!({"type":"conversation.item.input_audio_transcription.delta","delta":"missing id"}), "s1").is_err());
    }

    fn cold() -> Setup {
        Setup {
            warm: false,
            requested: Instant::now(),
            hints: crate::personalization::hints(),
            configured: None,
        }
    }

    #[tokio::test]
    async fn configure_waits_for_acknowledgement_and_ignores_other_events() {
        let (mut client, mut server) = sockets().await;
        let task = tokio::spawn(async move { configure(&mut client).await.map(|_| client) });
        assert_eq!(server.next().await.unwrap().unwrap(), configuration());
        server
            .send(Message::Text(
                json!({"type":"session.created"}).to_string().into(),
            ))
            .await
            .unwrap();
        server
            .send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))
            .await
            .unwrap();
        assert!(task.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn warm_stream_is_ready_at_once_and_sends_audio_without_reconfiguring() {
        let (client, mut server) = sockets().await;
        let (sender, receiver) = mpsc::channel(QUEUE_SIZE);
        let observed = Arc::new(Mutex::new(Vec::new()));
        let events = observed.clone();
        let setup = Setup {
            warm: true,
            requested: Instant::now(),
            hints: crate::personalization::hints(),
            configured: Some(crate::personalization::hints()),
        };
        let task = tokio::spawn(async move {
            stream(
                client,
                receiver,
                "fixture",
                &|event| {
                    events.lock().unwrap().push(event);
                    Ok(())
                },
                setup,
            )
            .await
        });
        sender.send(Input::Audio(vec![7; 4_800])).await.unwrap();
        // The first frame the provider sees is audio, not session.update.
        let first: Value =
            serde_json::from_str(server.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(first["type"], "input_audio_buffer.append");
        {
            let events = observed.lock().unwrap();
            assert_eq!(events[0].kind, "ready");
            assert_eq!(events[0].warm, Some(true));
            assert!(events[0].setup_ms.is_some());
        }
        drop(sender);
        assert!(task.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn warm_socket_with_outdated_configuration_is_reconfigured_before_audio() {
        let (client, mut server) = sockets().await;
        let (sender, receiver) = mpsc::channel(QUEUE_SIZE);
        let coding_hints = crate::personalization::Hints {
            prompt: Some("Dictation into a code editor.".into()),
            keywords: vec!["TypeScript".into(), "JSON".into()],
        };
        let general_hints = crate::personalization::Hints::default();
        let setup = Setup {
            warm: true,
            requested: Instant::now(),
            hints: general_hints.clone(),
            configured: Some(coding_hints.clone()),
        };
        let task =
            tokio::spawn(
                async move { stream(client, receiver, "fixture", &|_| Ok(()), setup).await },
            );
        sender.send(Input::Audio(vec![7; 4_800])).await.unwrap();
        let sent = server.next().await.unwrap().unwrap();
        assert_eq!(sent, configuration_for(&general_hints, Some(&coding_hints)));
        // Omitting prompt/keywords would keep the old values at OpenAI, so
        // switching from a coding app to a general app must clear them explicitly.
        let update: Value = serde_json::from_str(sent.to_text().unwrap()).unwrap();
        let t = &update["session"]["audio"]["input"]["transcription"];
        assert_eq!(t["prompt"], "");
        assert_eq!(t["keywords"], json!([]));
        server
            .send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))
            .await
            .unwrap();
        let append: Value =
            serde_json::from_str(server.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(append["type"], "input_audio_buffer.append");
        drop(sender);
        assert!(task.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn keeper_answers_pings_and_hands_over_the_same_socket() {
        let (client, mut server) = sockets().await;
        let (take, requests) = oneshot::channel();
        let alive = Arc::new(Mutex::new(SystemTime::UNIX_EPOCH));
        let keeper = tokio::spawn(keep_warm(
            client,
            requests,
            alive.clone(),
            Duration::from_secs(60),
            Duration::from_millis(20),
        ));
        // The keeper pings the provider; the provider's pong marks it alive.
        assert!(matches!(
            server.next().await.unwrap().unwrap(),
            Message::Ping(_)
        ));
        server
            .send(Message::Ping(b"p".to_vec().into()))
            .await
            .unwrap();
        assert!(matches!(
            server.next().await.unwrap().unwrap(),
            Message::Pong(_) | Message::Ping(_)
        ));
        timeout(Duration::from_secs(1), async {
            while *alive.lock().unwrap() == SystemTime::UNIX_EPOCH {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let (reply, handed) = oneshot::channel();
        take.send(reply).unwrap();
        let mut socket = handed.await.unwrap();
        assert_eq!(keeper.await.unwrap(), Kept::Taken);
        socket
            .send(Message::Text("after handoff".into()))
            .await
            .unwrap();
        loop {
            if let Message::Text(text) = server.next().await.unwrap().unwrap() {
                assert_eq!(text.as_str(), "after handoff");
                break;
            }
        }
    }

    #[tokio::test]
    async fn keeper_refreshes_on_expiry_or_provider_close_and_drops_when_unwanted() {
        let (client, _server) = sockets().await;
        let (_take, requests) = oneshot::channel();
        let alive = Arc::new(Mutex::new(SystemTime::now()));
        assert_eq!(
            keep_warm(
                client,
                requests,
                alive.clone(),
                Duration::from_millis(30),
                Duration::from_secs(60)
            )
            .await,
            Kept::Refresh
        );
        let (client, mut server) = sockets().await;
        let (_take, requests) = oneshot::channel();
        let keeper = tokio::spawn(keep_warm(
            client,
            requests,
            alive.clone(),
            Duration::from_secs(60),
            Duration::from_secs(60),
        ));
        server.close(None).await.unwrap();
        assert_eq!(keeper.await.unwrap(), Kept::Refresh);
        let (client, _server) = sockets().await;
        let (take, requests) = oneshot::channel();
        drop(take);
        assert_eq!(
            keep_warm(
                client,
                requests,
                alive,
                Duration::from_secs(60),
                Duration::from_secs(60)
            )
            .await,
            Kept::Dropped
        );
    }

    #[test]
    fn connection_stays_ready_only_while_the_user_is_active() {
        assert!(keep_ready(Some(Duration::from_secs(5))));
        assert!(keep_ready(Some(ACTIVE_WINDOW - Duration::from_secs(1))));
        assert!(!keep_ready(Some(ACTIVE_WINDOW)));
        assert!(!keep_ready(None));
    }

    #[test]
    fn warm_sockets_are_trusted_only_shortly_after_the_provider_answered() {
        let now = SystemTime::now();
        assert!(fresh(now - Duration::from_secs(5), now));
        assert!(!fresh(now - Duration::from_secs(60), now));
        assert!(retryable("live_disconnected") && retryable("live_timeout"));
        assert!(!retryable("live_unauthorized") && !retryable("key_missing"));
    }

    async fn sockets() -> (
        WebSocketStream<tokio::io::DuplexStream>,
        WebSocketStream<tokio::io::DuplexStream>,
    ) {
        let (client, server) = tokio::io::duplex(65_536);
        tokio::join!(
            WebSocketStream::from_raw_socket(
                client,
                tokio_tungstenite::tungstenite::protocol::Role::Client,
                None
            ),
            WebSocketStream::from_raw_socket(
                server,
                tokio_tungstenite::tungstenite::protocol::Role::Server,
                None
            )
        )
    }

    #[tokio::test]
    async fn streams_audio_and_deltas_before_commit_then_reconciles_completion() {
        let (client, mut server) = sockets().await;
        let (sender, receiver) = mpsc::channel(QUEUE_SIZE);
        let observed = Arc::new(Mutex::new(Vec::new()));
        let events = observed.clone();
        let task = tokio::spawn(async move {
            stream(
                client,
                receiver,
                "fixture",
                &|event| {
                    events.lock().unwrap().push(event);
                    Ok(())
                },
                cold(),
            )
            .await
        });
        let config = server.next().await.unwrap().unwrap();
        assert_eq!(config, configuration());
        // Input queues until the provider acknowledges its configuration.
        sender.send(Input::Audio(vec![42; 4_800])).await.unwrap();
        server
            .send(Message::Text(
                json!({"type":"session.updated"}).to_string().into(),
            ))
            .await
            .unwrap();
        let append: Value =
            serde_json::from_str(server.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(append["type"], "input_audio_buffer.append");
        assert_eq!(
            STANDARD.decode(append["audio"].as_str().unwrap()).unwrap(),
            vec![42; 4_800]
        );
        server.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.delta","item_id":"one","delta":"Hello"}).to_string().into())).await.unwrap();
        timeout(Duration::from_secs(1), async {
            while !observed
                .lock()
                .unwrap()
                .iter()
                .any(|event: &LiveEvent| event.kind == "delta")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        sender.send(Input::Finish).await.unwrap();
        let commit: Value =
            serde_json::from_str(server.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(commit["type"], "input_audio_buffer.commit");
        server.send(Message::Text(json!({"type":"conversation.item.input_audio_transcription.completed","item_id":"one","transcript":"Hello!"}).to_string().into())).await.unwrap();
        let _ = server.next().await;
        let _ = server.close(None).await;
        assert!(task.await.unwrap().is_ok());
        let events = observed.lock().unwrap();
        assert_eq!(
            events.iter().map(|e| e.kind).collect::<Vec<_>>(),
            ["ready", "delta", "completed"]
        );
        assert_eq!(events.last().unwrap().text.as_deref(), Some("Hello!"));
    }

    #[tokio::test]
    async fn native_queue_is_bounded_and_stale_stream_ids_are_rejected() {
        let (sender, _receiver) = mpsc::channel(QUEUE_SIZE);
        let (cancel, _cancelled) = watch::channel(false);
        let worker = Arc::new(Worker {
            id: "current".into(),
            sender,
            cancel,
            finishing: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            done: Notify::new(),
        });
        let state = LiveState::default();
        state.open(worker.clone()).unwrap();
        assert!(super::worker(&state, "previous").is_err());
        for _ in 0..QUEUE_SIZE {
            worker
                .sender
                .try_send(Input::Audio(vec![0; MAX_CHUNK]))
                .unwrap();
        }
        assert!(matches!(
            worker.sender.try_send(Input::Finish),
            Err(mpsc::error::TrySendError::Full(_))
        ));
        worker.finished.store(true, Ordering::Release);
        assert!(super::worker(&state, "current").is_err());
    }

    #[tokio::test]
    async fn a_new_dictation_streams_while_earlier_ones_finish() {
        let open = |id: &str| {
            let (sender, _) = mpsc::channel(1);
            let (cancel, _) = watch::channel(false);
            Arc::new(Worker {
                id: id.into(),
                sender,
                cancel,
                finishing: AtomicBool::new(false),
                finished: AtomicBool::new(false),
                done: Notify::new(),
            })
        };
        let state = LiveState::default();
        for id in 0..MAX_STREAMS {
            state.open(open(&id.to_string())).unwrap();
        }
        assert_eq!(super::worker(&state, "0").unwrap().id, "0");
        assert_eq!(super::worker(&state, "3").unwrap().id, "3");
        assert_eq!(state.open(open("5")).unwrap_err(), "live_busy");
        super::worker(&state, "0")
            .unwrap()
            .finished
            .store(true, Ordering::Release);
        // An id still in use can't be taken; a finished one makes room.
        assert_eq!(state.open(open("3")).unwrap_err(), "live_busy");
        state.open(open("5")).unwrap();
        assert!(super::worker(&state, "0").is_err());
        assert_eq!(super::worker(&state, "5").unwrap().id, "5");
    }

    #[tokio::test]
    async fn cancellation_drops_socket_and_queued_audio_while_waiting_for_configuration() {
        let (client, mut server) = sockets().await;
        let (sender, receiver) = mpsc::channel(QUEUE_SIZE);
        let (cancel, mut cancelled) = watch::channel(false);
        sender.send(Input::Audio(vec![0; MAX_CHUNK])).await.unwrap();
        let task = tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = cancelled.changed() => {},
                _ = stream(client, receiver, "fixture", &|_| Ok(()), cold()) => panic!("provider should still be waiting"),
            }
        });
        let _ = server.next().await;
        cancel.send(true).unwrap();
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(sender.is_closed());
        assert!(server.next().await.unwrap().is_err());
    }

    #[tokio::test]
    async fn closed_socket_returns_only_a_fixed_error() {
        let (client, mut server) = sockets().await;
        let (_sender, receiver) = mpsc::channel(QUEUE_SIZE);
        let task =
            tokio::spawn(
                async move { stream(client, receiver, "fixture", &|_| Ok(()), cold()).await },
            );
        let _ = server.next().await;
        server.close(None).await.unwrap();
        assert_eq!(task.await.unwrap().unwrap_err(), "live_disconnected");
    }

    /// Prints where live startup time goes, cold versus pre-warmed. Sends no audio.
    /// `cargo test --lib live_startup_latency_probe -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "Real OpenAI connections with the saved key; no microphone/audio upload"]
    async fn live_startup_latency_probe() {
        let ms = |since: std::time::Instant| since.elapsed().as_secs_f64() * 1000.0;
        for round in 1..=5 {
            let start = std::time::Instant::now();
            crate::credentials::with_api_key(|_| Ok(())).expect("saved key");
            let key_ms = ms(start);
            let start = std::time::Instant::now();
            let mut socket = OpenAiStreamingSTT.connect().await.expect("connect");
            let connect_ms = ms(start);
            let start = std::time::Instant::now();
            configure(&mut socket).await.expect("configure");
            let configure_ms = ms(start);
            // Pre-warmed path: the same socket handed over from an idle keeper.
            let (take, requests) = oneshot::channel();
            let alive = Arc::new(Mutex::new(SystemTime::now()));
            let keeper = tokio::spawn(keep_warm(socket, requests, alive, WARM_REFRESH, WARM_PING));
            tokio::time::sleep(Duration::from_millis(300)).await;
            let start = std::time::Instant::now();
            let (reply, handed) = oneshot::channel();
            take.send(reply).ok().unwrap();
            let mut socket = handed.await.unwrap();
            let warm_ms = ms(start);
            assert_eq!(keeper.await.unwrap(), Kept::Taken);
            println!(
                "round {round}: cold = {:.0} ms (key read {key_ms:.1}, connect+TLS+upgrade {connect_ms:.0}, session config {configure_ms:.0}); warm handoff = {warm_ms:.2} ms",
                key_ms + connect_ms + configure_ms
            );
            let _ = timeout(Duration::from_millis(500), socket.close(None)).await;
        }
    }

    #[tokio::test]
    #[ignore = "Real OpenAI connection with the saved key; no microphone/audio upload"]
    async fn saved_key_live_configuration_probe() {
        let mut socket = OpenAiStreamingSTT
            .connect()
            .await
            .expect("fixed live connection error");
        socket
            .send(configuration())
            .await
            .map_err(socket_error)
            .unwrap();
        timeout(NETWORK_TIMEOUT, async {
            loop {
                let message = socket
                    .next()
                    .await
                    .ok_or("live_disconnected")?
                    .map_err(socket_error)?;
                if let Message::Text(text) = message {
                    let value: Value = serde_json::from_str(&text)
                        .map_err(|_| "live_response_invalid".to_string())?;
                    if let Some(event) = provider_event(&value, "probe")? {
                        if event.kind == "ready" {
                            return Ok::<_, String>(());
                        }
                    }
                }
            }
        })
        .await
        .expect("live_timeout")
        .expect("fixed configuration error");
        let _ = timeout(Duration::from_millis(500), socket.close(None)).await;
    }
}
