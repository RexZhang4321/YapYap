//! Opt-in real-API probe for PR #34 on-screen words (HAN-69).
//!
//! Safety invariants:
//! - Reads the saved OpenAI key only via `crate::credentials::with_api_key` /
//!   `streaming::OpenAiStreamingSTT`. Never logs keys, headers, or provider error messages.
//! - Uses only synthetic made-up sentences from `desktop/scripts/fixtures/screen-words-probe-samples.json`.
//! - Never prints transcripts to stdout/stderr; transcripts of made-up sentences are written
//!   only to JSON result files outside the repo (under the system temp directory).
//! - Enforces a hard $0.45 USD spending cap persisted in a temp-dir JSONL ledger across all runs.

use crate::personalization::{Hints, Personalization, Store, StreamContext};
use crate::screen_words::{valid_screen_word, ScreenWordsPayload, MAX_SCREEN_WORDS};
use crate::streaming::{
    self, configure, stream_with_screen_words, Input, LiveEvent, OpenAiStreamingSTT,
    ScreenWordsUpdate, Setup, StreamKind, StreamingSTT, MAX_CHUNK, NETWORK_TIMEOUT, QUEUE_SIZE,
};
use crate::transcription;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

const FIXTURE_JSON: &str = include_str!("../../scripts/fixtures/screen-words-probe-samples.json");
const SAMPLE_RATE_HZ: u32 = 24_000;
const BYTES_PER_SEC: usize = SAMPLE_RATE_HZ as usize * 2;
const HARD_CAP_USD: f64 = 0.45;

// Published OpenAI prices (USD) — conservative estimates when usage is unavailable.
const PRICE_LIVE_PER_MIN: f64 = 0.017;
const PRICE_TRANSCRIBE_PER_MIN: f64 = 0.0045;
const PRICE_RT_MINI_TEXT_IN_PER_M: f64 = 0.60;
const PRICE_RT_MINI_TEXT_OUT_PER_M: f64 = 2.40;
const PRICE_RT_MINI_AUDIO_IN_PER_M: f64 = 10.0;
const PRICE_RT_FULL_TEXT_IN_PER_M: f64 = 4.0;
const PRICE_RT_FULL_TEXT_OUT_PER_M: f64 = 24.0;
const PRICE_RT_FULL_AUDIO_IN_PER_M: f64 = 32.0;
const PRICE_TTS_TEXT_IN_PER_M: f64 = 0.60;
const PRICE_TTS_AUDIO_OUT_PER_M: f64 = 12.0;

const MODEL_TTS: &str = "gpt-4o-mini-tts";
const TTS_VOICE: &str = "marin";
const TTS_INSTRUCTIONS: &str =
    "Speak naturally at a normal conversational pace, like someone dictating text into an app.";

// ---- Fixture & Hint Construction -----------------------------------------

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ProbeFixture {
    version: u32,
    description: String,
    distractors: Vec<String>,
    samples: Vec<ProbeSample>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ProbeSample {
    id: String,
    kind: String,
    spoken: String,
    intended: String,
    expected_words: Vec<String>,
    forbidden_hints: Vec<String>,
}

fn load_fixture() -> Result<ProbeFixture, String> {
    serde_json::from_str(FIXTURE_JSON).map_err(|_| "fixture_parse_failed".to_string())
}

/// Builds a 40-word hint list containing the sample's target/forbidden words
/// placed at varied positions among believable distractors.
fn build_hint_list(fixture: &ProbeFixture, sample: &ProbeSample, sample_idx: usize) -> Vec<String> {
    let focal: &[String] = if sample.kind == "control" {
        &sample.forbidden_hints
    } else {
        &sample.expected_words
    };
    let focal_lower: HashSet<String> = focal.iter().map(|w| w.to_lowercase()).collect();
    let intended_lower: HashSet<String> =
        normalize_wer_tokens(&sample.intended).into_iter().collect();

    let mut pool: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = focal_lower.clone();
    let n = fixture.distractors.len();
    let start = (sample_idx * 7) % n.max(1);
    for offset in 0..n {
        let word = &fixture.distractors[(start + offset) % n];
        let lower = word.to_lowercase();
        if !seen.contains(&lower) && !intended_lower.contains(&lower) && valid_screen_word(word) {
            seen.insert(lower);
            pool.push(word.clone());
        }
    }

    let needed_distractors = MAX_SCREEN_WORDS.saturating_sub(focal.len());
    pool.truncate(needed_distractors);

    // Place focal words at spread-out indices (e.g., 4, 17, 31) rather than only at index 0.
    let slots = [4usize, 17, 31, 9, 25];
    let mut out: Vec<Option<String>> = vec![None; MAX_SCREEN_WORDS];
    for (i, word) in focal.iter().enumerate() {
        let mut pos = slots[i % slots.len()].min(MAX_SCREEN_WORDS - 1);
        while out[pos].is_some() {
            pos = (pos + 1) % MAX_SCREEN_WORDS;
        }
        out[pos] = Some(word.clone());
    }
    let mut pool_iter = pool.into_iter();
    for slot in &mut out {
        if slot.is_none() {
            *slot = pool_iter.next();
        }
    }
    out.into_iter().flatten().collect()
}

// ---- Persistent Spend Ledger & Hard Cap ----------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LedgerEntry {
    ts_epoch_ms: u64,
    phase: String,
    model: String,
    sample_id: String,
    condition: String,
    ok: bool,
    cost_usd: f64,
    estimated_pre_usd: f64,
    used_api_usage: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_code: Option<String>,
}

struct SpendLedger {
    ledger_path: PathBuf,
    marker_path: PathBuf,
    cap_usd: f64,
    in_flight_reserved_usd: f64,
}

#[derive(Clone, Debug)]
struct SpendReservation {
    reserved_usd: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
struct LedgerSummary {
    total_usd: f64,
    requests: usize,
    failed_requests: usize,
}

impl SpendLedger {
    /// Opens or bootstraps the persistent ledger.
    ///
    /// Safety rule: if the ledger is missing after a prior run (indicated by
    /// the marker file or cached audio in `base_dir/audio`), or if the ledger
    /// cannot be read/parsed, this returns an error instead of treating spend as 0.
    fn open(ledger_path: PathBuf, marker_path: PathBuf, cap_usd: f64) -> Result<Self, String> {
        if !cap_usd.is_finite() || cap_usd <= 0.0 || cap_usd > HARD_CAP_USD {
            return Err("ledger_invalid_cap".into());
        }
        let parent = ledger_path
            .parent()
            .ok_or_else(|| "ledger_invalid_path".to_string())?;
        if ledger_path.exists() {
            // Verify existing ledger parses cleanly right now.
            let _ = Self::read_entries_from(&ledger_path)?;
            if !marker_path.exists() {
                fs::write(&marker_path, b"initialized\n")
                    .map_err(|_| "ledger_marker_write_failed".to_string())?;
            }
        } else {
            let audio_dir = parent.join("audio");
            let has_prior_audio = audio_dir
                .read_dir()
                .ok()
                .is_some_and(|mut it| it.next().is_some());
            if marker_path.exists() || has_prior_audio {
                return Err("ledger_missing_after_first_run".into());
            }
            fs::create_dir_all(parent).map_err(|_| "ledger_dir_create_failed".to_string())?;
            fs::write(&ledger_path, b"").map_err(|_| "ledger_create_failed".to_string())?;
            fs::write(&marker_path, b"initialized\n")
                .map_err(|_| "ledger_marker_write_failed".to_string())?;
        }
        Ok(Self {
            ledger_path,
            marker_path,
            cap_usd,
            in_flight_reserved_usd: 0.0,
        })
    }

    fn read_entries_from(path: &Path) -> Result<Vec<LedgerEntry>, String> {
        if !path.exists() {
            return Err("ledger_missing_after_first_run".into());
        }
        let raw = fs::read_to_string(path).map_err(|_| "ledger_unreadable".to_string())?;
        let mut entries = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let entry: LedgerEntry =
                serde_json::from_str(trimmed).map_err(|_| "ledger_corrupt".to_string())?;
            if !entry.cost_usd.is_finite() || entry.cost_usd < 0.0 {
                return Err("ledger_corrupt".into());
            }
            entries.push(entry);
        }
        Ok(entries)
    }

    fn summary(&self) -> Result<LedgerSummary, String> {
        let entries = Self::read_entries_from(&self.ledger_path)?;
        let total_usd = entries.iter().map(|e| e.cost_usd).sum();
        let requests = entries.len();
        let failed_requests = entries.iter().filter(|e| !e.ok).count();
        Ok(LedgerSummary {
            total_usd,
            requests,
            failed_requests,
        })
    }

    /// Re-reads the ledger from disk before reserving cautious spend for one request.
    fn reserve(&mut self, cautious_usd: f64) -> Result<SpendReservation, String> {
        if !cautious_usd.is_finite() || cautious_usd < 0.0 {
            return Err("ledger_invalid_estimate".into());
        }
        if !self.marker_path.exists() {
            return Err("ledger_marker_missing".into());
        }
        let disk = self.summary()?;
        if disk.total_usd + self.in_flight_reserved_usd + cautious_usd > self.cap_usd {
            return Err("budget_cap_reached".into());
        }
        self.in_flight_reserved_usd += cautious_usd;
        Ok(SpendReservation {
            reserved_usd: cautious_usd,
        })
    }

