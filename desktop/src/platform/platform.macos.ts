import {
  knownMessage,
  formatWithNames,
} from "./shared.ts";
export {
  preferencesSaveFailed,
} from "./shared.ts";

export const platformName = "macos";
export function cancelShortcuts(shortcut: string | null): string[] {
  const modifiers = shortcut?.split("+").slice(0, -1).join("+");
  return modifiers ? ["Escape", `${modifiers}+Escape`] : ["Escape"];
}
export const supportsCredentialStorage = true;
export const credentialHint = "Stored securely in macOS Keychain. Live transcription sends audio directly to OpenAI.";
// WebKit withholds microphone audio from a hidden window; AVAudioEngine keeps
// recording while YapYap is closed to the menu bar.
export const nativeMicrophoneCapture = true;
export const platformNotice = null;
export const pasteShortcut = "Command+V";
export const shortcutUseHint =
  "Use Control, Option, or Command with another key.";
export const shortcutCaptureHint =
  "Press Control, Option, or Command with another key. Esc cancels.";
export const microphoneAccessHelp =
  "Microphone access is checked automatically. Allow access once when your system asks.";
export const microphoneSettingsHelp =
  "Allow microphone access in macOS System Settings, then retry in Settings.";
export const microphoneDenied =
  "Microphone access was denied. Allow microphone access for this app in macOS System Settings, then refresh the device list and try again.";
export const noMicrophone =
  "No microphone is listed. The system default may still work; connect an input or check microphone access in macOS System Settings.";
export const openApp = "Open YapYap from the menu bar";
export const backgroundHint = "Close to keep YapYap in the menu bar.";

const credentialMessages = {
  credential_write_failed:
    "Could not save the key. Try again or check Keychain.",
  credential_read_failed:
    "Could not read the saved key. Try again or check Keychain.",
  credential_access_denied:
    "Keychain access is blocked. Choose Unlock saved key and respond to the macOS prompt.",
  credential_delete_failed:
    "Could not remove the key. Try again or remove it in Keychain.",
  credential_platform_unsupported:
    "This credential operation is unavailable. Your saved key is unchanged.",
};
export function credentialErrorMessage(code: string) {
  return knownMessage(credentialMessages, code);
}
const insertionMessages = {
  insertion_accessibility_denied:
    "Allow YapYap in System Settings → Privacy & Security → Accessibility, then try again. No paste or clipboard change was made.",
  insertion_destination_info_unavailable:
    "Native destination information is unavailable. Use Copy.",
  insertion_app_unavailable: "The app is unavailable.",
  insertion_attribute_unavailable:
    "The destination app did not report its focused input or text cursor. Click into the text field and retry, or use Copy.",
  insertion_focus_unidentifiable: "The focused input cannot be identified. Use Copy.",
  insertion_foreground_missing: "No foreground application was found.",
  insertion_self_focused: "Focus your intended text field before pressing the shortcut.",
  insertion_selection_unavailable:
    "The destination app did not report a usable text cursor position. Click into the text field and retry, or use Copy.",
  insertion_clipboard_not_backupable:
    "Clipboard contents cannot be backed up. Use Replace clipboard explicitly.",
  insertion_clipboard_too_many_items: "Clipboard has too many items to back up.",
  insertion_clipboard_formats_unsafe: "Clipboard formats cannot be safely backed up.",
  insertion_clipboard_file_promise:
    "Clipboard contains promised files. Use Replace clipboard explicitly.",
  insertion_clipboard_format_backup_failed:
    "A clipboard format could not be backed up. Use Replace clipboard explicitly.",
  insertion_clipboard_access_denied:
    "A clipboard format could not be backed up. Clipboard access for YapYap is set to Deny in System Settings → Privacy & Security. Use Replace clipboard explicitly.",
  insertion_clipboard_access_withheld:
    "A clipboard format could not be backed up. macOS may be withholding clipboard data until YapYap's clipboard access is allowed. Use Replace clipboard explicitly.",
  insertion_clipboard_too_large: "Clipboard exceeds the 64 MiB backup limit.",
  insertion_clipboard_changed_during_backup: "Clipboard changed during backup. Try again.",
  insertion_clipboard_format_prepare_failed: "A clipboard format could not be prepared.",
  insertion_clipboard_write_failed:
    "Clipboard could not be written. Previous clipboard remains available for Restore.",
  insertion_clipboard_format_bytes_unavailable: "A clipboard format could not be backed up.",
  insertion_clipboard_busy: "Clipboard operation is busy. Try again.",
  insertion_modifiers_changed: "Modifier keys changed; text was kept for Copy.",
  insertion_text_copied: "Text copied; previous clipboard saved for Restore.",
  insertion_text_copied_without_backup: "Text copied without a backup; Restore is unavailable.",
  insertion_clipboard_restore_before_copy:
    "Restore the previous clipboard before copying or inserting again.",
};
export function insertionErrorMessage(code: string) {
  return knownMessage(insertionMessages, code);
}
export function formatShortcut(shortcut: string) {
  return formatWithNames(shortcut, {
    Ctrl: "Control",
    Alt: "Option",
    Super: "Command",
  });
}

export const insertionTestText = "YapYap dictation insertion probe\n你好 😀 — café\nsecond line";
