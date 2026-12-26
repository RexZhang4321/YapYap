// Which one thing the main window's headline is about.
import * as platform from "#platform";
import type { App } from "./app.ts";
import { type Fix, troubleFor, troubleNext, typingSteps } from "./messages.ts";

export type HomeAction =
  Fix | "check-key" | "microphone" | "typing" | "shortcut";

export interface HomeView {
  kind: "ready" | "kept" | "finishing" | "key" | "system" | "unsupported";
  /** Null means the usual "Hold these keys and talk." */
  say: string | null;
  sub: string;
  /** Most helpful first. */
  actions: HomeAction[];
}

export function homeView(app: App): HomeView {
  const { dictations, key, system, preferences } = app;
  const { kept, retrying } = dictations;
  if (!platform.supported)
    return {
      kind: "unsupported",
      say: "YapYap doesn't work on this system.",
      sub: "It runs on Windows and on the Mac.",
      actions: [],
    };

  if (kept.length > 0 && retrying)
    return {
      kind: "finishing",
      say: key === "working" ? "That key works." : "Trying again.",
      sub:
        kept.length === 1
          ? "Finishing your recording…"
          : "Finishing your recordings…",
      actions: [],
    };

  // The newest problem is the one the user just ran into.
  const last = kept.at(-1);
  if (last) {
    const trouble = troubleFor(last.code);
    const actions: Record<Fix, HomeAction[]> = {
      key: ["key"],
      unlock: platform.asksToType ? ["unlock", "key"] : ["again", "key"],
      billing: ["again", "billing"],
      again: ["again"],
      none: [],
    };
    return {
      kind: "kept",
      say: trouble.say,
      sub: troubleNext(trouble, kept.length),
      actions: actions[trouble.fix],
    };
  }

  switch (key) {
    case "missing":
      return {
        kind: "key",
        say: "YapYap needs your OpenAI key.",
        sub: "Add it to start talking.",
        actions: ["key"],
      };
    case "rejected":
      return {
        kind: "key",
        say: "OpenAI didn't accept your key.",
        sub: "Add a working key to keep talking.",
        actions: ["key", "check-key"],
      };
    case "locked":
      return {
        kind: "key",
        say: "Your saved key is locked.",
        sub: "Your Mac asks if YapYap may use it. Choose Always Allow.",
        actions: ["unlock", "key"],
      };
    case "unreadable":
      return {
        kind: "key",
        say: "YapYap can't read your saved key.",
        sub: "Try again, or add your key again.",
        actions: ["check-key", "key"],
      };
  }

  if (system && system.microphone !== "ready")
    return {
      kind: "system",
      say: "YapYap can't hear you.",
      sub:
        system.microphone === "ask"
          ? "Allow the microphone. It's only on while you talk."
          : `Turn on the microphone for ${platform.asksToType ? "YapYap" : "desktop apps"} in ${platform.systemSettings}.`,
      actions: ["microphone"],
    };
  if (system && system.typing !== "ready")
    return {
      kind: "system",
      say: "YapYap can't type in other apps.",
      sub: typingSteps(system.typingSetting),
      actions: ["typing"],
    };
  if (app.typingRefused)
    return {
      kind: "system",
      say: "YapYap can't type in that app.",
      sub:
        system?.typingSetting === "override"
          ? "Click the info button next to YapYap, then add the app."
          : "Turn YapYap off and on again in the list that opens.",
      actions: ["typing"],
    };
  if (app.shortcut === "taken")
    return {
      kind: "system",
      say: "Another app uses your shortcut.",
      sub: `Choose something other than ${platform.shortcutName(preferences.shortcut)} for YapYap.`,
      actions: ["shortcut"],
    };

  return {
    kind: "ready",
    say: null,
    sub: dictations.recording
      ? "Listening…"
      : dictations.processing || dictations.pastingAgain
        ? "Finishing…"
        : preferences.talk === "tap"
          ? "Press them again, and your words appear where your cursor is."
          : "Let go, and your words appear where your cursor is.",
    actions: [],
  };
}
