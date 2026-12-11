import {
  knownMessage,
  formatWithNames,
  unsupportedCredentialMessage,
} from "./shared.ts";
export { preferencesSaveFailed } from "./shared.ts";

export const platformName = "windows";
export function cancelShortcuts(_shortcut: string | null): string[] {
  return ["Escape"];
}
export const supportsCredentialStorage = true;
// WASAPI capture keeps the recording in Rust. The device list still uses the
// WebView prompt so labels are available; recording itself uses desktop-app access.
export const nativeMicrophoneCapture = true;
export const platformNotice = null;
export const credentialHint =
  "Stored securely in Windows Credential Manager. Checking the connection sends no recording. Dictation sends audio directly to OpenAI.";
export const pasteShortcut = "Ctrl+V";
export const shortcutUseHint = "Use Ctrl, Alt, or Windows with another key.";
export const shortcutCaptureHint =
  "Press Ctrl, Alt, or Windows with another key. Esc cancels.";
export const microphoneAccessHelp =
  "Microphone access is checked automatically. Allow access when Windows asks, and keep desktop apps allowed to use the microphone.";
export const microphoneSettingsHelp =
  "Allow microphone access in Windows settings, then retry in Settings.";
export const microphoneDenied =
  "Microphone access was denied. Allow microphone access for this app in Windows settings, then refresh the device list and try again.";
export const noMicrophone =
  "No microphone is listed. The system default may still work; connect an input or check microphone access in Windows settings.";
export const openApp = "Open YapYap from the tray";
export const backgroundHint = "Close to keep dictating from the tray.";

const credentialMessages = {
  credential_write_failed:
    "Windows could not save the key. Try again or check Credential Manager.",
  credential_read_failed:
    "Windows could not read the saved key. Try again or check Credential Manager.",
  credential_delete_failed:
    "Windows could not remove the key. Try again or remove it in Credential Manager.",
  credential_platform_unsupported: unsupportedCredentialMessage,
};
export function credentialErrorMessage(code: string) {
  return knownMessage(credentialMessages, code);
}
const insertionMessages = {
  insertion_foreground_missing: "No foreground window was found.",
  insertion_focus_unidentifiable: "The focused input could not be identified.",
  insertion_clipboard_busy: "Clipboard is busy; text was kept for Copy.",
  insertion_clipboard_formats_unenumerated: "Clipboard formats could not be enumerated.",
  insertion_clipboard_too_many_formats: "Clipboard has too many formats to back up.",
  insertion_clipboard_format_handle: "A clipboard format uses an unsupported handle.",
  insertion_clipboard_format_unsupported:
    "A clipboard format is unsupported or too large to back up.",
  insertion_clipboard_format_backup_failed: "A clipboard format could not be backed up.",
  insertion_clipboard_restore_alloc_failed: "Clipboard restore allocation failed.",
  insertion_clipboard_restore_clear_failed: "Clipboard could not be cleared for restore.",
  insertion_clipboard_format_restore_failed: "A clipboard format could not be restored.",
  insertion_clipboard_alloc_failed: "Clipboard allocation failed.",
  insertion_clipboard_clear_failed: "Clipboard could not be cleared.",
  insertion_clipboard_text_failed: "Clipboard text could not be set.",
  insertion_paste_rejected: "Windows did not accept the paste keystrokes.",
  insertion_app_window_unavailable: "The app window is unavailable.",
  insertion_clipboard_not_backupable:
    "The clipboard cannot be backed up. Use Copy transcript without backup to replace it explicitly.",
  insertion_transcript_copied: "Transcript copied; previous clipboard saved for Restore.",
  insertion_transcript_copied_without_backup:
    "Transcript copied without a backup; Restore is unavailable.",
  insertion_test_text_copied:
    "Test text copied; previous clipboard saved. Restore it when finished pasting.",
  insertion_test_text_copied_without_backup:
    "Test text copied without a backup; Restore is unavailable.",
  insertion_clipboard_restore_before_insert:
    "Restore the previous clipboard before inserting again.",
  insertion_clipboard_restore_before_copy: "Restore the previous clipboard before copying again.",
};
export function insertionErrorMessage(code: string) {
  return knownMessage(insertionMessages, code);
}
export function formatShortcut(shortcut: string) {
  return formatWithNames(shortcut, { Super: "Windows" });
}

export const insertionTestText = "YapYap dictation insertion probe";
