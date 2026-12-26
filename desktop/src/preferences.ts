import { devBuild } from "./build.ts";
import { acceptableShortcut } from "./shortcuts.ts";

/** Hold the shortcut while talking, or press it to start and again to stop. */
export type Talk = "hold" | "tap";
/** When the whole recording is transcribed, instead of using the live words. */
export type Check = "never" | "needed" | "always";

// The only thing the frontend stores. Audio, words and the key never enter it.
export interface Preferences {
  shortcut: string;
  talk: Talk;
  /** Show the words in the overlay while they arrive. */
  showWords: boolean;
  tidy: boolean;
  check: Check;
  /** The system's name for a microphone. Empty follows the system's default. */
  microphone: string;
  /** The first-run steps are done. */
  welcomed: boolean;
}

// Keep the original storage key so existing preferences survive the rename.
export const preferencesKey = "com.jingxuan-zhang.yapyap/preferences";

export const defaultPreferences: Readonly<Preferences> = Object.freeze({
  // Both apps can be open at once.
  shortcut: devBuild ? "Ctrl+Alt+F9" : "Ctrl+Alt+F8",
  talk: "hold",
  showWords: true,
  tidy: true,
  check: "needed",
  microphone: "",
  welcomed: false,
});

export interface StoredPreferences {
  preferences: Preferences;
  /** YapYap has run here before. */
  returning: boolean;
  /** Before 0.3 a microphone was stored under the browser's id for it. */
  browserMicrophone: string;
}

/** Version 0.2 and earlier had three switches for what is now one choice. */
function earlierCheck(saved: Record<string, unknown>): Check {
  if (saved.live === false) return "always";
  if (saved.fullAudio === false) return "never";
  return saved.autoDecide === false ? "always" : "needed";
}

export function readPreferences(raw: string | null): StoredPreferences {
  let saved: Record<string, unknown> = {};
  try {
    const value: unknown = JSON.parse(raw ?? "{}");
    if (value && typeof value === "object" && !Array.isArray(value))
      saved = value as Record<string, unknown>;
  } catch {
    // Unreadable preferences are replaced by the defaults.
  }
  const flag = (names: string[], otherwise: boolean) => {
    const name = names.find((name) => typeof saved[name] === "boolean");
    return name === undefined ? otherwise : (saved[name] as boolean);
  };
  const text = (name: string) =>
    typeof saved[name] === "string" ? (saved[name] as string) : "";
  const { check, talk } = saved;
  return {
    preferences: {
      shortcut: acceptableShortcut(text("shortcut"))
        ? text("shortcut")
        : defaultPreferences.shortcut,
      talk: talk === "tap" ? "tap" : "hold",
      showWords: flag(["showWords", "live"], defaultPreferences.showWords),
      tidy: flag(["tidy", "cleanup"], defaultPreferences.tidy),
      check:
        check === "never" || check === "needed" || check === "always"
          ? check
          : earlierCheck(saved),
      microphone: text("microphoneName"),
      welcomed: flag(["welcomed"], false),
    },
    returning: Object.keys(saved).length > 0,
    browserMicrophone:
      typeof saved.microphoneName === "string" ? "" : text("microphone"),
  };
}

export function writePreferences(preferences: Preferences): string {
  const { microphone, ...rest } = preferences;
  return JSON.stringify({ ...rest, microphoneName: microphone });
}
