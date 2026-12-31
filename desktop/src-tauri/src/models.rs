//! Compiled OpenAI model ids. Model changes ship in a new binary via release/auto-update.

pub const FINAL_STT: &str = "gpt-transcribe";
pub const LIVE_STT: &str = "gpt-live-transcribe";
pub const CLEANUP: &str = "gpt-6-luna";
/// Default single-step speech model; `REALTIME` is selectable in YapYap Dev only.
pub const REALTIME_MINI: &str = "gpt-realtime-2.1-mini";
pub const REALTIME: &str = "gpt-realtime-2.1";
