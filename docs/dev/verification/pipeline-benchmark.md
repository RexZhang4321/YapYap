# Single-Model Dictation Pipeline Benchmark (HAN-67)

## Goal

Evaluate whether a single audio-native model that listens to speech and directly returns cleaned dictation text can replace YapYap's current two-stage pipeline (`gpt-live-transcribe` / `gpt-transcribe` + `gpt-6-luna` Fast cleanup), reducing release-to-paste latency without excessive cost or accuracy regressions.

## Method

### Harness & Privacy Rules

- Implemented as an opt-in `#[ignore]` Tokio multi-thread test (`pipeline_benchmark::tests::pipeline_benchmark`) in `desktop/src-tauri/src/pipeline_benchmark.rs`.
- Reads the saved OpenAI API key exclusively via `crate::credentials::with_api_key`; never logs, echoes, or writes the key, request headers, or provider error bodies. Sends only `Authorization: Bearer <key>` (no user-identifying headers such as `OpenAI-Safety-Identifier`).
- Synthetic fixture text comes from `desktop/scripts/fixtures/pipeline-benchmark-samples.json` (27 entries: 14 Round 1 entries covering short plain, medium/long fillers, corrections, numbers/dates/email, names, coding, and Chinese code-switching; plus 13 Round 2 entries covering 11 `instruction` prompts and 2 additional self-corrections) and `desktop/scripts/fixtures/pipeline-benchmark-terms.json` (the 64 production keywords from `personalization/coding_terms.rs`, leaving some coding sample terms deliberately unlisted).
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
| `realtime_mini` | WS `/v1/realtime?model=gpt-realtime-2.1-mini` | `session.type: "realtime"`, `output_modalities: ["text"]`, `reasoning.effort: "minimal"`, `turn_detection: null`, v1 dictation instructions; `commit` + `response.create` at time zero | None (single model) |
| `realtime_full` | WS `/v1/realtime?model=gpt-realtime-2.1` | Same as `realtime_mini` | None (single model) |
| `realtime_mini_v2` | WS `/v1/realtime?model=gpt-realtime-2.1-mini` | Same transport/model as `realtime_mini`, with firmer v2 verbatim-transcriber instructions + 64-term spelling hints on `coding` and `instruction` samples | None (single model) |
| `realtime_full_v2` | WS `/v1/realtime?model=gpt-realtime-2.1` | Same as `realtime_mini_v2` | None (single model) |
| `gpt_live` | WS `/v1/live/sessions` (`gpt-live-1.2`) | `session.start` + `delegation: { type: "client" }`, 24 kHz PCM16, dictation cleanup instructions; real-time silence appended after time zero until 3 s of output-transcript quiet (60 s cap); output audio discarded; graceful `session.close` -> `session.closed`. Silent turns still record input transcript, timing, `usage_seconds`, and cost with `error: "gpt_live_no_output"`. | None (single model) |

### Metrics & Pricing Basis (2026-12-30)

- **Latency:** `setup_ms`, `transcript_ms`, `cleanup_ms`, `first_text_ms`, `total_ms` (all relative to time zero except `setup_ms` and `cleanup_ms`), and `stable_ms` on live arms (first timestamp relative to time zero where accumulated live deltas match the completed live transcript ignoring case, spacing, and punctuation; may be negative).
- **Accuracy:** Word Error Rate (`wer`, character error rate for `zh`, case- and punctuation-insensitive) against `intended`; exact case-sensitive term hit rate (`terms_found / terms_expected`), split into `listed_terms_found/expected` vs `unlisted_terms_found/expected` on coding samples for every arm; pre-cleanup `transcript_wer` and `transcript_terms_found/expected` on live and `wav` arms; and `answered` (`wer > 0.6` or normalized token length > 2× `intended`) on `instruction` samples to detect when a conversational model answers/executes instead of transcribing.
- **Cost (published OpenAI rates as of `2026-12-30`):**
  - `gpt-4o-mini-tts`: `$0.60 / 1M` text input tokens, `$12.00 / 1M` audio output tokens (~20 tok/s)
  - `gpt-live-transcribe`: `$0.017 / min`
  - `gpt-transcribe`: `$0.0045 / min`
  - `gpt-6-luna` (Fast, short context): `$0.20 / 1M` input tokens, `$1.00 / 1M` output tokens
  - `gpt-realtime-2.1-mini`: text `$0.60 / $0.06 cached / $2.40 out`, audio `$10.00 / $0.30 cached / $20.00 out` per 1M tokens (from `response.usage`)
  - `gpt-realtime-2.1`: text `$4.00 / $0.40 cached / $24.00 out`, audio `$32.00 / $0.40 cached / $64.00 out` per 1M tokens (from `response.usage`)
  - `gpt-live-1.2`: `$0.05 / min` active audio (from `session.closed` `usage.seconds`)

## Round 1 Results (2026-12-30)

