import { insertionErrorMessage } from "#platform";
import { knownMessage } from "./platform/shared.ts";

// Rust returns these codes. Sentences live here and in the platform modules.
const RESTORE_PENDING = "+insertion_restore_pending";
const REPLACE_EXPLICITLY = "+insertion_replace_explicitly";
const FALLBACK =
  "The insertion or clipboard step could not be completed. Use Copy if your text is still available.";

const messages: Record<string, string> = {
  insertion_text_invalid:
    "Text is empty, contains NUL, or exceeds the insertion limit. Use the transcript view to recover it.",
  insertion_destination_lost: "This dictation destination is no longer available. Use Copy.",
  insertion_paste_already_attempted:
    "Paste was already attempted. Use Copy to avoid duplicate insertion.",
  insertion_paste_sent_restored:
    "Paste keystrokes sent; previous clipboard restored. Check the target.",
  insertion_paste_sent_preserved:
    "Paste sent; newer clipboard contents were preserved. Check the target.",
  insertion_paste_sent_restore_pending:
    "Paste sent; clipboard restore is pending. Use Restore previous clipboard; do not insert again.",
  insertion_paste_uncertain:
    "Paste outcome is uncertain. Check the target before using Copy. Automatic insertion will not repeat.",
  insertion_state_unavailable: "Insertion state is unavailable.",
  insertion_clipboard_restore_before_attempt:
    "Restore the previous clipboard before another insertion attempt.",
  insertion_clipboard_restore_before_dictation:
    "Restore the previous clipboard before another dictation.",
  insertion_modifiers_held: "Modifier keys remained down; text was kept for Copy.",
  insertion_focus_changed: "Focused application or input changed; text was kept for Copy.",
  insertion_pointer_moved: "Pointer moved; text was kept for Copy.",
  insertion_caret_moved: "Text cursor moved; text was kept for Copy.",
  insertion_clipboard_changed: "Clipboard changed; newer contents were preserved.",
  insertion_clipboard_backup_missing: "No clipboard backup is pending.",
  insertion_destination_unavailable: "This dictation destination is unavailable. Use Copy.",
  insertion_target_missing: "No captured target; text was kept for Copy.",
  insertion_target_captured: "Target captured. Release the shortcut to insert the test text.",
  insertion_clipboard_restored: "Previous clipboard restored.",
  insertion_pointer_unreadable: "The pointer position could not be read.",
  insertion_clipboard_format_unreadable: "A clipboard format could not be read.",
  insertion_unavailable:
    "Automatic insertion and clipboard recovery are unavailable in this build. No paste or clipboard change was made.",
};

// Codes whose sentence differs by platform, or that only one platform returns.
const platformCodes = [
  "insertion_accessibility_denied",
  "insertion_destination_info_unavailable",
  "insertion_app_unavailable",
  "insertion_attribute_unavailable",
  "insertion_focus_unidentifiable",
  "insertion_foreground_missing",
  "insertion_self_focused",
  "insertion_selection_unavailable",
  "insertion_clipboard_not_backupable",
  "insertion_clipboard_too_many_items",
  "insertion_clipboard_formats_unsafe",
  "insertion_clipboard_file_promise",
  "insertion_clipboard_format_backup_failed",
  "insertion_clipboard_access_denied",
  "insertion_clipboard_access_withheld",
  "insertion_clipboard_too_large",
  "insertion_clipboard_changed_during_backup",
  "insertion_clipboard_format_prepare_failed",
  "insertion_clipboard_write_failed",
  "insertion_clipboard_format_bytes_unavailable",
  "insertion_clipboard_busy",
  "insertion_modifiers_changed",
  "insertion_text_copied",
  "insertion_text_copied_without_backup",
  "insertion_clipboard_restore_before_copy",
  "insertion_clipboard_formats_unenumerated",
  "insertion_clipboard_too_many_formats",
  "insertion_clipboard_format_handle",
  "insertion_clipboard_format_unsupported",
  "insertion_clipboard_restore_alloc_failed",
  "insertion_clipboard_restore_clear_failed",
  "insertion_clipboard_format_restore_failed",
  "insertion_clipboard_alloc_failed",
  "insertion_clipboard_clear_failed",
  "insertion_clipboard_text_failed",
  "insertion_paste_rejected",
  "insertion_app_window_unavailable",
  "insertion_transcript_copied",
  "insertion_transcript_copied_without_backup",
  "insertion_test_text_copied",
  "insertion_test_text_copied_without_backup",
  "insertion_clipboard_restore_before_insert",
];

export const insertionCodes: ReadonlySet<string> = new Set([
  ...Object.keys(messages),
  ...platformCodes,
]);

function splitCode(code: string): { primary: string; pending: boolean; replace: boolean } | null {
  let pending = false;
  let replace = false;
  let primary = code;
  if (primary.endsWith(RESTORE_PENDING)) {
    pending = true;
    primary = primary.slice(0, -RESTORE_PENDING.length);
  } else if (primary.endsWith(REPLACE_EXPLICITLY)) {
    replace = true;
    primary = primary.slice(0, -REPLACE_EXPLICITLY.length);
  }
  if (primary.includes("+") || !insertionCodes.has(primary)) return null;
  return { primary, pending, replace };
}

export function isInsertionCode(code: string): boolean {
  return splitCode(code) !== null;
}

export function insertionMessage(code: string): string {
  const parts = splitCode(code);
  if (!parts) return FALLBACK;
  const text = insertionErrorMessage(parts.primary) ?? knownMessage(messages, parts.primary);
  if (text === undefined) return FALLBACK;
  if (parts.pending)
    return `${text} Clipboard restore is pending; use Restore previous clipboard.`;
  if (parts.replace) return `${text} Use Copy without backup to replace it explicitly.`;
  return text;
}
