//! Platform-independent insertion rules and result contract.
//! Command results are stable codes. The frontend owns the sentences.

// Calls must run on the platform's required thread. The target is deliberately
// opaque: each OS captures the metadata needed to validate its own destination.
pub(crate) trait DestinationAdapter {
    type Target;
    fn capture() -> Result<Self::Target, String>;
    fn verify(target: &Self::Target) -> Result<(), String>;
    fn dispatch_paste() -> Result<(), String>;
}

// Not every target returns every code. Callers name the constant instead of a sentence.
#[allow(dead_code)]
pub(crate) mod code {
    pub(crate) const PASTED: &str = "insertion_pasted";
    /// The words were pasted, but what the user had copied could not be saved first.
    pub(crate) const PASTED_CLIPBOARD_LOST: &str = "insertion_pasted_clipboard_lost";
    /// Keys may have reached the app; pasting again could repeat the words.
    pub(crate) const PASTE_UNCERTAIN: &str = "insertion_paste_uncertain";
    pub(crate) const PASTE_ALREADY_ATTEMPTED: &str = "insertion_paste_already_attempted";
    /// Nothing that takes text has the keyboard focus.
    pub(crate) const NOWHERE: &str = "insertion_nowhere_to_paste";
    /// YapYap's own window has the keyboard focus; the frontend places the words.
    pub(crate) const SELF_FOCUSED: &str = "insertion_self_focused";
    pub(crate) const FOCUS_CHANGED: &str = "insertion_focus_changed";
    pub(crate) const CARET_MOVED: &str = "insertion_caret_moved";
    /// No place is remembered for this dictation.
    pub(crate) const DESTINATION_LOST: &str = "insertion_destination_lost";
    pub(crate) const ACCESSIBILITY_DENIED: &str = "insertion_accessibility_denied";
    pub(crate) const MODIFIERS_HELD: &str = "insertion_modifiers_held";
    pub(crate) const CLIPBOARD_BUSY: &str = "insertion_clipboard_busy";
    pub(crate) const CLIPBOARD_CHANGED: &str = "insertion_clipboard_changed";
    pub(crate) const CLIPBOARD_WRITE_FAILED: &str = "insertion_clipboard_write_failed";
    pub(crate) const TEXT_INVALID: &str = "insertion_text_invalid";
    pub(crate) const APP_UNAVAILABLE: &str = "insertion_app_unavailable";
    pub(crate) const STATE_UNAVAILABLE: &str = "insertion_state_unavailable";
    pub(crate) const UNAVAILABLE: &str = "insertion_unavailable";
}

/// Dictations that may still paste. One can be finishing while the next records.
const MAX_WAITING: usize = 8;

struct Waiting<T> {
    session_id: String,
    target: T,
    paste_attempted: bool,
}

/// Where each unfinished dictation started, and whether its paste was tried.
pub(crate) struct Targets<T>(Vec<Waiting<T>>);

impl<T> Default for Targets<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Clone> Targets<T> {
    /// Remembers a place for one dictation, replacing an earlier one. A new
    /// place also clears a refused attempt, never an attempted paste's words:
    /// the caller asks for a new place only when the user asked to paste again.
    pub(crate) fn remember(&mut self, session_id: String, target: T) {
        self.forget(&session_id);
        if self.0.len() >= MAX_WAITING {
            self.0.remove(0);
        }
        self.0.push(Waiting {
            session_id,
            target,
            paste_attempted: false,
        });
    }

    pub(crate) fn forget(&mut self, session_id: &str) {
        self.0.retain(|item| item.session_id != session_id);
    }

    /// The remembered place, if its one paste hasn't been tried yet.
    pub(crate) fn pending(&self, session_id: &str) -> Result<T, String> {
        let item = self
            .0
            .iter()
            .find(|item| item.session_id == session_id)
            .ok_or(code::DESTINATION_LOST)?;
        if item.paste_attempted {
            return Err(code::PASTE_ALREADY_ATTEMPTED.into());
        }
        Ok(item.target.clone())
    }

