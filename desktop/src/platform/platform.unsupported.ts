import { named } from "./shared.ts";

export const platformName = "unsupported";
export const supported = false;
export const asksToType = false;
export const keyStore = "this computer";
export const systemSettings = "your system settings";
export const defaultShortcut = "Ctrl+Alt+D";
export const devShortcut = "Ctrl+Alt+F";
export const functionKeyHint = null;
export const shortcutRule =
  "Use Ctrl, Alt or the system key together with another key.";
export const missingKeyHint =
  "No other key arrived. If you pressed one, another app already uses it.";
export const insertionTestText = "YapYap can paste here.";

export function shortcutKeys(shortcut: string) {
  return named(shortcut, {});
}
export function shortcutName(shortcut: string) {
  return shortcut;
}