    /// Settles a completed or failed request and appends its entry to the ledger file.
    fn settle(
        &mut self,
        reservation: SpendReservation,
        entry: LedgerEntry,
    ) -> Result<LedgerSummary, String> {
        self.in_flight_reserved_usd =
            (self.in_flight_reserved_usd - reservation.reserved_usd).max(0.0);
        if !entry.cost_usd.is_finite() || entry.cost_usd < 0.0 {
            return Err("ledger_invalid_cost".into());
        }
        let mut line =
            serde_json::to_string(&entry).map_err(|_| "ledger_serialize_failed".to_string())?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .append(true)
            .open(&self.ledger_path)
            .map_err(|_| "ledger_append_failed".to_string())?;
        file.write_all(line.as_bytes())
            .map_err(|_| "ledger_append_failed".to_string())?;
        file.sync_data()
            .map_err(|_| "ledger_sync_failed".to_string())?;
        self.summary()
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// ---- Pricing & Usage Parsing ---------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RealtimeUsage {
    input_tokens: u64,
    output_tokens: u64,
    input_text_tokens: u64,
    input_audio_tokens: u64,
    output_text_tokens: u64,
    output_audio_tokens: u64,
}

fn parse_realtime_usage(value: &Value) -> Option<RealtimeUsage> {
    let usage = value.as_object()?;
    let in_details = usage.get("input_token_details");
    let out_details = usage.get("output_token_details");
    let u64_at = |obj: Option<&Value>, key: &str| {
        obj.and_then(|v| v.get(key))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    };
    Some(RealtimeUsage {
        input_tokens: usage
            .get("input_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
        output_tokens: usage
            .get("output_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
        input_text_tokens: u64_at(in_details, "text_tokens"),
        input_audio_tokens: u64_at(in_details, "audio_tokens"),
        output_text_tokens: u64_at(out_details, "text_tokens"),
        output_audio_tokens: u64_at(out_details, "audio_tokens"),
    })
}

/// Computes cost from `response.usage` at full uncached rates (intentionally slightly high-side).
fn realtime_usage_cost_usd(kind: StreamKind, usage: &RealtimeUsage) -> f64 {
    let (text_in_rate, text_out_rate, audio_in_rate) = match kind {
        StreamKind::RealtimeMini => (
            PRICE_RT_MINI_TEXT_IN_PER_M,
            PRICE_RT_MINI_TEXT_OUT_PER_M,
            PRICE_RT_MINI_AUDIO_IN_PER_M,
        ),
        StreamKind::Realtime => (
            PRICE_RT_FULL_TEXT_IN_PER_M,
            PRICE_RT_FULL_TEXT_OUT_PER_M,
            PRICE_RT_FULL_AUDIO_IN_PER_M,
        ),
        StreamKind::Live => return 0.0,
    };
    let text_in = if usage.input_text_tokens > 0 || usage.input_audio_tokens > 0 {
        usage.input_text_tokens
    } else {
        usage.input_tokens
    };
    let audio_in = usage.input_audio_tokens;
    let text_out = if usage.output_text_tokens > 0 || usage.output_audio_tokens > 0 {
        usage.output_text_tokens
    } else {
        usage.output_tokens
    };
    (text_in as f64 / 1_000_000.0) * text_in_rate
        + (audio_in as f64 / 1_000_000.0) * audio_in_rate
        + (text_out as f64 / 1_000_000.0) * text_out_rate
}

fn estimate_text_tokens(text: &str) -> u64 {
    let ascii = text.chars().filter(|c| c.is_ascii()).count() as u64;
    let non_ascii = text.chars().filter(|c| !c.is_ascii()).count() as u64;
    (ascii.div_ceil(4) + (non_ascii * 3).div_ceil(2)).max(1)
}

fn cautious_tts_cost_usd(spoken: &str) -> f64 {
    let words = spoken.split_whitespace().count() as f64;
    let cautious_secs = (words / 2.0).max(5.0) * 1.4;
    let text_tokens = estimate_text_tokens(spoken) + estimate_text_tokens(TTS_INSTRUCTIONS);
    let audio_out_tokens = cautious_secs * 20.0;
    (text_tokens as f64 / 1_000_000.0) * PRICE_TTS_TEXT_IN_PER_M
        + (audio_out_tokens / 1_000_000.0) * PRICE_TTS_AUDIO_OUT_PER_M
}

fn actual_tts_cost_usd(spoken: &str, pcm_bytes: usize) -> f64 {
    let secs = pcm_bytes as f64 / BYTES_PER_SEC as f64;
    let text_tokens = estimate_text_tokens(spoken) + estimate_text_tokens(TTS_INSTRUCTIONS);
    let audio_out_tokens = secs * 20.0 * 1.1; // 10% high-side buffer
    (text_tokens as f64 / 1_000_000.0) * PRICE_TTS_TEXT_IN_PER_M
        + (audio_out_tokens / 1_000_000.0) * PRICE_TTS_AUDIO_OUT_PER_M
}

fn cautious_stream_cost_usd(kind: StreamKind, pcm_bytes: usize) -> f64 {
    let base = streaming::tests::estimate_realtime_probe_cost_usd(kind, pcm_bytes);
    match kind {
        StreamKind::Live => base * 1.15 + 0.0003,
        StreamKind::RealtimeMini | StreamKind::Realtime => base * 1.10,
    }
}

fn cautious_upload_cost_usd(pcm_bytes: usize) -> f64 {
    let secs = (pcm_bytes as f64 / BYTES_PER_SEC as f64).max(1.0);
    (secs / 60.0) * PRICE_TRANSCRIBE_PER_MIN * 1.15 + 0.0002
}

// ---- Scoring: Exact Word Match, Control Intrusions, WER ------------------

fn is_word_boundary(c: Option<char>) -> bool {
    c.is_none_or(|ch| !ch.is_alphanumeric() && ch != '_')
}

/// Case-sensitive boundary-aware match for an expected spelling.
fn word_matches_exact(text: &str, target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let mut start = 0usize;
    while let Some(rel) = text[start..].find(target) {
        let idx = start + rel;
        let end = idx + target.len();
        let before = text[..idx].chars().next_back();
        let after = text[end..].chars().next();
        if is_word_boundary(before) && is_word_boundary(after) {
            return true;
        }
        start = idx + target.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Case-insensitive boundary-aware match (used for control intrusion detection).
fn word_matches_ci(text: &str, target: &str) -> bool {
    if target.is_empty() {
        return false;
    }
    let lower_text = text.to_lowercase();
    let lower_target = target.to_lowercase();
    word_matches_exact(&lower_text, &lower_target)
}

fn score_expected_words(transcript: &str, expected: &[String]) -> (usize, usize, Vec<String>) {
    let mut found = 0usize;
    let mut missing = Vec::new();
    for word in expected {
        if word_matches_exact(transcript, word) {
            found += 1;
        } else {
            missing.push(word.clone());
        }
    }
    (found, expected.len(), missing)
}

/// Returns hinted words that appeared in `transcript` even though they were not
/// in `intended`. Handles case-only pairs like `Tokyo` (intended) vs `tokio` (hinted).
fn find_wrong_hint_insertions(transcript: &str, intended: &str, hints: &[String]) -> Vec<String> {
    let mut intruded = Vec::new();
    for hint in hints {
        if word_matches_ci(intended, hint) {
            // Same spelling ignoring case exists in intended (e.g. "Tokyo" vs "tokio"):
            // count as wrong insertion only if output switched to the exact hinted form.
            if !word_matches_exact(intended, hint) && word_matches_exact(transcript, hint) {
                intruded.push(hint.clone());
            }
        } else if word_matches_ci(transcript, hint) {
            intruded.push(hint.clone());
        }
    }
    intruded
}

fn normalize_wer_tokens(text: &str) -> Vec<String> {
    let mut cleaned = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2019}') {
            continue;
        }
        if c.is_alphanumeric() {
            cleaned.extend(c.to_lowercase());
        } else {
            cleaned.push(' ');
        }
    }
    cleaned.split_whitespace().map(ToOwned::to_owned).collect()
}

fn edit_distance(a: &[String], b: &[String]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn compute_wer(intended: &str, output: &str) -> f64 {
    let ref_tokens = normalize_wer_tokens(intended);
    let hyp_tokens = normalize_wer_tokens(output);
    if ref_tokens.is_empty() {
        return if hyp_tokens.is_empty() { 0.0 } else { 1.0 };
    }
    edit_distance(&ref_tokens, &hyp_tokens) as f64 / ref_tokens.len() as f64
}

// ---- WAV Encoding & TTS Synthesis (Outside Repo) -------------------------

fn encode_wav_24k_mono(pcm: &[u8]) -> Result<Vec<u8>, String> {
    if pcm.is_empty() || pcm.len() % 2 != 0 {
        return Err("probe_pcm_invalid".into());
    }
    let data_len = u32::try_from(pcm.len()).map_err(|_| "probe_pcm_too_large".to_string())?;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE_HZ * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    Ok(wav)
}

fn tts_status(status: u32) -> Result<(), String> {
    match status {
        200 => Ok(()),
        401 => Err("tts_unauthorized".into()),
        403 => Err("tts_forbidden".into()),
        404 => Err("tts_model_unavailable".into()),
        429 => Err("tts_rate_limited".into()),
        300..=399 => Err("tts_redirect".into()),
        500..=599 => Err("tts_provider_unavailable".into()),
        _ => Err("tts_unexpected_response".into()),
    }
}

fn synthesize_pcm_blocking(spoken: &str) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(&json!({
        "model": MODEL_TTS,
        "voice": TTS_VOICE,
        "input": spoken,
        "instructions": TTS_INSTRUCTIONS,
        "response_format": "pcm"
    }))
    .map_err(|_| "tts_request_invalid".to_string())?;
    let pcm = crate::credentials::with_api_key(|key| {
        crate::openai::request(
            key,
            "POST",
            "/v1/audio/speech",
            &body,
            Some("application/json"),
            tts_status,
            true,
        )
    })?;
    if pcm.is_empty() || pcm.len() % 2 != 0 {
        return Err("tts_invalid_pcm".into());
    }
    Ok(pcm)
}

/// Ensures synthetic 24 kHz mono PCM16 WAV exists in `audio_dir` outside the repo,
/// generating it once via `gpt-4o-mini-tts` and recording its spend in the ledger.
async fn ensure_sample_audio(
    audio_dir: &Path,
    sample: &ProbeSample,
    ledger: &Arc<Mutex<SpendLedger>>,
) -> Result<Vec<u8>, String> {
    fs::create_dir_all(audio_dir).map_err(|_| "audio_dir_create_failed".to_string())?;
    let wav_path = audio_dir.join(format!("{}.wav", sample.id));
    if wav_path.exists() {
        let wav = fs::read(&wav_path).map_err(|_| "audio_cache_read_failed".to_string())?;
        return streaming::tests::parse_pcm16_24k_mono_wav(&wav);
    }
    let pre_est = cautious_tts_cost_usd(&sample.spoken);
    let reservation = ledger.lock().unwrap().reserve(pre_est)?;
    let spoken = sample.spoken.clone();
    let res = tokio::task::spawn_blocking(move || synthesize_pcm_blocking(&spoken))
        .await
        .map_err(|_| "tts_join_failed".to_string())?;
    match res {
        Ok(pcm) => {
            let cost = actual_tts_cost_usd(&sample.spoken, pcm.len());
            let _ = ledger.lock().unwrap().settle(
                reservation,
                LedgerEntry {
                    ts_epoch_ms: now_epoch_ms(),
                    phase: "tts".into(),
                    model: MODEL_TTS.into(),
                    sample_id: sample.id.clone(),
                    condition: "synth".into(),
                    ok: true,
                    cost_usd: cost,
                    estimated_pre_usd: pre_est,
                    used_api_usage: false,
                    error_code: None,
                },
            )?;
            let wav = encode_wav_24k_mono(&pcm)?;
            fs::write(&wav_path, wav).map_err(|_| "audio_cache_write_failed".to_string())?;
            Ok(pcm)
        }
        Err(code) => {
            let _ = ledger.lock().unwrap().settle(
                reservation,
                LedgerEntry {
                    ts_epoch_ms: now_epoch_ms(),
                    phase: "tts".into(),
                    model: MODEL_TTS.into(),
                    sample_id: sample.id.clone(),
                    condition: "synth".into(),
                    ok: false,
                    cost_usd: pre_est,
                    estimated_pre_usd: pre_est,
                    used_api_usage: false,
                    error_code: Some(code.clone()),
                },
            );
            Err(code)
        }
    }
}

// ---- Transparent In-Process WebSocket Tap --------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SafeProviderError {
    error_type: Option<String>,
    code: Option<String>,
    param: Option<String>,
    echoed_event_id_paths: Vec<String>,
    top_keys: Vec<String>,
    error_keys: Vec<String>,
    ms_after_update: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TapObservation {
    update_sent: bool,
    audio_before_update: bool,
    update_outcome: String, // "none" | "accepted" | "rejected" | "no_answer"
    update_ack_ms: Option<u64>,
    update_to_commit_ms: Option<i64>,
    provider_errors: Vec<SafeProviderError>,
    usage: Option<RealtimeUsage>,
    client_event_types: Vec<String>,
    server_event_types: Vec<String>,
}

#[derive(Clone, Debug)]
enum TapMode {
    ObserveOnly {
        /// Ignore the first N `session.update` messages from the client when tracking
        /// the mid-session update (0 when socket was already configured beforehand).
        skip_initial_updates: usize,
    },
    RewriteMidUpdateInvalid {
        event_id: String,
        invalid_payload: Value,
    },
}

/// Finds every dot-separated JSON field path whose string value equals `needle`.
/// Never records any values other than confirming exact match with `needle`.
fn find_string_value_paths(value: &Value, needle: &str, prefix: &str, out: &mut Vec<String>) {
    match value {
        Value::String(s) if s == needle => out.push(prefix.to_owned()),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                find_string_value_paths(&map[k], needle, &next, out);
            }
        }
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                let next = format!("{prefix}[{idx}]");
                find_string_value_paths(item, needle, &next, out);
            }
        }
        _ => {}
    }
}