    /// Marks the paste as tried, immediately before the keys are sent.
    pub(crate) fn claim(&mut self, session_id: &str) -> Result<(), String> {
        let item = self
            .0
            .iter_mut()
            .find(|item| item.session_id == session_id)
            .ok_or(code::DESTINATION_LOST)?;
        if item.paste_attempted {
            return Err(code::PASTE_ALREADY_ATTEMPTED.into());
        }
        item.paste_attempted = true;
        Ok(())
    }

    /// Our own paste moves the caret for dictations still waiting in the same
    /// field; `follow` updates the ones it recognizes.
    pub(crate) fn follow(&mut self, mut follow: impl FnMut(&mut T)) {
        for item in self.0.iter_mut().filter(|item| !item.paste_attempted) {
            follow(&mut item.target);
        }
    }
}

/// What was on the clipboard before our words. A clipboard that cannot be
/// saved never blocks a paste; `lost` lets the result say so.
#[derive(Clone, Default)]
pub(crate) struct Backup<S> {
    pub(crate) contents: S,
    pub(crate) lost: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsertionResult {
    /// True once keys may have reached the app: the words must not be pasted
    /// again without the user asking.
    pub(crate) paste_attempted: bool,
    pub(crate) paste_sent: bool,
    pub(crate) message: String,
}

impl InsertionResult {
    pub(crate) fn refused(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            paste_attempted: message == code::PASTE_ALREADY_ATTEMPTED,
            paste_sent: false,
            message,
        }
    }

    pub(crate) fn attempted(paste: Result<(), String>, clipboard_lost: bool) -> Self {
        let sent = paste.is_ok();
        Self {
            paste_attempted: true,
            paste_sent: sent,
            message: match (sent, clipboard_lost) {
                (true, false) => code::PASTED,
                (true, true) => code::PASTED_CLIPBOARD_LOST,
                (false, _) => code::PASTE_UNCERTAIN,
            }
            .into(),
        }
    }
}

pub(crate) fn validate_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.contains('\0') || text.len() > 1024 * 1024 {
        return Err(code::TEXT_INVALID.into());
    }
    Ok(())
}

/// Chinese and Japanese are written without spaces, unlike Korean.
fn written_without_spaces(character: char) -> bool {
    matches!(character,
        '\u{2e80}'..='\u{312f}' | '\u{3190}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}')
}

