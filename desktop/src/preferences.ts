import * as platform from "#platform";
import { devBuild } from "./build.ts";
import { acceptableShortcut } from "./shortcuts.ts";

/** Hold the shortcut while talking, or press it to start and again to stop. */
export type Talk = "hold" | "tap";
/** When the whole recording is transcribed, instead of using the live words. */
export type Check = "never" | "needed" | "always";
/** Speech model pipeline; non-default values apply in YapYap Dev builds only. */
export type Engine = "live" | "realtime-mini" | "realtime";

// The only thing the frontend stores. Audio, words and the key never enter it.
export interface Preferences {
  shortcut: string;
  talk: Talk;
  /** Show the words in the overlay while they arrive. */
  showWords: boolean;
  tidy: boolean;
  check: Check;
  engine: Engine;
  /** The system's name for a microphone. Empty follows the system's default. */
  microphone: string;
  /** The first-run steps are done. */
  welcomed: boolean;
}

// Keep the original storage key so existing preferences survive the rename.
export const preferencesKey = "com.jingxuan-zhang.yapyap/preferences";
/** Version 0.2 kept a tally here after every dictation. */
export const earlierUseKey = "com.jingxuan-zhang.yapyap/latency-ledger";
/** Version 0.2 stored its shortcut only once a setting was changed. */
const earlierShortcut = "Ctrl+Alt+F8";

export const defaultPreferences: Readonly<Preferences> = Object.freeze({
  shortcut: devBuild ? platform.devShortcut : platform.defaultShortcut,
  talk: "hold",
  showWords: true,
  tidy: true,
  check: "needed",
  engine: "realtime-mini",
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

export function readPreferences(
  raw: string | null,
  usedEarlier = false,
  allowDev = devBuild,
): StoredPreferences {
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
  const { check, engine, talk } = saved;
  return {
    preferences: {
      shortcut: acceptableShortcut(text("shortcut"))
        ? text("shortcut")
        : // An update never changes the keys someone is used to.
          usedEarlier
          ? earlierShortcut
          : defaultPreferences.shortcut,
      talk: talk === "tap" ? "tap" : "hold",
      showWords: flag(["showWords", "live"], defaultPreferences.showWords),
      tidy: flag(["tidy", "cleanup"], defaultPreferences.tidy),
      check:
        check === "never" || check === "needed" || check === "always"
          ? check
          : earlierCheck(saved),
      engine:
        allowDev &&
        (engine === "live" ||
          engine === "realtime-mini" ||
          engine === "realtime")
          ? engine
          : defaultPreferences.engine,
      microphone: text("microphoneName"),
      welcomed: flag(["welcomed"], false),
    },
    returning: usedEarlier || Object.keys(saved).length > 0,
    browserMicrophone:
      typeof saved.microphoneName === "string" ? "" : text("microphone"),
  };
}

export function writePreferences(preferences: Preferences): string {
  const { microphone, ...rest } = preferences;
  return JSON.stringify({ ...rest, microphoneName: microphone });
}