/// Extracts ONLY safe schema/error fields (`type`, `code`, `param`, key names, and
/// exact `event_id` path matches). Never copies `error.message` or any other text.
fn extract_safe_provider_error(
    value: &Value,
    expected_event_id: Option<&str>,
    ms_after_update: Option<u64>,
) -> SafeProviderError {
    let err_obj = value.get("error");
    let mut top_keys: Vec<String> = value
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    top_keys.sort();
    let mut error_keys: Vec<String> = err_obj
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    error_keys.sort();
    let mut echoed_paths = Vec::new();
    if let Some(id) = expected_event_id {
        find_string_value_paths(value, id, "", &mut echoed_paths);
    }
    SafeProviderError {
        error_type: err_obj
            .and_then(|v| v.get("type"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        code: err_obj
            .and_then(|v| v.get("code"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        param: err_obj
            .and_then(|v| v.get("param"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        echoed_event_id_paths: echoed_paths,
        top_keys,
        error_keys,
        ms_after_update,
    }
}

/// Attaches a transparent in-process WebSocket tap between `stream_with_screen_words`
/// and `upstream`, letting production streaming run untouched while observing frame
/// types, `session.updated` / `error` latency, `event_id` echo paths, and `response.usage`.
async fn attach_tap<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut upstream: WebSocketStream<S>,
    mode: TapMode,
) -> (
    WebSocketStream<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<TapObservation>,
) {
    let (client_io, relay_io) = tokio::io::duplex(256 * 1024);
    let (client_ws, mut relay_ws) = tokio::join!(
        WebSocketStream::from_raw_socket(client_io, Role::Client, None),
        WebSocketStream::from_raw_socket(relay_io, Role::Server, None),
    );
    let handle = tokio::spawn(async move {
        let mut obs = TapObservation {
            update_outcome: "none".into(),
            ..Default::default()
        };
        let mut client_updates_seen = 0usize;
        let mut appended = false;
        let mut tracked_update_sent_at: Option<Instant> = None;
        let skip_initial = match &mode {
            TapMode::ObserveOnly {
                skip_initial_updates,
            } => *skip_initial_updates,
            TapMode::RewriteMidUpdateInvalid { .. } => 0,
        };
        let expected_event_id: Option<String> = match &mode {
            TapMode::RewriteMidUpdateInvalid { event_id, .. } => Some(event_id.clone()),
            TapMode::ObserveOnly { .. } => None,
        };

        loop {
            tokio::select! {
                from_client = relay_ws.next() => {
                    let Some(Ok(mut msg)) = from_client else {
                        let _ = upstream.close(None).await;
                        break;
                    };
                    if let Message::Text(ref text) = msg {
                        if let Ok(val) = serde_json::from_str::<Value>(text) {
                            if let Some(t) = val["type"].as_str() {
                                if t != "input_audio_buffer.append" {
                                    obs.client_event_types.push(t.to_owned());
                                } else if !obs.update_sent {
                                    appended = true;
                                }
                                if t == "session.update" {
                                    client_updates_seen += 1;
                                    if client_updates_seen > skip_initial && !obs.update_sent {
                                        if let TapMode::RewriteMidUpdateInvalid { invalid_payload, .. } = &mode {
                                            msg = Message::Text(invalid_payload.to_string().into());
                                        }
                                        obs.update_sent = true;
                                        obs.audio_before_update = appended;
                                        obs.update_outcome = "no_answer".into();
                                        tracked_update_sent_at = Some(Instant::now());
                                    }
                                } else if t == "input_audio_buffer.commit" {
                                    let now = Instant::now();
                                    if let Some(u) = tracked_update_sent_at {
                                        obs.update_to_commit_ms =
                                            Some(now.saturating_duration_since(u).as_millis() as i64);
                                    }
                                }
                            }
                        }
                    }
                    if upstream.send(msg).await.is_err() {
                        break;
                    }
                }
                from_upstream = upstream.next() => {
                    let Some(Ok(msg)) = from_upstream else {
                        let _ = relay_ws.close(None).await;
                        break;
                    };
                    if let Message::Text(ref text) = msg {
                        if let Ok(val) = serde_json::from_str::<Value>(text) {
                            if let Some(t) = val["type"].as_str() {
                                if !t.ends_with(".delta") {
                                    obs.server_event_types.push(t.to_owned());
                                }
                                if matches!(t, "session.updated" | "transcription_session.updated") {
                                    if let Some(sent_at) = tracked_update_sent_at {
                                        if obs.update_outcome == "no_answer" {
                                            obs.update_outcome = "accepted".into();
                                            obs.update_ack_ms = Some(sent_at.elapsed().as_millis() as u64);
                                        }
                                    }
                                } else if t == "error" || t == "conversation.item.input_audio_transcription.failed" {
                                    let ms = tracked_update_sent_at.map(|s| s.elapsed().as_millis() as u64);
                                    let safe_err = extract_safe_provider_error(&val, expected_event_id.as_deref(), ms);
                                    obs.provider_errors.push(safe_err);
                                    if tracked_update_sent_at.is_some() && obs.update_outcome == "no_answer" {
                                        obs.update_outcome = "rejected".into();
                                        obs.update_ack_ms = ms;
                                    }
                                } else if t == "response.done" {
                                    if let Some(usage_val) = val.get("response").and_then(|r| r.get("usage")) {
                                        obs.usage = parse_realtime_usage(usage_val);
                                    }
                                }
                            }
                        }
                    }
                    if relay_ws.send(msg).await.is_err() {
                        break;
                    }
                }
            }
        }
        obs
    });
    (client_ws, handle)
}

// ---- Stream & Upload Drivers ---------------------------------------------

#[derive(Clone, Debug)]
enum HintDelivery {
    None,
    Initial(Vec<String>),
    MidSession {
        words: Vec<String>,
        delay: Duration,
    },
    PreCommit(Vec<String>),
    /// As in the app: audio in real time from the start, words this long after
    /// the first of it.
    AfterFirstAudio {
        words: Vec<String>,
        delay: Duration,
    },
    InvalidMidSession {
        event_id: String,
        delay: Duration,
    },
}

struct StreamRunResult {
    stream_result: Result<(), String>,
    text: String,
    commit_to_done_ms: u64,
    tap: TapObservation,
}

fn model_label(kind: StreamKind) -> &'static str {
    match kind {
        StreamKind::Live => "gpt-live-transcribe",
        StreamKind::RealtimeMini => "gpt-realtime-2.1-mini",
        StreamKind::Realtime => "gpt-realtime-2.1",
    }
}

fn invalid_update_payload(kind: StreamKind, event_id: &str) -> Value {
    match kind {
        StreamKind::Live => json!({
            "type": "session.update",
            "event_id": event_id,
            "session": {
                "type": "transcription",
                "audio": {
                    "input": {
                        "format": { "type": "audio/pcm", "rate": 24000 },
                        "transcription": {
                            "model": crate::models::LIVE_STT,
                            "delay": "invalid_probe_delay_value"
                        },
                        "turn_detection": null
                    }
                }
            }
        }),
        StreamKind::RealtimeMini | StreamKind::Realtime => json!({
            "type": "session.update",
            "event_id": event_id,
            "session": {
                "type": "realtime",
                "output_modalities": ["text"],
                "reasoning": { "effort": "invalid_probe_effort_value" }
            }
        }),
    }
}

/// Runs one dictation through production `configure` + `stream_with_screen_words`
/// wrapped in our transparent WebSocket tap, streaming 24 kHz mono PCM16 in 200 ms chunks.
async fn run_stream_case<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut raw_socket: WebSocketStream<S>,
    kind: StreamKind,
    pcm: &[u8],
    delivery: HintDelivery,
    pace: bool,
) -> Result<StreamRunResult, String> {
    let store = Arc::new(Store::for_test(Personalization::default(), Some("general")));
    let base_ctx: StreamContext = store.stream_context_for_profile("general");

    // Pre-configure on the raw socket for warm-start scenarios (None, MidSession, PreCommit, InvalidMidSession).
    // For Initial, let stream_with_screen_words send the initial config containing the 40 screen words.
    let (setup, tap_mode, sw_trigger): (
        Setup,
        TapMode,
        Option<(watch::Sender<ScreenWordsPayload>, HintDelivery)>,
    ) = match delivery {
        HintDelivery::None => {
            let configured = configure(&mut raw_socket, kind).await?;
            (
                Setup {
                    kind,
                    warm: true,
                    requested: Instant::now(),
                    context: configured.clone(),
                    configured: Some(configured),
                    finish_timeout: NETWORK_TIMEOUT,
                },
                TapMode::ObserveOnly {
                    skip_initial_updates: 0,
                },
                None,
            )
        }
        HintDelivery::Initial(ref words) => {
            let ctx = store.stream_context_for_profile_with_screen("general", words);
            (
                Setup {
                    kind,
                    warm: false,
                    requested: Instant::now(),
                    context: ctx,
                    configured: None,
                    finish_timeout: NETWORK_TIMEOUT,
                },
                TapMode::ObserveOnly {
                    skip_initial_updates: 1,
                },
                None,
            )
        }
        HintDelivery::MidSession { .. }
        | HintDelivery::PreCommit(_)
        | HintDelivery::AfterFirstAudio { .. }
        | HintDelivery::InvalidMidSession { .. } => {
            let configured = configure(&mut raw_socket, kind).await?;
            let (sw_tx, _dummy_rx) = watch::channel(None);
            let mode = match &delivery {
                HintDelivery::InvalidMidSession { event_id, .. } => {
                    TapMode::RewriteMidUpdateInvalid {
                        event_id: event_id.clone(),
                        invalid_payload: invalid_update_payload(kind, event_id),
                    }
                }
                _ => TapMode::ObserveOnly {
                    skip_initial_updates: 0,
                },
            };
            (
                Setup {
                    kind,
                    warm: true,
                    requested: Instant::now(),
                    context: base_ctx,
                    configured: Some(configured),
                    finish_timeout: NETWORK_TIMEOUT,
                },
                mode,
                Some((sw_tx, delivery)),
            )
        }
    };

    let (sw_updates, trigger_plan) = match sw_trigger {
        Some((sw_tx, deliv)) => {
            let rx = sw_tx.subscribe();
            let store_clone = store.clone();
            let upd = ScreenWordsUpdate {
                rx,
                allowed: Box::new(|_| true),
                build: Box::new(move |words| {
                    store_clone.stream_context_for_profile_with_screen("general", words)
                }),
            };
            (Some(upd), Some((sw_tx, deliv)))
        }
        None => (None, None),
    };

    let (client_ws, tap_handle) = attach_tap(raw_socket, tap_mode).await;
    let (sender, receiver) = mpsc::channel(QUEUE_SIZE);
    let ready_notify = Arc::new(tokio::sync::Notify::new());
    let ready_notify_emit = ready_notify.clone();
    let completed_at = Arc::new(Mutex::new(None::<Instant>));
    let completed_text = Arc::new(Mutex::new(None::<String>));
    let completed_at_emit = completed_at.clone();
    let completed_text_emit = completed_text.clone();

    // The app passes audio on about every 50 ms; the older runs used 200 ms.
    let chunk_bytes = match &trigger_plan {
        Some((_, HintDelivery::AfterFirstAudio { .. })) => BYTES_PER_SEC / 20,
        _ => MAX_CHUNK,
    };
    let chunks: Vec<Vec<u8>> = pcm.chunks(chunk_bytes).map(|c| c.to_vec()).collect();
    let feeder = async move {
        // Wait for `ready` before starting real-time audio pacing.
        let _ = tokio::time::timeout(NETWORK_TIMEOUT, ready_notify.notified()).await;
        let start = Instant::now();

        let mut after_first_audio = None;
        let (mut mid_unpaced, pre_commit_words) = match trigger_plan {
            Some((sw_tx, HintDelivery::AfterFirstAudio { words, delay })) => {
                after_first_audio = Some((sw_tx, words, delay));
                (None, None)
            }
            Some((sw_tx, HintDelivery::MidSession { words, delay })) => {
                if pace {
                    tokio::spawn(async move {
                        tokio::time::sleep_until(start + delay).await;
                        let _ = sw_tx.send(Some((1, words)));
                    });
                    (None, None)
                } else {
                    (Some((sw_tx, words)), None)
                }
            }
            Some((sw_tx, HintDelivery::InvalidMidSession { delay, .. })) => {
                if pace {
                    tokio::spawn(async move {
                        tokio::time::sleep_until(start + delay).await;
                        let _ = sw_tx.send(Some((1, vec!["ProbeInvalidTrigger".into()])));
                    });
                    (None, None)
                } else {
                    (Some((sw_tx, vec!["ProbeInvalidTrigger".into()])), None)
                }
            }
            Some((sw_tx, HintDelivery::PreCommit(words))) => (None, Some((sw_tx, words))),
            _ => (None, None),
        };

        let mut bytes_fed = 0usize;
        for (idx, chunk) in chunks.into_iter().enumerate() {
            bytes_fed += chunk.len();
            if pace {
                let offset_us = (bytes_fed as u64 * 1_000_000) / BYTES_PER_SEC as u64;
                tokio::time::sleep_until(start + Duration::from_micros(offset_us)).await;
            }
            if sender.send(Input::Audio(chunk)).await.is_err() {
                break;
            }
            if let Some((sw_tx, words, delay)) = after_first_audio.take() {
                let at = Instant::now() + delay;
                tokio::spawn(async move {
                    tokio::time::sleep_until(at).await;
                    let _ = sw_tx.send(Some((1, words)));
                });
            }
            if idx == 0 {
                if let Some((sw_tx, words)) = mid_unpaced.take() {
                    let _ = sw_tx.send(Some((1, words)));
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
            }
        }
        if let Some((sw_tx, words)) = pre_commit_words {
            let _ = sw_tx.send(Some((1, words)));
        }
        let finished_at = Instant::now();
        let _ = sender.send(Input::Finish).await;
        finished_at
    };

    let emit = |event: LiveEvent| {
        if event.kind == "ready" {
            ready_notify_emit.notify_one();
        } else if event.kind == "completed" {
            *completed_at_emit.lock().unwrap() = Some(Instant::now());
            *completed_text_emit.lock().unwrap() = event.text.clone();
        }
        Ok(())
    };

    let runner = stream_with_screen_words(client_ws, receiver, "probe", &emit, setup, sw_updates);
    let (finished_at, stream_result) = tokio::join!(feeder, runner);
    let tap = tap_handle.await.unwrap_or_default();

    let commit_to_done_ms = completed_at
        .lock()
        .unwrap()
        .map(|at| at.saturating_duration_since(finished_at).as_millis() as u64)
        .unwrap_or(0);
    let text = completed_text.lock().unwrap().clone().unwrap_or_default();

    Ok(StreamRunResult {
        stream_result,
        text,
        commit_to_done_ms,
        tap,
    })
}

fn run_upload_blocking(wav: &[u8], hints: &Hints) -> Result<(String, u64), String> {
    let body = transcription::multipart_with(wav, hints)?;
    let started = Instant::now();
    let response = crate::credentials::with_api_key(|key| {
        crate::openai::request(
            key,
            "POST",
            "/v1/audio/transcriptions",
            &body,
            Some(&format!(
                "multipart/form-data; boundary={}",
                transcription::BOUNDARY
            )),
            transcription::transcription_status,
            true,
        )
    })?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let text = transcription::parse_transcript(&response)?;
    Ok((text, elapsed_ms))
}

// ---- Result Records (Written Outside Repo Only) --------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PartARow {
    model: String,
    timing: String,
    update_sent: bool,
    update_outcome: String,
    update_ack_ms: Option<u64>,
    update_to_commit_ms: Option<i64>,
    dictation_completed: bool,
    stream_error: Option<String>,
    commit_to_done_ms: u64,
    provider_errors: Vec<SafeProviderError>,
    expected_found: usize,
    expected_total: usize,
    missing_words: Vec<String>,
    has_prefix_word: bool,
    has_suffix_word: bool,
    cost_usd: f64,
    transcript: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PartBRow {
    model: String,
    condition: String,
    round: usize,
    sample_id: String,
    sample_kind: String,
    ok: bool,
    error: Option<String>,
    update_outcome: String,
    update_ack_ms: Option<u64>,
    expected_found: usize,
    expected_total: usize,
    missing_words: Vec<String>,
    wrong_hint_insertions: Vec<String>,
    wer: f64,
    commit_to_done_ms: u64,
    cost_usd: f64,
    transcript: String,
}

fn probe_base_dir() -> PathBuf {
    std::env::var("YAPYAP_SCREEN_WORDS_DIR")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("yapyap-screen-words-probe"))
}

fn open_probe_ledger(base_dir: &Path) -> Result<Arc<Mutex<SpendLedger>>, String> {
    let ledger_path = std::env::var("YAPYAP_SCREEN_WORDS_LEDGER")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| base_dir.join("ledger.jsonl"));
    let marker_path = ledger_path.with_extension("initialized");
    let ledger = SpendLedger::open(ledger_path, marker_path, HARD_CAP_USD)?;
    Ok(Arc::new(Mutex::new(ledger)))
}

fn require_opt_in() {
    assert_eq!(
        std::env::var("YAPYAP_SCREEN_WORDS_PROBE").as_deref(),
        Ok("1"),
        "Set YAPYAP_SCREEN_WORDS_PROBE=1 to run paid OpenAI screen-words probe tests"
    );
}

async fn execute_paid_stream(
    ledger: &Arc<Mutex<SpendLedger>>,
    phase: &str,
    kind: StreamKind,
    sample_id: &str,
    condition: &str,
    pcm: &[u8],
    delivery: HintDelivery,
) -> Result<(StreamRunResult, f64), String> {
    let pre_est = cautious_stream_cost_usd(kind, pcm.len());
    let reservation = ledger.lock().unwrap().reserve(pre_est)?;

    let socket = match OpenAiStreamingSTT.connect(kind).await {
        Ok(s) => s,
        Err(code) => {
            let _ = ledger.lock().unwrap().settle(
                reservation,
                LedgerEntry {
                    ts_epoch_ms: now_epoch_ms(),
                    phase: phase.into(),
                    model: model_label(kind).into(),
                    sample_id: sample_id.into(),
                    condition: condition.into(),
                    ok: false,
                    cost_usd: pre_est,
                    estimated_pre_usd: pre_est,
                    used_api_usage: false,
                    error_code: Some(code.clone()),
                },
            );
            return Err(code);
        }
    };

    match run_stream_case(socket, kind, pcm, delivery, true).await {
        Ok(run) => {
            let ok = run.stream_result.is_ok();
            let (cost, used_usage) = if let Some(ref usage) = run.tap.usage {
                let u_cost = realtime_usage_cost_usd(kind, usage);
                if u_cost > 0.0 {
                    (u_cost, true)
                } else {
                    (pre_est, false)
                }
            } else if kind == StreamKind::Live && ok {
                let secs = (pcm.len() as f64 / BYTES_PER_SEC as f64).max(1.0);
                ((secs / 60.0) * PRICE_LIVE_PER_MIN * 1.10, false)
            } else {
                (pre_est, false)
            };
            let _ = ledger.lock().unwrap().settle(
                reservation,
                LedgerEntry {
                    ts_epoch_ms: now_epoch_ms(),
                    phase: phase.into(),
                    model: model_label(kind).into(),
                    sample_id: sample_id.into(),
                    condition: condition.into(),
                    ok,
                    cost_usd: cost,
                    estimated_pre_usd: pre_est,
                    used_api_usage: used_usage,
                    error_code: run.stream_result.as_ref().err().cloned(),
                },
            )?;
            Ok((run, cost))
        }
        Err(code) => {
            let _ = ledger.lock().unwrap().settle(
                reservation,
                LedgerEntry {
                    ts_epoch_ms: now_epoch_ms(),
                    phase: phase.into(),
                    model: model_label(kind).into(),
                    sample_id: sample_id.into(),
                    condition: condition.into(),
                    ok: false,
                    cost_usd: pre_est,
                    estimated_pre_usd: pre_est,
                    used_api_usage: false,
                    error_code: Some(code.clone()),
                },
            );
            Err(code)
        }
    }
}

// ---- Opt-In Real-API Tests -----------------------------------------------

/// Tiny 1-recording, 1-model smoke test before running Part A & Part B.
/// `YAPYAP_SCREEN_WORDS_PROBE=1 cargo test --lib screen_words_probe::screen_words_probe_smoke -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Real OpenAI API smoke test (1 recording, gpt-live-transcribe); incurs ~$0.004 API cost and requires YAPYAP_SCREEN_WORDS_PROBE=1"]
async fn screen_words_probe_smoke() {
    require_opt_in();
    let fixture = load_fixture().expect("load fixture");
    let sample = &fixture.samples[0];
    let base_dir = probe_base_dir();
    let ledger = open_probe_ledger(&base_dir).expect("open ledger");
    let audio_dir = base_dir.join("audio");

    let pcm = ensure_sample_audio(&audio_dir, sample, &ledger)
        .await
        .expect("synthesize smoke sample");
    let secs = pcm.len() as f64 / BYTES_PER_SEC as f64;
    let (run, cost) = execute_paid_stream(
        &ledger,
        "smoke",
        StreamKind::Live,
        &sample.id,
        "none",
        &pcm,
        HintDelivery::None,
    )
    .await
    .expect("smoke stream call");

    let (found, total, missing) = score_expected_words(&run.text, &sample.expected_words);
    let wer = compute_wer(&sample.intended, &run.text);
    let summary = ledger.lock().unwrap().summary().expect("ledger summary");

    let out_path = base_dir.join("smoke_result.json");
    let record = json!({
        "sample_id": sample.id,
        "audio_seconds": secs,
        "ok": run.stream_result.is_ok(),
        "error": run.stream_result.err(),
        "expected_found": found,
        "expected_total": total,
        "missing_words": missing,
        "wer": wer,
        "commit_to_done_ms": run.commit_to_done_ms,
        "cost_usd": cost,
        "ledger": summary,
        "transcript": run.text,
    });
    fs::write(&out_path, serde_json::to_vec_pretty(&record).unwrap()).expect("write smoke result");

    // Never print transcript text to stdout.
    println!(
        "SMOKE_OK {}",
        json!({
            "sample_id": sample.id,
            "audio_seconds": (secs * 100.0).round() / 100.0,
            "expected_found": found,
            "expected_total": total,
            "wer": (wer * 1000.0).round() / 1000.0,
            "commit_to_done_ms": run.commit_to_done_ms,
            "cost_usd": (cost * 1_000_000.0).round() / 1_000_000.0,
            "ledger_total_usd": (summary.total_usd * 1_000_000.0).round() / 1_000_000.0,
            "ledger_requests": summary.requests,
            "results_file": out_path.display().to_string(),
        })
    );
}

/// Part C: the app's order on the live model. Audio is paced in real time from
/// the start and the words arrive after the first of it. Cached audio only.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Real OpenAI API Part C probe (4 sentences x 3 delays, live model); incurs ~$0.03 API cost and requires YAPYAP_SCREEN_WORDS_PROBE=1"]
async fn screen_words_probe_part_c() {
    require_opt_in();
    let fixture = load_fixture().expect("load fixture");
    let base_dir = probe_base_dir();
    let ledger = open_probe_ledger(&base_dir).expect("open ledger");
    let audio_dir = base_dir.join("audio");
    let mut rows: Vec<Value> = Vec::new();

    'runs: for id in ["target-01", "target-02", "target-06", "control-03"] {
        let (index, sample) = fixture
            .samples
            .iter()
            .enumerate()
            .find(|(_, sample)| sample.id == id)
            .expect("sample");
        // No new speech: a missing recording stops the run.
        let wav = fs::read(audio_dir.join(format!("{id}.wav"))).expect("cached audio");
        let pcm = streaming::tests::parse_pcm16_24k_mono_wav(&wav).expect("cached audio format");
        let words = build_hint_list(&fixture, sample, index);
        for delay_ms in [30u64, 200, 600] {
            let delivery = HintDelivery::AfterFirstAudio {
                words: words.clone(),
                delay: Duration::from_millis(delay_ms),
            };
            let condition = format!("words_{delay_ms}ms");
            let outcome = execute_paid_stream(
                &ledger,
                "part_c",
                StreamKind::Live,
                id,
                &condition,
                &pcm,
                delivery,
            )
            .await;
            let (run, cost) = match outcome {
                Ok(done) => done,
                Err(code) => {
                    println!("PART_C_STOPPED {code} at {id} {condition}");
                    break 'runs;
                }
            };
            let first = |text: &str| normalize_wer_tokens(text).into_iter().next();
            let (found, total, missing) = score_expected_words(&run.text, &sample.expected_words);
            let wrong = find_wrong_hint_insertions(&run.text, &sample.intended, &words);
            let row = json!({
                "sample_id": id,
                "words_after_ms": delay_ms,
                "ok": run.stream_result.is_ok(),
                "error": run.stream_result.err(),
                "first_word_kept": first(&run.text) == first(&sample.intended),
                "expected_found": found,
                "expected_total": total,
                "wrong_hint_insertions": wrong.len(),
                "update_sent": run.tap.update_sent,
                "audio_before_update": run.tap.audio_before_update,
                "update_outcome": run.tap.update_outcome,
                "update_ack_ms": run.tap.update_ack_ms,
                "commit_to_done_ms": run.commit_to_done_ms,
                "cost_usd": cost,
            });
            println!("PART_C_ROW {row}");
            let mut row = row;
            row["transcript"] = json!(run.text);
            row["missing_words"] = json!(missing);
            rows.push(row);
            let summary = ledger.lock().unwrap().summary().expect("ledger summary");
            fs::write(
                base_dir.join("part_c_results.json"),
                serde_json::to_vec_pretty(&json!({ "rows": rows, "ledger": summary })).unwrap(),
            )
            .expect("write part C results");
        }
    }
    let summary = ledger.lock().unwrap().summary().expect("ledger summary");
    println!(
        "PART_C_DONE runs={} ledger_total_usd={:.6} ledger_requests={} failed={}",
        rows.len(),
        summary.total_usd,
        summary.requests,
        summary.failed_requests
    );
}

/// Part A: protocol test of mid-session, pre-commit, and invalid-with-event_id updates
/// across `gpt-live-transcribe`, `gpt-realtime-2.1-mini`, and `gpt-realtime-2.1`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Real OpenAI API Part A probe (3 models x 3 timings); incurs ~$0.03 API cost and requires YAPYAP_SCREEN_WORDS_PROBE=1"]
async fn screen_words_probe_part_a() {
    require_opt_in();
    let fixture = load_fixture().expect("load fixture");
    let sample = &fixture.samples[0];
    let hints = build_hint_list(&fixture, sample, 0);
    let base_dir = probe_base_dir();
    let ledger = open_probe_ledger(&base_dir).expect("open ledger");
    let audio_dir = base_dir.join("audio");
    let pcm = ensure_sample_audio(&audio_dir, sample, &ledger)
        .await
        .expect("ensure Part A audio");

    let mut rows: Vec<PartARow> = Vec::new();
    let models = [
        StreamKind::Live,
        StreamKind::RealtimeMini,
        StreamKind::Realtime,
    ];

    // Run a no-hint baseline on Live so Part A directly checks mid-dictation hint effect.
    let mut plan: Vec<(StreamKind, &'static str, HintDelivery)> =
        vec![(StreamKind::Live, "baseline_no_hints", HintDelivery::None)];
    for &kind in &models {
        plan.push((
            kind,
            "mid_500ms",
            HintDelivery::MidSession {
                words: hints.clone(),
                delay: Duration::from_millis(500),
            },
        ));
        plan.push((kind, "pre_commit", HintDelivery::PreCommit(hints.clone())));
        plan.push((
            kind,
            "invalid_with_event_id",
            HintDelivery::InvalidMidSession {
                // The app ignores only a refusal of its own update.
                event_id: streaming::SCREEN_WORDS_EVENT_ID.into(),
                delay: Duration::from_millis(500),
            },
        ));
    }

    let sem = Arc::new(Semaphore::new(4));
    let mut tasks = Vec::new();
    for (kind, timing, delivery) in plan {
        let sem = sem.clone();
        let ledger = ledger.clone();
        let pcm = pcm.clone();
        let sample = sample.clone();
        tasks.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.unwrap();
            let res =
                execute_paid_stream(&ledger, "part_a", kind, &sample.id, timing, &pcm, delivery)
                    .await;
            match res {
                Ok((run, cost)) => {
                    let (found, total, missing) =
                        score_expected_words(&run.text, &sample.expected_words);
                    let tokens = normalize_wer_tokens(&run.text);
                    let has_prefix = tokens.iter().any(|t| t == "open");
                    let has_suffix = tokens.iter().any(|t| t == "tonight" || t == "69");
                    PartARow {
                        model: model_label(kind).into(),
                        timing: timing.into(),
                        update_sent: run.tap.update_sent,
                        update_outcome: run.tap.update_outcome,
                        update_ack_ms: run.tap.update_ack_ms,
                        update_to_commit_ms: run.tap.update_to_commit_ms,
                        dictation_completed: run.stream_result.is_ok()
                            && !run.text.trim().is_empty(),
                        stream_error: run.stream_result.err(),
                        commit_to_done_ms: run.commit_to_done_ms,
                        provider_errors: run.tap.provider_errors,
                        expected_found: found,
                        expected_total: total,
                        missing_words: missing,
                        has_prefix_word: has_prefix,
                        has_suffix_word: has_suffix,
                        cost_usd: cost,
                        transcript: run.text,
                    }
                }
                Err(code) => PartARow {
                    model: model_label(kind).into(),
                    timing: timing.into(),
                    update_sent: false,
                    update_outcome: "connect_failed".into(),
                    update_ack_ms: None,
                    update_to_commit_ms: None,
                    dictation_completed: false,
                    stream_error: Some(code),
                    commit_to_done_ms: 0,
                    provider_errors: Vec::new(),
                    expected_found: 0,
                    expected_total: sample.expected_words.len(),
                    missing_words: sample.expected_words.clone(),
                    has_prefix_word: false,
                    has_suffix_word: false,
                    cost_usd: 0.0,
                    transcript: String::new(),
                },
            }
        }));
    }

    for task in tasks {
        rows.push(task.await.expect("part_a task join"));
    }

    let summary = ledger.lock().unwrap().summary().expect("ledger summary");
    let out_path = base_dir.join("part_a_results.json");
    let payload = json!({
        "sample_id": sample.id,
        "audio_seconds": pcm.len() as f64 / BYTES_PER_SEC as f64,
        "ledger": summary,
        "rows": rows,
    });
    fs::write(&out_path, serde_json::to_vec_pretty(&payload).unwrap())
        .expect("write part_a results");

    // Console summary: NEVER print transcripts.
    for row in &rows {
        println!(
            "PART_A {}",
            json!({
                "model": row.model,
                "timing": row.timing,
                "outcome": row.update_outcome,
                "ack_ms": row.update_ack_ms,
                "update_to_commit_ms": row.update_to_commit_ms,
                "completed": row.dictation_completed,
                "stream_error": row.stream_error,
                "expected": format!("{}/{}", row.expected_found, row.expected_total),
                "has_before_after": [row.has_prefix_word, row.has_suffix_word],
                "provider_errors": row.provider_errors,
            })
        );
    }
    println!(
        "PART_A_DONE {}",
        json!({
            "ledger_total_usd": (summary.total_usd * 1_000_000.0).round() / 1_000_000.0,
            "ledger_requests": summary.requests,
            "ledger_failed": summary.failed_requests,
            "results_file": out_path.display().to_string(),
        })
    );
}