/// The words with a space in front, if they would otherwise stick to what is
/// in front of the cursor. `before` is None where the app doesn't say.
/// `apartFrom` in src/format.ts does the same for YapYap's own text boxes.
pub(crate) fn apart_from(before: Option<char>, words: &str) -> String {
    let ends = |c: char| c.is_alphanumeric() || ".,;:!?…)]}%”’»".contains(c);
    let starts = |c: char| c.is_alphanumeric() || "([{“‘«\"'".contains(c);
    let apart = match (before, words.chars().next()) {
        (Some(before), Some(first)) => {
            ends(before)
                && starts(first)
                && !written_without_spaces(before)
                && !written_without_spaces(first)
        }
        _ => false,
    };
    format!("{}{words}", if apart { " " } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_dictation_pastes_at_most_once_at_its_own_place() {
        let mut targets = Targets::default();
        targets.remember("first".into(), 1);
        targets.remember("second".into(), 2);
        assert_eq!(targets.pending("first"), Ok(1));
        assert_eq!(targets.pending("second"), Ok(2));
        assert_eq!(
            targets.pending("stale").unwrap_err(),
            code::DESTINATION_LOST
        );
        assert_eq!(targets.claim("stale").unwrap_err(), code::DESTINATION_LOST);
        assert!(targets.claim("first").is_ok());
        for result in [targets.claim("first"), targets.pending("first").map(|_| ())] {
            assert_eq!(result.unwrap_err(), code::PASTE_ALREADY_ATTEMPTED);
        }
        assert!(targets.claim("second").is_ok());
        targets.forget("second");
        assert_eq!(targets.claim("second").unwrap_err(), code::DESTINATION_LOST);
        // The user asking to paste again is a new place, and so a new paste.
        targets.remember("first".into(), 3);
        assert_eq!(targets.pending("first"), Ok(3));
        assert!(targets.claim("first").is_ok());
    }

    #[test]
    fn remembered_places_are_bounded_and_follow_our_own_paste() {
        let mut targets = Targets::default();
        for index in 0..MAX_WAITING + 2 {
            targets.remember(index.to_string(), index);
        }
        assert_eq!(targets.0.len(), MAX_WAITING);
        assert!(targets.pending("1").is_err());
        targets.claim("2").unwrap();
        targets.follow(|target| *target += 100);
        assert_eq!(targets.pending("3"), Ok(103));
        // A place whose paste was tried is history and stays as it was.
        assert_eq!(targets.0[0].target, 2);
    }

    #[test]
    fn uncertain_paste_is_never_a_refusal_and_a_lost_clipboard_is_said() {
        let result = InsertionResult::attempted(Err("failed".into()), false);
        assert!(result.paste_attempted && !result.paste_sent);
        assert_eq!(result.message, code::PASTE_UNCERTAIN);
        let result = InsertionResult::attempted(Ok(()), true);
        assert!(result.paste_attempted && result.paste_sent);
        assert_eq!(result.message, code::PASTED_CLIPBOARD_LOST);
        assert_eq!(
            InsertionResult::attempted(Ok(()), false).message,
            code::PASTED
        );
        assert!(!InsertionResult::refused(code::FOCUS_CHANGED).paste_attempted);
        assert!(InsertionResult::refused(code::PASTE_ALREADY_ATTEMPTED).paste_attempted);
        assert_eq!(
            serde_json::to_value(InsertionResult::refused(code::NOWHERE)).unwrap(),
            serde_json::json!({"pasteAttempted": false, "pasteSent": false, "message": "insertion_nowhere_to_paste"})
        );
    }

    #[test]
    fn words_get_a_space_only_where_they_would_stick_to_others() {
        for (before, words, expected) in [
            (None, "Hello", "Hello"),
            (Some('.'), "Second one.", " Second one."),
            (Some('a'), "word", " word"),
            (Some('é'), "Été", " Été"),
            (Some(')'), "(more)", " (more)"),
            (Some('한'), "국어", " 국어"),
            // Already apart, or meant to stick.
            (Some(' '), "Hello", "Hello"),
            (Some('\n'), "Hello", "Hello"),
            (Some('('), "Hello", "Hello"),
            (Some('"'), "Hello", "Hello"),
            (Some('@'), "sam", "sam"),
            (Some('/'), "usr", "usr"),
            (Some('a'), ", and", ", and"),
            (Some('a'), "\nNew line", "\nNew line"),
            // Chinese and Japanese don't use spaces.
            (Some('。'), "你好", "你好"),
            (Some('.'), "你好", "你好"),
            (Some('好'), "Hello", "Hello"),
            (Some('す'), "はい", "はい"),
        ] {
            assert_eq!(apart_from(before, words), expected, "after {before:?}");
        }
    }

    #[test]
    fn text_payload_preserves_unicode_and_rejects_clipboard_truncation() {
        assert!(validate_text(
            "你好 😀\nhttps://example.com?q=2\nsrc/main.ts AS5047P user_id 12.50"
        )
        .is_ok());
        for text in ["", "  ", "hello\0hidden"] {
            assert_eq!(validate_text(text).unwrap_err(), code::TEXT_INVALID);
        }
        assert!(validate_text(&"a".repeat(1024 * 1024 + 1)).is_err());
    }
}
