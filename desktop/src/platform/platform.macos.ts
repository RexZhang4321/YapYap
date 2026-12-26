import { named } from "./shared.ts";

export const platformName = "macos";
export const supported = true;
export const asksToType = true;
export const keyStore = "the macOS Keychain";
export const systemSettings = "System Settings";
export const defaultShortcut = "Alt+D";
export const devShortcut = "Alt+F";
export const functionKeyHint = "If your music starts playing, hold Fn too.";
export const shortcutRule =
  "Use Control, Option or Command together with another key.";
export const missingKeyHint =
  "No other key arrived. Another app may already use it. With F1 to F12, hold Fn too.";
export const insertionTestText =
  "YapYap can paste here.\n你好 😀 — café on a second line.";

export function shortcutKeys(shortcut: string) {
  return named(shortcut, { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Super: "⌘" });
}
export function shortcutName(shortcut: string) {
  return named(shortcut, {
    Ctrl: "Control",
    Alt: "Option",
    Super: "Command",
  }).join("+");
}
