//! Fail-closed stub for platforms without a native screen-text reader.
use super::{FocusedRead, NodeInfo, NodeKind, ReadOptions, ScreenTextSource};
use std::time::Instant;

pub(crate) struct NativeSource;

impl NativeSource {
    #[allow(dead_code)] // Step 1 (HAN-69): called by `read_visible_text` in Step 2.
    pub(crate) fn new(_options: &ReadOptions) -> Option<Self> {
        None
    }
}

impl ScreenTextSource for NativeSource {
    type Node = ();

    fn has_permission(&self) -> bool {
        false
    }

    fn app_id(&self) -> Option<String> {
        None
    }

    fn is_shell_or_desktop(&self) -> bool {
        false
    }

    fn still_frontmost(&self) -> bool {
        false
    }

    fn prepare_for_walk(&mut self, _options: &ReadOptions, _wake_deadline: Instant) {}

    fn read_focused(&mut self, _max_chars: usize, _deadline: Instant) -> FocusedRead {
        FocusedRead::Unavailable
    }

    fn content_root(&mut self, _deadline: Instant) -> Option<()> {
        None
    }

    fn inspect_node(
        &mut self,
        _node: &(),
        _is_root: bool,
        _remaining_chars: usize,
        _deadline: Instant,
    ) -> NodeInfo {
        NodeInfo::skip(NodeKind::SecureOrUnknown)
    }

    fn children(
        &mut self,
        _node: &(),
        _max_children: usize,
        _deadline: Instant,
    ) -> (Vec<()>, bool) {
        (Vec::new(), false)
    }
}
