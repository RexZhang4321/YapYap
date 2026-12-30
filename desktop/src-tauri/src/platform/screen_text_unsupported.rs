//! Fail-closed stub for platforms without a native screen-text reader.
use super::{FocusedRead, ReadOptions, ScreenTextSource, TextCollector};
use std::time::Instant;

pub(crate) struct NativeSource;

impl NativeSource {
    #[allow(dead_code)] // Step 1 (HAN-69): called by `read_visible_text` in Step 2.
    pub(crate) fn new(_options: &ReadOptions) -> Option<Self> {
        None
    }
}

impl ScreenTextSource for NativeSource {
    fn has_permission(&self) -> bool {
        false
    }

    fn app_id(&self) -> Option<String> {
        None
    }

    fn read_focused(&mut self, _max_chars: usize, _deadline: Instant) -> FocusedRead {
        FocusedRead::Unavailable
    }

    fn walk_window(&mut self, _options: &ReadOptions, _deadline: Instant, _sink: &TextCollector) {}
}