Ran on the initial 14 synthetic recordings (2 rounds each = 176 total runs, 0 errors, `$0.8378` arm spend + ~$0.032 one-time TTS generation ≈ **`$0.87`** total). The six JSONL shards (`g1.jsonl`–`g6.jsonl`) ran concurrently at the same time on one PC, split by sample (`g1`: `filler-long-02`; `g2`: `code-01,code-02`; `g3`: `code-03,code-04`; `g4`: `short-01,filler-01,names-01`; `g5`: `short-02,correction-01,correction-02`; `g6`: `short-03,entities-01,zh-01`).

| Arm | Ok / N | Median `total_ms` | Worst `total_ms` | Median `cleanup_ms` | Median WER (Mean WER) | Terms found | Listed / Unlisted | Cost / audio min |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `live_low` | 28/28 | 1224 | 2024 | 615 | 0.0% (13.2%) | 37/60 (61.7%) | 16/22 \| 7/12 | $0.0177/min |
| `live_low_terms` | 8/8 | 1393 | 2938 | 700 | 0.0% (7.8%) | 29/34 (85.3%) | 19/22 \| 10/12 | $0.0177/min |
| `live_high` | 28/28 | 1342 | 3316 | 611 | 0.0% (12.1%) | 41/60 (68.3%) | 17/22 \| 8/12 | $0.0177/min |
| `wav` | 28/28 | 1236 | 2782 | 612 | 0.0% (11.3%) | 43/60 (71.7%) | 17/22 \| 10/12 | $0.0052/min |
| `realtime_mini` | 28/28 | 536 | 949 | - | 0.0% (11.1%) | 51/60 (85.0%) | 19/22 \| 10/12 | $0.0071/min |
| `realtime_full` | 28/28 | 672 | 1065 | - | 0.0% (2.2%) | 58/60 (96.7%) | 20/22 \| 12/12 | $0.0324/min |
| `gpt_live` | 28/28 | 7846 | 19511 | - | 0.0% (7.4%) | 49/60 (81.7%) | 18/22 \| 10/12 | $0.1008/min |

Because YapYap only runs cleanup when needed (`decideCleanup` in `desktop/src/autoDecision.ts`), applying the app's own rule to the recorded `live_low` transcripts yields the effective baseline wait time today:

| | Median wait | 90% within | Worst |
|---|---:|---:|---:|
| Today (`live_low`, cleanup in 13 of 28 runs) | 836 ms | 1289 ms | 1867 ms |
| – without cleanup / with cleanup | 667 / 1118 ms | | |

### Round 1 Observations

- **`gpt-live-1.2` is ruled out:** median wait was 7,846 ms (worst 19,511 ms) at `$0.1008/min`, making it far too slow and expensive for dictation.
- **Realtime text-only arms (`realtime_mini`, `realtime_full`) cut latency substantially** (536 ms and 672 ms median vs. 836 ms today with conditional cleanup or 1,224 ms with forced cleanup) and achieved the highest term accuracy (`51/60` and `58/60`) without any spelling hints. `realtime_mini` (`$0.0071/min`) was also less than half the cost of `live_low` (`$0.0177/min`).
- **Self-corrections:** `realtime_mini` left retracted text in on several correction runs (`correction-01` round 1 kept `"Tuesday. Sorry,"`, `correction-02` round 1 kept `"the release is blocked until next week. It ships Friday. Actually, make that"`, and `code-04` round 2 kept `"useCallback. No, wait,"`). `realtime_full` resolved all self-corrections cleanly.
- **Spoken numbers, dates, currency, and email (`entities-01`):** `live_low`, `live_high`, and `wav` left spoken numbers, currency, dates, and the email address as words (`"four eight two nine for one thousand four hundred eighty dollars and fifty cents by November fourteenth twenty twenty-six to billing at northstar dot io"`), even after cleanup, whereas `realtime_mini` and `realtime_full` wrote `4829`, `$1,480.50`, `November 14, 2026`, and `billing@northstar.io`.
- **Coding hints (`code-02`):** `live_low` without hints misheard `Tauri`, `tokio`, and `serde_json` (`"Towry"`, `"Tokyo"`, `"SuriJSON"` / `"Suri-Jason"`), whereas `live_low_terms` with the 64-term hints recognized `Tauri`, `Tokio`, and `serde_json` accurately (scoring 4/5 exact terms vs. 1–2/5 without hints; only `Tokio` capitalization differed).
- **Remaining risk for Round 2:** Round 1 did not test whether conversational Realtime models answer or execute dictated questions/instructions instead of transcribing them, nor did Realtime arms receive the 64-term spelling hints.

## Round 2 Results

*(Pending execution — run `realtime_mini_v2,realtime_full_v2` on all 27 samples plus `realtime_mini,realtime_full` on the 13 new samples, 2 rounds each.)*

| Arm | Ok / N | Median `total_ms` | Worst `total_ms` | Median WER | Terms found | Listed / Unlisted | Answered | Cost / audio min |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `realtime_mini` (new 13) | | | | | | | | |
| `realtime_full` (new 13) | | | | | | | | |
| `realtime_mini_v2` (all 27) | | | | | | | | |
| `realtime_full_v2` (all 27) | | | | | | | | |

## Decision

Pending round 2.