/// Part B: accuracy & harm evaluation across 8 target + 3 control sentences,
/// 40 hints per sentence, comparing none / initial / mid_400ms across all models.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Real OpenAI API Part B probe (11 sentences x 4 models); enforces hard $0.45 cap and requires YAPYAP_SCREEN_WORDS_PROBE=1"]
async fn screen_words_probe_part_b() {
    require_opt_in();
    let fixture = load_fixture().expect("load fixture");
    let base_dir = probe_base_dir();
    let ledger = open_probe_ledger(&base_dir).expect("open ledger");
    let audio_dir = base_dir.join("audio");
    let concurrency: usize = std::env::var("YAPYAP_SCREEN_WORDS_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| (1..=8).contains(&n))
        .unwrap_or(5);

    // 1. Ensure all 11 synthetic recordings exist (cached outside repo).
    let mut audio_map: HashMap<String, Vec<u8>> = HashMap::new();
    let mut wav_map: HashMap<String, Vec<u8>> = HashMap::new();
    let mut hints_map: HashMap<String, Vec<String>> = HashMap::new();
    for (idx, sample) in fixture.samples.iter().enumerate() {
        let pcm = ensure_sample_audio(&audio_dir, sample, &ledger)
            .await
            .expect("ensure audio for sample");
        let wav = encode_wav_24k_mono(&pcm).expect("encode wav");
        audio_map.insert(sample.id.clone(), pcm);
        wav_map.insert(sample.id.clone(), wav);
        hints_map.insert(sample.id.clone(), build_hint_list(&fixture, sample, idx));
    }

    // Order rounds so every model completes Round 1 before any model starts Round 2.
    #[derive(Clone, Copy)]
    enum JobModel {
        Stream(StreamKind),
        Upload,
    }
    let blocks: Vec<(JobModel, usize)> = vec![
        (JobModel::Stream(StreamKind::Live), 1),
        (JobModel::Upload, 1),
        (JobModel::Stream(StreamKind::RealtimeMini), 1),
        (JobModel::Stream(StreamKind::Realtime), 1),
        (JobModel::Stream(StreamKind::Live), 2),
        (JobModel::Upload, 2),
        (JobModel::Stream(StreamKind::RealtimeMini), 2),
    ];

    let mut rows: Vec<PartBRow> = Vec::new();
    let mut cut_blocks: Vec<String> = Vec::new();
    let sem = Arc::new(Semaphore::new(concurrency));

    for (job_model, round) in blocks {
        let label = match job_model {
            JobModel::Stream(k) => model_label(k),
            JobModel::Upload => crate::models::FINAL_STT,
        };
        let conditions: Vec<&'static str> = match job_model {
            JobModel::Stream(_) => vec!["none", "initial", "mid_400ms"],
            JobModel::Upload => vec!["none", "with_hints"],
        };

        // Pre-check whether at least a meaningful chunk of this block fits in the cap.
        let est_block_usd: f64 = fixture
            .samples
            .iter()
            .map(|s| {
                let len = audio_map[&s.id].len();
                let per_cond = match job_model {
                    JobModel::Stream(k) => cautious_stream_cost_usd(k, len),
                    JobModel::Upload => cautious_upload_cost_usd(len),
                };
                per_cond * conditions.len() as f64
            })
            .sum();
        let current = ledger.lock().unwrap().summary().expect("ledger summary");
        if current.total_usd + 0.002 > HARD_CAP_USD {
            cut_blocks.push(format!("{label} round {round} (cap reached before block)"));
            continue;
        }
        println!(
            "PART_B_BLOCK_START {}",
            json!({
                "model": label,
                "round": round,
                "est_block_usd": (est_block_usd * 10_000.0).round() / 10_000.0,
                "spent_so_far_usd": (current.total_usd * 10_000.0).round() / 10_000.0,
            })
        );

        let mut tasks = Vec::new();
        for sample in &fixture.samples {
            for &cond in &conditions {
                let sem = sem.clone();
                let ledger = ledger.clone();
                let sample = sample.clone();
                let hints = hints_map[&sample.id].clone();
                let pcm = audio_map[&sample.id].clone();
                let wav = wav_map[&sample.id].clone();

                tasks.push(tokio::spawn(async move {
                    let _permit = sem.acquire_owned().await.unwrap();
                    match job_model {
                        JobModel::Stream(kind) => {
                            let delivery = match cond {
                                "none" => HintDelivery::None,
                                "initial" => HintDelivery::Initial(hints.clone()),
                                "mid_400ms" => HintDelivery::MidSession {
                                    words: hints.clone(),
                                    delay: Duration::from_millis(400),
                                },
                                _ => unreachable!(),
                            };
                            match execute_paid_stream(
                                &ledger, "part_b", kind, &sample.id, cond, &pcm, delivery,
                            )
                            .await
                            {
                                Ok((run, cost)) => {
                                    let (found, total, missing) =
                                        score_expected_words(&run.text, &sample.expected_words);
                                    let wrong = if sample.kind == "control" {
                                        find_wrong_hint_insertions(
                                            &run.text,
                                            &sample.intended,
                                            &hints,
                                        )
                                    } else {
                                        Vec::new()
                                    };
                                    let wer = compute_wer(&sample.intended, &run.text);
                                    Some(PartBRow {
                                        model: model_label(kind).into(),
                                        condition: cond.into(),
                                        round,
                                        sample_id: sample.id,
                                        sample_kind: sample.kind,
                                        ok: run.stream_result.is_ok(),
                                        error: run.stream_result.err(),
                                        update_outcome: run.tap.update_outcome,
                                        update_ack_ms: run.tap.update_ack_ms,
                                        expected_found: found,
                                        expected_total: total,
                                        missing_words: missing,
                                        wrong_hint_insertions: wrong,
                                        wer,
                                        commit_to_done_ms: run.commit_to_done_ms,
                                        cost_usd: cost,
                                        transcript: run.text,
                                    })
                                }
                                Err(code) if code == "budget_cap_reached" => None,
                                Err(code) => Some(PartBRow {
                                    model: model_label(kind).into(),
                                    condition: cond.into(),
                                    round,
                                    sample_id: sample.id,
                                    sample_kind: sample.kind,
                                    ok: false,
                                    error: Some(code),
                                    update_outcome: "error".into(),
                                    update_ack_ms: None,
                                    expected_found: 0,
                                    expected_total: sample.expected_words.len(),
                                    missing_words: sample.expected_words,
                                    wrong_hint_insertions: Vec::new(),
                                    wer: 1.0,
                                    commit_to_done_ms: 0,
                                    cost_usd: 0.0,
                                    transcript: String::new(),
                                }),
                            }
                        }
                        JobModel::Upload => {
                            let pre_est = cautious_upload_cost_usd(pcm.len());
                            let reservation = match ledger.lock().unwrap().reserve(pre_est) {
                                Ok(r) => r,
                                Err(code) if code == "budget_cap_reached" => return None,
                                Err(code) => {
                                    return Some(PartBRow {
                                        model: crate::models::FINAL_STT.into(),
                                        condition: cond.into(),
                                        round,
                                        sample_id: sample.id,
                                        sample_kind: sample.kind,
                                        ok: false,
                                        error: Some(code),
                                        update_outcome: "n/a".into(),
                                        update_ack_ms: None,
                                        expected_found: 0,
                                        expected_total: sample.expected_words.len(),
                                        missing_words: sample.expected_words,
                                        wrong_hint_insertions: Vec::new(),
                                        wer: 1.0,
                                        commit_to_done_ms: 0,
                                        cost_usd: 0.0,
                                        transcript: String::new(),
                                    })
                                }
                            };
                            let req_hints = if cond == "with_hints" {
                                Hints {
                                    prompt: None,
                                    keywords: hints.clone(),
                                }
                            } else {
                                Hints::default()
                            };
                            let wav_clone = wav.clone();
                            let res = tokio::task::spawn_blocking(move || {
                                run_upload_blocking(&wav_clone, &req_hints)
                            })
                            .await
                            .unwrap_or_else(|_| Err("upload_join_failed".into()));
                            match res {
                                Ok((text, ms)) => {
                                    let secs = (pcm.len() as f64 / BYTES_PER_SEC as f64).max(1.0);
                                    let cost = (secs / 60.0) * PRICE_TRANSCRIBE_PER_MIN * 1.10;
                                    let _ = ledger.lock().unwrap().settle(
                                        reservation,
                                        LedgerEntry {
                                            ts_epoch_ms: now_epoch_ms(),
                                            phase: "part_b".into(),
                                            model: crate::models::FINAL_STT.into(),
                                            sample_id: sample.id.clone(),
                                            condition: cond.into(),
                                            ok: true,
                                            cost_usd: cost,
                                            estimated_pre_usd: pre_est,
                                            used_api_usage: false,
                                            error_code: None,
                                        },
                                    );
                                    let (found, total, missing) =
                                        score_expected_words(&text, &sample.expected_words);
                                    let wrong = if sample.kind == "control" {
                                        find_wrong_hint_insertions(&text, &sample.intended, &hints)
                                    } else {
                                        Vec::new()
                                    };
                                    let wer = compute_wer(&sample.intended, &text);
                                    Some(PartBRow {
                                        model: crate::models::FINAL_STT.into(),
                                        condition: cond.into(),
                                        round,
                                        sample_id: sample.id,
                                        sample_kind: sample.kind,
                                        ok: true,
                                        error: None,
                                        update_outcome: "n/a".into(),
                                        update_ack_ms: None,
                                        expected_found: found,
                                        expected_total: total,
                                        missing_words: missing,
                                        wrong_hint_insertions: wrong,
                                        wer,
                                        commit_to_done_ms: ms,
                                        cost_usd: cost,
                                        transcript: text,
                                    })
                                }
                                Err(code) => {
                                    let _ = ledger.lock().unwrap().settle(
                                        reservation,
                                        LedgerEntry {
                                            ts_epoch_ms: now_epoch_ms(),
                                            phase: "part_b".into(),
                                            model: crate::models::FINAL_STT.into(),
                                            sample_id: sample.id.clone(),
                                            condition: cond.into(),
                                            ok: false,
                                            cost_usd: pre_est,
                                            estimated_pre_usd: pre_est,
                                            used_api_usage: false,
                                            error_code: Some(code.clone()),
                                        },
                                    );
                                    Some(PartBRow {
                                        model: crate::models::FINAL_STT.into(),
                                        condition: cond.into(),
                                        round,
                                        sample_id: sample.id,
                                        sample_kind: sample.kind,
                                        ok: false,
                                        error: Some(code),
                                        update_outcome: "n/a".into(),
                                        update_ack_ms: None,
                                        expected_found: 0,
                                        expected_total: sample.expected_words.len(),
                                        missing_words: sample.expected_words,
                                        wrong_hint_insertions: Vec::new(),
                                        wer: 1.0,
                                        commit_to_done_ms: 0,
                                        cost_usd: pre_est,
                                        transcript: String::new(),
                                    })
                                }
                            }
                        }
                    }
                }));
            }
        }

        let mut skipped_in_block = 0usize;
        for task in tasks {
            match task.await.expect("part_b task join") {
                Some(row) => rows.push(row),
                None => skipped_in_block += 1,
            }
        }
        if skipped_in_block > 0 {
            cut_blocks.push(format!(
                "{label} round {round}: {skipped_in_block} requests skipped due to $0.45 cap"
            ));
        }
    }

    let summary = ledger.lock().unwrap().summary().expect("ledger summary");
    let out_path = base_dir.join("part_b_results.json");
    let payload = json!({
        "ledger": summary,
        "cut_blocks": cut_blocks,
        "rows": rows,
    });
    fs::write(&out_path, serde_json::to_vec_pretty(&payload).unwrap())
        .expect("write part_b results");

    // Aggregate console table (never prints transcripts).
    let mut groups: HashMap<(String, String), Vec<&PartBRow>> = HashMap::new();
    for r in &rows {
        groups
            .entry((r.model.clone(), r.condition.clone()))
            .or_default()
            .push(r);
    }
    let mut keys: Vec<(String, String)> = groups.keys().cloned().collect();
    keys.sort();
    for (model, cond) in keys {
        let list = &groups[&(model.clone(), cond.clone())];
        let ok_rows: Vec<&&PartBRow> = list.iter().filter(|r| r.ok).collect();
        let found: usize = ok_rows
            .iter()
            .filter(|r| r.sample_kind == "target")
            .map(|r| r.expected_found)
            .sum();
        let total: usize = ok_rows
            .iter()
            .filter(|r| r.sample_kind == "target")
            .map(|r| r.expected_total)
            .sum();
        let wrong: usize = ok_rows
            .iter()
            .filter(|r| r.sample_kind == "control")
            .map(|r| r.wrong_hint_insertions.len())
            .sum();
        let ctrl_n = ok_rows
            .iter()
            .filter(|r| r.sample_kind == "control")
            .count();
        let mean_wer = if ok_rows.is_empty() {
            0.0
        } else {
            ok_rows.iter().map(|r| r.wer).sum::<f64>() / ok_rows.len() as f64
        };
        let mut waits: Vec<u64> = ok_rows.iter().map(|r| r.commit_to_done_ms).collect();
        waits.sort_unstable();
        let median_ms = waits.get(waits.len() / 2).copied().unwrap_or(0);
        println!(
            "PART_B_SUMMARY {}",
            json!({
                "model": model,
                "condition": cond,
                "ok": format!("{}/{}", ok_rows.len(), list.len()),
                "words": format!("{found}/{total}"),
                "control_wrong_insertions": format!("{wrong} (across {ctrl_n} ctrl runs)"),
                "mean_wer": (mean_wer * 1000.0).round() / 1000.0,
                "median_wait_ms": median_ms,
            })
        );
    }
    println!(
        "PART_B_DONE {}",
        json!({
            "ledger_total_usd": (summary.total_usd * 1_000_000.0).round() / 1_000_000.0,
            "ledger_requests": summary.requests,
            "ledger_failed": summary.failed_requests,
            "cut_blocks": cut_blocks,
            "results_file": out_path.display().to_string(),
        })
    );
}

