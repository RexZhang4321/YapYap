# Single-Model Dictation Pipeline Benchmark (HAN-67)

## Goal

Evaluate whether a single audio-native model that listens to speech and directly returns cleaned dictation text can replace YapYap's current two-stage pipeline (`gpt-live-transcribe` / `gpt-transcribe` + `gpt-6-luna` Fast cleanup), reducing release-to-paste latency without excessive cost or accuracy regressions.

## Method

### Harness & Privacy Rules

- Implemented as an opt-in `#[ignore]` Tokio multi-thread test (`pipeline_benchmark::tests::pipeline_benchmark`) in `desktop/src-tauri/src/pipeline_benchmark.rs`.
- Reads the saved OpenAI API key exclusively via `crate::credentials::with_api_key`; never logs, echoes, or writes the key, request headers, or provider error bodies. Sends only `Authorization: Bearer <key>` (no user-identifying headers such as `OpenAI-Safety-Identifier`).
- Synthetic fixture text comes from `desktop/scripts/fixtures/pipeline-benchmark-samples.json` (14 entries: 3 short plain, 2 medium with fillers/stutters including one ~25 s sample, 2 self-corrections, 1 numbers/dates/email, 1 names, 4 coding, 1 Chinese with English tech terms) and `desktop/scripts/fixtures/pipeline-benchmark-terms.json` (the 64 production keywords from `personalization/coding_terms.rs`, leaving some coding sample terms deliberately unlisted).
- Cached 24 kHz mono PCM16 audio (`<id>.pcm`) lives outside the repository in `YAPYAP_BENCH_AUDIO`. Missing fixture audio is generated once via `POST /v1/audio/speech` (`gpt-4o-mini-tts`, `response_format: "pcm"`).
- Any extra `<id>.wav` (24 kHz mono PCM16) placed in `YAPYAP_BENCH_AUDIO` is also benchmarked as own-voice audio, with accuracy fields omitted and **zero transcript/final text written to JSONL or console output**.
- Appends to `YAPYAP_BENCH_OUT` if it already exists, tagging every JSONL line with a UTC `run_id` start timestamp.
- Enforces a hard spending cap via `YAPYAP_BENCH_MAX_USD` (default `1.50`), tracking running estimated cost across TTS synthesis and all runs (using a cautious audio-length estimate when a failed run reports no usage) and stopping cleanly before exceeding the cap.

### Arms Compared

All streaming arms open and configure a fresh WebSocket before audio begins (`setup_ms` measured separately) to match YapYap's pre-warmed connection model, then stream 200 ms (9,600-byte) chunks on a drift-free real-time clock. **Time zero** is the moment the final chunk is sent and the turn is committed (shortcut release). Arms run interleaved per sample across rounds (with deterministic per-sample arm rotation) so network drift is shared, and a failed run never aborts subsequent runs.

| Arm | Transport & Model | Configuration | Post-processing |
| :--- | :--- | :--- | :--- |
| `live_low` | WS `/v1/realtime?intent=transcription` (`gpt-live-transcribe`) | `delay: "low"`, `turn_detection: null`, 24 kHz PCM16 | Always `cleanup_transcript(text, "general")` (`gpt-6-luna` Fast) |
| `live_low_terms` | Same as `live_low` (coding samples only) | Adds `"assistant"` profile `prompt` and 64 production `keywords` from fixture | Always `cleanup_transcript(text, "general")` |
| `live_high` | Same as `live_low` | `delay: "high"`, `turn_detection: null` | Always `cleanup_transcript(text, "general")` |
| `wav` | HTTPS `/v1/audio/transcriptions` (`gpt-transcribe`) | Whole-recording 24 kHz mono WAV upload | Always `cleanup_transcript(text, "general")` |
| `realtime_mini` | WS `/v1/realtime?model=gpt-realtime-2.1-mini` | `session.type: "realtime"`, `output_modalities: ["text"]`, `reasoning.effort: "minimal"`, `turn_detection: null`, dictation cleanup instructions; `commit` + `response.create` at time zero | None (single model) |
| `realtime_full` | WS `/v1/realtime?model=gpt-realtime-2.1` | Same as `realtime_mini` | None (single model) |
| `gpt_live` | WS `/v1/live/sessions` (`gpt-live-1.2`) | `session.start` + `delegation: { type: "client" }`, 24 kHz PCM16, dictation cleanup instructions; real-time silence appended after time zero until 3 s of output-transcript quiet (60 s cap); output audio discarded; graceful `session.close` -> `session.closed`. Silent turns still record input transcript, timing, `usage_seconds`, and cost with `error: "gpt_live_no_output"`. | None (single model) |

