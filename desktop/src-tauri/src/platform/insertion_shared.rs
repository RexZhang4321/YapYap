//! Platform-independent insertion safety rules and result contract.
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
    pub(crate) const TEXT_INVALID: &str = "insertion_text_invalid";
    pub(crate) const DESTINATION_LOST: &str = "insertion_destination_lost";
    pub(crate) const PASTE_ALREADY_ATTEMPTED: &str = "insertion_paste_already_attempted";
    pub(crate) const PASTE_SENT_RESTORED: &str = "insertion_paste_sent_restored";
    pub(crate) const PASTE_SENT_PRESERVED: &str = "insertion_paste_sent_preserved";
    pub(crate) const PASTE_SENT_RESTORE_PENDING: &str = "insertion_paste_sent_restore_pending";
    pub(crate) const PASTE_UNCERTAIN: &str = "insertion_paste_uncertain";
    pub(crate) const STATE_UNAVAILABLE: &str = "insertion_state_unavailable";
    pub(crate) const CLIPBOARD_RESTORE_BEFORE_ATTEMPT: &str =
        "insertion_clipboard_restore_before_attempt";
    pub(crate) const CLIPBOARD_RESTORE_BEFORE_DICTATION: &str =
        "insertion_clipboard_restore_before_dictation";
    pub(crate) const CLIPBOARD_RESTORE_BEFORE_COPY: &str =
        "insertion_clipboard_restore_before_copy";
    pub(crate) const CLIPBOARD_RESTORE_BEFORE_INSERT: &str =
        "insertion_clipboard_restore_before_insert";
    pub(crate) const MODIFIERS_HELD: &str = "insertion_modifiers_held";
    pub(crate) const MODIFIERS_CHANGED: &str = "insertion_modifiers_changed";
    pub(crate) const FOCUS_CHANGED: &str = "insertion_focus_changed";
    pub(crate) const POINTER_MOVED: &str = "insertion_pointer_moved";
    pub(crate) const CARET_MOVED: &str = "insertion_caret_moved";
    pub(crate) const CLIPBOARD_CHANGED: &str = "insertion_clipboard_changed";
    pub(crate) const CLIPBOARD_BACKUP_MISSING: &str = "insertion_clipboard_backup_missing";
    pub(crate) const DESTINATION_UNAVAILABLE: &str = "insertion_destination_unavailable";
    pub(crate) const TARGET_MISSING: &str = "insertion_target_missing";
    pub(crate) const TARGET_CAPTURED: &str = "insertion_target_captured";
    pub(crate) const CLIPBOARD_RESTORED: &str = "insertion_clipboard_restored";
    pub(crate) const POINTER_UNREADABLE: &str = "insertion_pointer_unreadable";
    pub(crate) const UNAVAILABLE: &str = "insertion_unavailable";
    pub(crate) const RESTORE_PENDING_SUFFIX: &str = "+insertion_restore_pending";
    pub(crate) const REPLACE_EXPLICITLY_SUFFIX: &str = "+insertion_replace_explicitly";
    pub(crate) const ACCESSIBILITY_DENIED: &str = "insertion_accessibility_denied";
    pub(crate) const DESTINATION_INFO_UNAVAILABLE: &str = "insertion_destination_info_unavailable";
    pub(crate) const APP_UNAVAILABLE: &str = "insertion_app_unavailable";
    pub(crate) const ATTRIBUTE_UNAVAILABLE: &str = "insertion_attribute_unavailable";
    pub(crate) const FOCUS_UNIDENTIFIABLE: &str = "insertion_focus_unidentifiable";
    pub(crate) const FOREGROUND_MISSING: &str = "insertion_foreground_missing";
    pub(crate) const SELF_FOCUSED: &str = "insertion_self_focused";
    pub(crate) const SELECTION_UNAVAILABLE: &str = "insertion_selection_unavailable";
    pub(crate) const CLIPBOARD_FORMAT_UNREADABLE: &str = "insertion_clipboard_format_unreadable";
    pub(crate) const CLIPBOARD_NOT_BACKUPABLE: &str = "insertion_clipboard_not_backupable";
    pub(crate) const CLIPBOARD_TOO_MANY_ITEMS: &str = "insertion_clipboard_too_many_items";
    pub(crate) const CLIPBOARD_FORMATS_UNSAFE: &str = "insertion_clipboard_formats_unsafe";
    pub(crate) const CLIPBOARD_FILE_PROMISE: &str = "insertion_clipboard_file_promise";
    pub(crate) const CLIPBOARD_FORMAT_BACKUP_FAILED: &str =
        "insertion_clipboard_format_backup_failed";
    pub(crate) const CLIPBOARD_ACCESS_DENIED: &str = "insertion_clipboard_access_denied";
    pub(crate) const CLIPBOARD_ACCESS_WITHHELD: &str = "insertion_clipboard_access_withheld";
    pub(crate) const CLIPBOARD_TOO_LARGE: &str = "insertion_clipboard_too_large";
    pub(crate) const CLIPBOARD_CHANGED_DURING_BACKUP: &str =
        "insertion_clipboard_changed_during_backup";
    pub(crate) const CLIPBOARD_FORMAT_PREPARE_FAILED: &str =
        "insertion_clipboard_format_prepare_failed";
    pub(crate) const CLIPBOARD_WRITE_FAILED: &str = "insertion_clipboard_write_failed";
    pub(crate) const CLIPBOARD_FORMAT_BYTES_UNAVAILABLE: &str =
        "insertion_clipboard_format_bytes_unavailable";
    pub(crate) const CLIPBOARD_BUSY: &str = "insertion_clipboard_busy";
    pub(crate) const TEXT_COPIED: &str = "insertion_text_copied";
    pub(crate) const TEXT_COPIED_WITHOUT_BACKUP: &str = "insertion_text_copied_without_backup";
    pub(crate) const CLIPBOARD_FORMATS_UNENUMERATED: &str =
        "insertion_clipboard_formats_unenumerated";
    pub(crate) const CLIPBOARD_TOO_MANY_FORMATS: &str = "insertion_clipboard_too_many_formats";
    pub(crate) const CLIPBOARD_FORMAT_HANDLE: &str = "insertion_clipboard_format_handle";
    pub(crate) const CLIPBOARD_FORMAT_UNSUPPORTED: &str = "insertion_clipboard_format_unsupported";
    pub(crate) const CLIPBOARD_RESTORE_ALLOC_FAILED: &str =
        "insertion_clipboard_restore_alloc_failed";
    pub(crate) const CLIPBOARD_RESTORE_CLEAR_FAILED: &str =
        "insertion_clipboard_restore_clear_failed";
    pub(crate) const CLIPBOARD_FORMAT_RESTORE_FAILED: &str =
        "insertion_clipboard_format_restore_failed";
    pub(crate) const CLIPBOARD_ALLOC_FAILED: &str = "insertion_clipboard_alloc_failed";
    pub(crate) const CLIPBOARD_CLEAR_FAILED: &str = "insertion_clipboard_clear_failed";
    pub(crate) const CLIPBOARD_TEXT_FAILED: &str = "insertion_clipboard_text_failed";
    pub(crate) const PASTE_REJECTED: &str = "insertion_paste_rejected";
    pub(crate) const APP_WINDOW_UNAVAILABLE: &str = "insertion_app_window_unavailable";
    pub(crate) const TRANSCRIPT_COPIED: &str = "insertion_transcript_copied";
    pub(crate) const TRANSCRIPT_COPIED_WITHOUT_BACKUP: &str =
        "insertion_transcript_copied_without_backup";
    pub(crate) const TEST_TEXT_COPIED: &str = "insertion_test_text_copied";
    pub(crate) const TEST_TEXT_COPIED_WITHOUT_BACKUP: &str =
        "insertion_test_text_copied_without_backup";
}