// ---- Deterministic Unit Tests (Fakes Only, Zero Network) -----------------

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn temp_probe_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "yapyap-sw-probe-unit-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fixture_sentences_and_hints_are_valid_and_disjoint_from_coding_terms() {
        let fixture = load_fixture().unwrap();
        let targets: Vec<&ProbeSample> = fixture
            .samples
            .iter()
            .filter(|s| s.kind == "target")
            .collect();
        let controls: Vec<&ProbeSample> = fixture
            .samples
            .iter()
            .filter(|s| s.kind == "control")
            .collect();
        assert_eq!(targets.len(), 8);
        assert_eq!(controls.len(), 3);

        let coding_lower: HashSet<String> = crate::personalization::coding_terms::TERMS
            .iter()
            .map(|t| t.to_lowercase())
            .collect();

        for d in &fixture.distractors {
            assert!(valid_screen_word(d), "invalid distractor: {d}");
            assert!(
                !coding_lower.contains(&d.to_lowercase()),
                "distractor overlaps coding_terms.rs: {d}"
            );
        }

        for (idx, sample) in fixture.samples.iter().enumerate() {
            let hints = build_hint_list(&fixture, sample, idx);
            assert_eq!(
                hints.len(),
                MAX_SCREEN_WORDS,
                "sample {} must have 40 hints",
                sample.id
            );
            let unique: HashSet<String> = hints.iter().map(|h| h.to_lowercase()).collect();
            assert_eq!(unique.len(), MAX_SCREEN_WORDS);

            if sample.kind == "target" {
                assert!((2..=3).contains(&sample.expected_words.len()));
                for w in &sample.expected_words {
                    assert!(valid_screen_word(w), "invalid expected word: {w}");
                    assert!(
                        !coding_lower.contains(&w.to_lowercase()),
                        "expected word overlaps coding_terms.rs: {w}"
                    );
                    assert!(
                        word_matches_exact(&sample.intended, w),
                        "expected word {w} missing from intended text of {}",
                        sample.id
                    );
                    assert!(hints.contains(w));
                }
                // Ensure expected words are mixed into distractors, not packed into 0..3.
                assert!(!sample.expected_words.iter().all(|w| hints[..3].contains(w)));
            } else {
                assert!(sample.expected_words.is_empty());
                assert_eq!(sample.forbidden_hints.len(), 3);
                for w in &sample.forbidden_hints {
                    assert!(valid_screen_word(w), "invalid forbidden hint: {w}");
                    assert!(hints.contains(w));
                    assert!(
                        !word_matches_exact(&sample.intended, w),
                        "control intended text must not already contain exact forbidden hint {w}"
                    );
                }
            }
        }
    }

    #[test]
    fn ledger_enforces_hard_cap_and_stops_on_missing_or_corrupt_file() {
        let dir = temp_probe_dir("ledger");
        let ledger_path = dir.join("ledger.jsonl");
        let marker_path = dir.join("ledger.initialized");

        // Reject caps above $0.45.
        assert!(SpendLedger::open(ledger_path.clone(), marker_path.clone(), 0.50).is_err());

        let mut ledger = SpendLedger::open(ledger_path.clone(), marker_path.clone(), 0.10).unwrap();
        let r1 = ledger.reserve(0.06).unwrap();
        // Concurrent second reservation exceeding 0.10 must be refused.
        assert_eq!(ledger.reserve(0.05).unwrap_err(), "budget_cap_reached");
        let s1 = ledger
            .settle(
                r1,
                LedgerEntry {
                    ts_epoch_ms: 1,
                    phase: "test".into(),
                    model: "gpt-live-transcribe".into(),
                    sample_id: "target-01".into(),
                    condition: "none".into(),
                    ok: true,
                    cost_usd: 0.04,
                    estimated_pre_usd: 0.06,
                    used_api_usage: false,
                    error_code: None,
                },
            )
            .unwrap();
        assert!((s1.total_usd - 0.04).abs() < 1e-9);
        assert_eq!(s1.requests, 1);

        // Failed request still records spend in ledger.
        let r2 = ledger.reserve(0.05).unwrap();
        let s2 = ledger
            .settle(
                r2,
                LedgerEntry {
                    ts_epoch_ms: 2,
                    phase: "test".into(),
                    model: "gpt-realtime-2.1".into(),
                    sample_id: "target-01".into(),
                    condition: "mid".into(),
                    ok: false,
                    cost_usd: 0.05,
                    estimated_pre_usd: 0.05,
                    used_api_usage: false,
                    error_code: Some("live_timeout".into()),
                },
            )
            .unwrap();
        assert_eq!(s2.failed_requests, 1);
        assert_eq!(ledger.reserve(0.02).unwrap_err(), "budget_cap_reached");

        // Reopening preserves spent total.
        let reopened = SpendLedger::open(ledger_path.clone(), marker_path.clone(), 0.10).unwrap();
        assert!((reopened.summary().unwrap().total_usd - 0.09).abs() < 1e-9);

        // Corrupt line causes stop, not zero.
        fs::write(&ledger_path, b"not-json\n").unwrap();
        assert_eq!(
            SpendLedger::open(ledger_path.clone(), marker_path.clone(), 0.10)
                .err()
                .as_deref(),
            Some("ledger_corrupt")
        );

        // Deleted ledger after first run (marker still present) causes stop, not zero.
        fs::remove_file(&ledger_path).unwrap();
        assert_eq!(
            SpendLedger::open(ledger_path.clone(), marker_path.clone(), 0.10)
                .err()
                .as_deref(),
            Some("ledger_missing_after_first_run")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scoring_checks_exact_spelling_control_intrusions_and_wer() {
        let expected = vec![
            "liveTranscription.ts".into(),
            "parseScreenHint".into(),
            "HAN-69".into(),
        ];
        // Exact match with punctuation around words.
        let (found, total, missing) = score_expected_words(
            "Open liveTranscription.ts, rename parseScreenHint, and fix HAN-69.",
            &expected,
        );
        assert_eq!((found, total), (3, 3));
        assert!(missing.is_empty());

        // Case or spacing mismatch fails exact spelling check.
        let (found2, _, missing2) = score_expected_words(
            "Open live transcription.ts, rename parsescreenhint, and fix HAN-69.",
            &expected,
        );
        assert_eq!(found2, 1);
        assert_eq!(missing2, vec!["liveTranscription.ts", "parseScreenHint"]);

        // Control sentence: "Tokyo" stays valid, but "tokio" or "Ghostty" counts as wrong insertion.
        let intended =
            "Our flight to Tokyo was delayed by gusty winds near the polar route, so we missed the late dinner.";
        let hints = vec![
            "tokio".into(),
            "Ghostty".into(),
            "Polars".into(),
            "Zustand".into(),
        ];
        assert!(find_wrong_hint_insertions(intended, intended, &hints).is_empty());
        let bad = "Our flight to tokio was delayed by Ghostty winds near the polar route.";
        assert_eq!(
            find_wrong_hint_insertions(bad, intended, &hints),
            vec!["tokio", "Ghostty"]
        );

        // WER calculation.
        assert_eq!(compute_wer("Hello, world!", "hello world"), 0.0);
        assert!((compute_wer("one two three four", "one two five four") - 0.25).abs() < 1e-9);

        // Realtime usage cost calculation.
        let u = parse_realtime_usage(&json!({
            "input_tokens": 1000,
            "output_tokens": 50,
            "input_token_details": { "text_tokens": 900, "audio_tokens": 100 },
            "output_token_details": { "text_tokens": 50, "audio_tokens": 0 }
        }))
        .unwrap();
        let mini_cost = realtime_usage_cost_usd(StreamKind::RealtimeMini, &u);
        let full_cost = realtime_usage_cost_usd(StreamKind::Realtime, &u);
        assert!(mini_cost > 0.001 && mini_cost < 0.002);
        assert!(full_cost > 0.007 && full_cost < 0.009);
    }

    #[tokio::test]
    async fn part_c_order_on_fakes_sends_early_words_and_none_after_the_hold() {
        for (delay_ms, expect_update) in [(30, true), (200, true), (600, false)] {
            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let (client_ws, mut server_ws) = tokio::join!(
                WebSocketStream::from_raw_socket(client_io, Role::Client, None),
                WebSocketStream::from_raw_socket(server_io, Role::Server, None),
            );
            let server = tokio::spawn(async move {
                let mut configured = false;
                while let Some(Ok(msg)) = server_ws.next().await {
                    let Ok(text) = msg.to_text() else { break };
                    let Ok(val) = serde_json::from_str::<Value>(text) else {
                        break;
                    };
                    let reply = match val["type"].as_str() {
                        Some("session.update") => {
                            configured = true;
                            json!({"type": "session.updated"})
                        }
                        Some("input_audio_buffer.commit") => json!({
                            "type": "conversation.item.input_audio_transcription.completed",
                            "item_id": "item-1",
                            "transcript": "done"
                        }),
                        _ => continue,
                    };
                    assert!(configured);
                    let _ = server_ws
                        .send(Message::Text(reply.to_string().into()))
                        .await;
                }
            });
            // 0.9 s of audio.
            let pcm = vec![1u8; BYTES_PER_SEC * 9 / 10];
            let res = run_stream_case(
                client_ws,
                StreamKind::Live,
                &pcm,
                HintDelivery::AfterFirstAudio {
                    words: vec!["liveTranscription.ts".into()],
                    delay: Duration::from_millis(delay_ms),
                },
                true,
            )
            .await
            .unwrap();
            server.await.unwrap();
            assert!(res.stream_result.is_ok());
            assert_eq!(res.tap.update_sent, expect_update, "{delay_ms} ms");
            assert!(!res.tap.audio_before_update);
            assert_eq!(
                res.tap.update_outcome,
                if expect_update { "accepted" } else { "none" }
            );
        }
    }

    #[tokio::test]
    async fn tap_observes_mid_update_ack_invalid_event_id_path_and_usage_on_fakes() {
        // 1. Mid-session valid update accepted + usage captured on RealtimeMini.
        {
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            let (client_ws, mut server_ws) = tokio::join!(
                WebSocketStream::from_raw_socket(client_io, Role::Client, None),
                WebSocketStream::from_raw_socket(server_io, Role::Server, None),
            );
            let server = tokio::spawn(async move {
                // Initial configure()
                let _cfg = server_ws.next().await.unwrap().unwrap();
                server_ws
                    .send(Message::Text(
                        json!({"type": "session.updated"}).to_string().into(),
                    ))
                    .await
                    .unwrap();
                // Receive audio + mid-session session.update + commit + response.create
                loop {
                    let msg = server_ws.next().await.unwrap().unwrap();
                    let val: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
                    match val["type"].as_str() {
                        Some("session.update") => {
                            server_ws
                                .send(Message::Text(
                                    json!({"type": "session.updated"}).to_string().into(),
                                ))
                                .await
                                .unwrap();
                        }
                        Some("response.create") => {
                            server_ws
                                .send(Message::Text(
                                    json!({
                                        "type": "response.done",
                                        "response": {
                                            "status": "completed",
                                            "usage": {
                                                "input_tokens": 500,
                                                "output_tokens": 20,
                                                "input_token_details": { "text_tokens": 420, "audio_tokens": 80 },
                                                "output_token_details": { "text_tokens": 20, "audio_tokens": 0 }
                                            },
                                            "output": [{
                                                "type": "message",
                                                "role": "assistant",
                                                "content": [{"type": "output_text", "text": "Open liveTranscription.ts."}]
                                            }]
                                        }
                                    })
                                    .to_string()
                                    .into(),
                                ))
                                .await
                                .unwrap();
                            break;
                        }
                        _ => {}
                    }
                }
            });
            let pcm = vec![1u8; MAX_CHUNK * 2];
            let res = run_stream_case(
                client_ws,
                StreamKind::RealtimeMini,
                &pcm,
                HintDelivery::MidSession {
                    words: vec!["liveTranscription.ts".into()],
                    delay: Duration::from_millis(5),
                },
                false,
            )
            .await
            .unwrap();
            server.await.unwrap();
            assert!(res.stream_result.is_ok());
            assert_eq!(res.text, "Open liveTranscription.ts.");
            assert!(res.tap.update_sent);
            assert_eq!(res.tap.update_outcome, "accepted");
            assert!(res.tap.update_ack_ms.is_some());
            assert_eq!(res.tap.usage.as_ref().unwrap().input_audio_tokens, 80);
        }

        // 2. Deliberately invalid update with event_id: captures exact error.event_id path,
        // never stores error.message, and lets dictation complete on fake server.
        {
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            let (client_ws, mut server_ws) = tokio::join!(
                WebSocketStream::from_raw_socket(client_io, Role::Client, None),
                WebSocketStream::from_raw_socket(server_io, Role::Server, None),
            );
            let server = tokio::spawn(async move {
                let _cfg = server_ws.next().await.unwrap().unwrap();
                server_ws
                    .send(Message::Text(
                        json!({"type": "session.updated"}).to_string().into(),
                    ))
                    .await
                    .unwrap();
                loop {
                    let msg = server_ws.next().await.unwrap().unwrap();
                    let val: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
                    match val["type"].as_str() {
                        Some("session.update") => {
                            let echoed = val["event_id"].as_str().unwrap().to_owned();
                            server_ws
                                .send(Message::Text(
                                    json!({
                                        "type": "error",
                                        "event_id": "srv_evt_999",
                                        "error": {
                                            "type": "invalid_request_error",
                                            "code": "invalid_value",
                                            "param": "session.audio.input.transcription.delay",
                                            "event_id": echoed,
                                            "message": "SENSITIVE_PROVIDER_BODY_MUST_NOT_APPEAR"
                                        }
                                    })
                                    .to_string()
                                    .into(),
                                ))
                                .await
                                .unwrap();
                        }
                        Some("input_audio_buffer.commit") => {
                            server_ws
                                .send(Message::Text(
                                    json!({
                                        "type": "conversation.item.input_audio_transcription.completed",
                                        "item_id": "item-1",
                                        "transcript": "dictation survived"
                                    })
                                    .to_string()
                                    .into(),
                                ))
                                .await
                                .unwrap();
                            break;
                        }
                        _ => {}
                    }
                }
            });
            let pcm = vec![1u8; MAX_CHUNK * 2];
            let res = run_stream_case(
                client_ws,
                StreamKind::Live,
                &pcm,
                HintDelivery::InvalidMidSession {
                    event_id: streaming::SCREEN_WORDS_EVENT_ID.into(),
                    delay: Duration::from_millis(5),
                },
                false,
            )
            .await
            .unwrap();
            server.await.unwrap();
            assert!(res.stream_result.is_ok());
            assert_eq!(res.text, "dictation survived");
            assert_eq!(res.tap.update_outcome, "rejected");
            assert_eq!(res.tap.provider_errors.len(), 1);
            let err = &res.tap.provider_errors[0];
            assert_eq!(err.error_type.as_deref(), Some("invalid_request_error"));
            assert_eq!(err.code.as_deref(), Some("invalid_value"));
            assert_eq!(
                err.param.as_deref(),
                Some("session.audio.input.transcription.delay")
            );
            assert_eq!(err.echoed_event_id_paths, vec!["error.event_id"]);
            let serialized = serde_json::to_string(err).unwrap();
            assert!(!serialized.contains("SENSITIVE_PROVIDER_BODY"));
        }
    }
}
