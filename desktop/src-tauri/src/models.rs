//! Compiled OpenAI model ids. Model changes ship in a new binary via release/auto-update.

pub const FINAL_STT: &str = "gpt-transcribe";
pub const LIVE_STT: &str = "gpt-live-transcribe";
pub const CLEANUP: &str = "gpt-6-luna";
/// Dev-build-only single-step speech models selectable from Settings › Dev.
pub const REALTIME_MINI: &str = "gpt-realtime-2.1-mini";
pub const REALTIME: &str = "gpt-realtime-2.1";