// Used by the platform adapters, which are not compiled on every host.
#[allow(dead_code)]
pub(crate) fn with_restore_pending(code: &str) -> String {
    format!("{code}{}", code::RESTORE_PENDING_SUFFIX)
}

#[allow(dead_code)]
pub(crate) fn with_replace_explicitly(code: String) -> String {
    format!("{code}{}", code::REPLACE_EXPLICITLY_SUFFIX)
}

pub(crate) struct DictationTarget<T> {
    pub(crate) session_id: String,
    pub(crate) target: T,
    pub(crate) paste_attempted: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsertionResult {
    pub(crate) paste_attempted: bool,
    pub(crate) paste_sent: bool,
    pub(crate) clipboard_restored: bool,
    pub(crate) message: String,
}

impl InsertionResult {
    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Self {
            paste_attempted: false,
            paste_sent: false,
            clipboard_restored: false,
            message: message.into(),
        }
    }
}

pub(crate) fn validate_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.contains('\0') || text.len() > 1024 * 1024 {
        return Err(code::TEXT_INVALID.into());
    }
    Ok(())
}

pub(crate) fn claim_paste<T>(
    dictation: &mut Option<DictationTarget<T>>,
    session_id: &str,
) -> Result<(), String> {
    let captured = dictation
        .as_mut()
        .filter(|item| item.session_id == session_id)
        .ok_or(code::DESTINATION_LOST.to_string())?;
    if captured.paste_attempted {
        return Err(code::PASTE_ALREADY_ATTEMPTED.into());
    }
    captured.paste_attempted = true;
    Ok(())
}

