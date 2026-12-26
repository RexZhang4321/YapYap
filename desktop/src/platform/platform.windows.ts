import { named } from "./shared.ts";

export const platformName = "windows";
export const supported = true;
export const asksToType = false;
export const keyStore = "Windows Credential Manager";
export const systemSettings = "Windows Settings";
export const defaultShortcut = "Ctrl+Alt+D";
export const devShortcut = "Ctrl+Alt+F";
export const functionKeyHint = null;
export const shortcutRule =
  "Use Ctrl, Alt or the Windows key together with another key.";
export const missingKeyHint =
  "No other key arrived. If you pressed one, another app already uses it.";
export const insertionTestText = "YapYap can paste here.";

const names = { Super: "Win" };
export function shortcutKeys(shortcut: string) {
  return named(shortcut, names);
}
export function shortcutName(shortcut: string) {
  return named(shortcut, names).join("+");
}