### Metrics & Pricing Basis (2026-12-30)

- **Latency:** `setup_ms`, `transcript_ms`, `cleanup_ms`, `first_text_ms`, `total_ms` (all relative to time zero except `setup_ms` and `cleanup_ms`), and `stable_ms` on live arms (first timestamp relative to time zero where accumulated live deltas match the completed live transcript ignoring case, spacing, and punctuation; may be negative).
- **Accuracy:** Word Error Rate (`wer`, character error rate for `zh`, case- and punctuation-insensitive) against `intended`; exact case-sensitive term hit rate (`terms_found / terms_expected`), split into `listed_terms_found/expected` vs `unlisted_terms_found/expected` on coding samples for every arm; plus pre-cleanup `transcript_wer` and `transcript_terms_found/expected` on live and `wav` arms.
- **Cost (published OpenAI rates as of `2026-12-30`):**
  - `gpt-4o-mini-tts`: `$0.60 / 1M` text input tokens, `$12.00 / 1M` audio output tokens (~20 tok/s)
  - `gpt-live-transcribe`: `$0.017 / min`
  - `gpt-transcribe`: `$0.0045 / min`
  - `gpt-6-luna` (Fast, short context): `$0.20 / 1M` input tokens, `$1.00 / 1M` output tokens
  - `gpt-realtime-2.1-mini`: text `$0.60 / $0.06 cached / $2.40 out`, audio `$10.00 / $0.30 cached / $20.00 out` per 1M tokens (from `response.usage`)
  - `gpt-realtime-2.1`: text `$4.00 / $0.40 cached / $24.00 out`, audio `$32.00 / $0.40 cached / $64.00 out` per 1M tokens (from `response.usage`)
  - `gpt-live-1.2`: `$0.05 / min` active audio (from `session.closed` `usage.seconds`)

### How to Run (PowerShell)

**Trial (1 sample `short-01`, 1 round, all arms):**

```powershell
$env:YAPYAP_BENCH_AUDIO = "$env:TEMP\yapyap-bench-audio"
$env:YAPYAP_BENCH_OUT = "$env:TEMP\yapyap-bench-results.jsonl"
$env:YAPYAP_BENCH_SAMPLES = "short-01"
$env:YAPYAP_BENCH_ROUNDS = "1"
$env:YAPYAP_BENCH_MAX_USD = "0.25"
Remove-Item Env:YAPYAP_BENCH_ARMS -ErrorAction SilentlyContinue
cargo test --manifest-path desktop\src-tauri\Cargo.toml --lib --locked pipeline_benchmark::tests::pipeline_benchmark -- --exact --ignored --nocapture
```

**Full run (all 14 samples, 2 rounds, all arms):**

```powershell
$env:YAPYAP_BENCH_AUDIO = "$env:TEMP\yapyap-bench-audio"
$env:YAPYAP_BENCH_OUT = "$env:TEMP\yapyap-bench-results.jsonl"
Remove-Item Env:YAPYAP_BENCH_SAMPLES, Env:YAPYAP_BENCH_ARMS -ErrorAction SilentlyContinue
$env:YAPYAP_BENCH_ROUNDS = "2"
$env:YAPYAP_BENCH_MAX_USD = "1.50"
cargo test --manifest-path desktop\src-tauri\Cargo.toml --lib --locked pipeline_benchmark::tests::pipeline_benchmark -- --exact --ignored --nocapture
```

## Results

*(Pending execution — fill in after running the opt-in benchmark.)*

| Arm | Ok / N | Median `total_ms` | Worst `total_ms` | Median `cleanup_ms` | Median WER | Terms found | Listed / Unlisted | Cost / audio min |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `live_low` | | | | | | | | |
| `live_low_terms` | | | | | | | | |
| `live_high` | | | | | | | | |
| `wav` | | | | | | | | |
| `realtime_mini` | | | | | | | | |
| `realtime_full` | | | | | | | | |
| `gpt_live` | | | | | | | | |