pub(crate) fn insertion_outcome(
    paste: Result<(), String>,
    restored: Result<bool, String>,
) -> InsertionResult {
    let message = match (&paste, &restored) {
        (Ok(()), Ok(true)) => code::PASTE_SENT_RESTORED,
        (Ok(()), Ok(false)) => code::PASTE_SENT_PRESERVED,
        (Ok(()), Err(_)) => code::PASTE_SENT_RESTORE_PENDING,
        (Err(_), _) => code::PASTE_UNCERTAIN,
    };
    InsertionResult {
        paste_attempted: true,
        paste_sent: paste.is_ok(),
        clipboard_restored: matches!(restored, Ok(true)),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_claim_never_allows_a_stale_or_repeated_paste() {
        let mut target = Some(DictationTarget {
            session_id: "current".into(),
            target: (),
            paste_attempted: false,
        });
        assert!(claim_paste(&mut target, "stale").is_err());
        assert!(!target.as_ref().unwrap().paste_attempted);
        assert!(claim_paste(&mut target, "current").is_ok());
        assert!(claim_paste(&mut target, "current").is_err());
        target = None;
        assert!(claim_paste(&mut target, "current").is_err());
    }

    #[test]
    fn uncertain_paste_and_restore_failure_are_never_refusals() {
        for (paste, restore) in [
            (Err("failed".into()), Ok(true)),
            (Ok(()), Err("failed".into())),
        ] {
            assert!(insertion_outcome(paste, restore).paste_attempted);
        }
        assert!(!InsertionResult::refused("changed").paste_attempted);
    }

    #[test]
    fn outcomes_and_refusals_are_stable_codes() {
        assert_eq!(
            insertion_outcome(Ok(()), Ok(true)).message,
            code::PASTE_SENT_RESTORED
        );
        assert_eq!(
            insertion_outcome(Ok(()), Ok(false)).message,
            code::PASTE_SENT_PRESERVED
        );
        assert_eq!(
            insertion_outcome(Ok(()), Err("failed".into())).message,
            code::PASTE_SENT_RESTORE_PENDING
        );
        assert_eq!(
            insertion_outcome(Err("failed".into()), Ok(true)).message,
            code::PASTE_UNCERTAIN
        );
        assert_eq!(validate_text("").unwrap_err(), code::TEXT_INVALID);
        assert_eq!(
            claim_paste(&mut None::<DictationTarget<()>>, "current").unwrap_err(),
            code::DESTINATION_LOST
        );
        assert_eq!(
            with_restore_pending(code::POINTER_MOVED),
            format!("{}{}", code::POINTER_MOVED, code::RESTORE_PENDING_SUFFIX)
        );
        assert_eq!(
            with_replace_explicitly(code::CLIPBOARD_FORMATS_UNENUMERATED.into()),
            format!(
                "{}{}",
                code::CLIPBOARD_FORMATS_UNENUMERATED,
                code::REPLACE_EXPLICITLY_SUFFIX
            )
        );
    }
}
