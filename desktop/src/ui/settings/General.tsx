import { useEffect, useState } from "react";
import * as platform from "#platform";
import {
  acceptableShortcut,
  heldModifiers,
  isModifier,
  shortcutFromKey,
} from "../../shortcuts.ts";
import { Choice, ConfirmButton, Option, Switch } from "../controls.tsx";
import { DownIcon, Tick } from "../icons.tsx";
import { KeyForm } from "../KeyForm.tsx";
import { Keys } from "../Keys.tsx";
import { useApp } from "../useApp.ts";
import { VoiceLine } from "../VoiceLine.tsx";

function KeyOption() {
  const app = useApp();
  const [replacing, setReplacing] = useState(false);
  const [stuck, setStuck] = useState(false);
  const { key, checkingKey } = app;
  const has = key !== "missing" && key !== "loading";
  const state = {
    loading: "",
    missing: "None yet.",
    saved: "Saved. It hasn't been checked yet.",
    working: (
      <span className="good">
        <Tick />
        Working
      </span>
    ),
    rejected: <span className="bad">OpenAI didn't accept it.</span>,
    locked: <span className="bad">Your Mac keeps it locked.</span>,
    unreadable: <span className="bad">YapYap can't read it.</span>,
  }[key];
  const remove = async () => setStuck(!(await app.removeKey()));
  return (
    <Option
      name="OpenAI key"
      hint={
        <span role="status">
          {stuck
            ? `Couldn't remove it. You can do that in ${platform.keyStore}.`
            : checkingKey
              ? "Checking…"
              : state}
        </span>
      }
      below={
        replacing && (
          <KeyForm
            focus
            onSaved={() => setReplacing(false)}
            onCancel={() => setReplacing(false)}
          />
        )
      }
    >
      {!replacing && (
        <div className="controls">
          {key === "locked" && (
            <button
              type="button"
              className="button"
              onClick={() => void app.unlockKey()}
            >
              Unlock
            </button>
          )}
          {has && (
            <ConfirmButton
              label="Remove"
              question="Remove it?"
              onConfirm={() => void remove()}
            />
          )}
          <button
            type="button"
            className="button"
            onClick={() => setReplacing(true)}
          >
            {has ? "Replace" : "Add"}
          </button>
        </div>
      )}
    </Option>
  );
}

function MicrophoneOption() {
  const app = useApp();
  const { microphoneTest: test, microphones, system } = app;
  const { microphone } = app.preferences;
  const names = microphones?.names ?? [];
  const gone = microphones && microphone && !names.includes(microphone);
  const hint = () => {
    if (test)
      return {
        listening: "Say something…",
        heard: "It hears you.",
        silent: "It hears nothing. Is it muted?",
        failed: "problem" in test ? test.problem : "",
      }[test.state];
    if (system?.microphone === "ask") return "Not allowed yet.";
    if (system?.microphone === "blocked")
      return `Turned off in ${platform.systemSettings}.`;
    if (gone) return "Not connected. YapYap uses the default for now.";
    return "Off until you talk.";
  };
  return (
    <Option
      name="Microphone"
      hint={<span role="status">{hint()}</span>}
      below={
        <VoiceLine
          mode={
            test?.state === "listening" || test?.state === "heard"
              ? "listen"
              : "rest"
          }
          count={44}
          height={30}
          className={test ? "line test on" : "line test"}
        />
      }
    >
      <div className="controls">
        <span className="select">
          <select
            aria-label="Microphone"
            value={microphone}
            onChange={(event) => {
              app.stopMicrophoneTest();
              app.setPreferences({ microphone: event.target.value });
            }}
          >
            <option value="">System default</option>
            {gone && <option value={microphone}>{microphone}</option>}
            {names.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </select>
          <DownIcon />
        </span>
        {system && system.microphone !== "ready" ? (
          <button
            type="button"
            className="button"
            onClick={() => void app.allow("microphone")}
          >
            Allow
          </button>
        ) : (
          <button
            type="button"
            className="button"
            onClick={() =>
              test ? app.stopMicrophoneTest() : app.testMicrophone()
            }
          >
            {test ? "Stop" : "Test"}
          </button>
        )}
      </div>
    </Option>
  );
}

function ShortcutOption() {
  const app = useApp();
  const { shortcut } = app.preferences;
  // What is pressed so far while choosing a new one; null when not choosing.
  const [pressed, setPressed] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const choosing = pressed !== null;

  const start = async () => {
    setProblem(null);
    await app.pauseShortcut();
    setPressed("");
  };
  const stop = () => {
    setPressed(null);
    setProblem(null);
    void app.keepShortcut();
  };

  useEffect(() => {
    if (!choosing) return;
    const inUse = (name: string) =>
      `Another app already uses ${platform.shortcutName(name)}.`;
    const wentDown = new Set<string>();
    let latest: KeyboardEvent | null = null;
    let next: string | null = null;
    const down = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      if (event.key === "Escape") {
        stop();
        return;
      }
      wentDown.add(event.code);
      latest = event;
      const chosen = shortcutFromKey(event);
      if (chosen && acceptableShortcut(chosen)) next = chosen;
      setProblem(
        chosen || isModifier(event.code) ? null : platform.shortcutRule,
      );
      setPressed(next ?? heldModifiers(event).join("+"));
    };
    const up = async (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      // The app that has this shortcut got the key when it went down. On
      // Windows, YapYap still sees it come up. The other keys may be up by then.
      if (latest && !wentDown.has(event.code)) {
        const { ctrlKey, altKey, shiftKey, metaKey } = latest;
        const { code } = event;
        const keys = { code, ctrlKey, altKey, shiftKey, metaKey };
        const taken = shortcutFromKey({ ...keys, repeat: false });
        if (taken) {
          wentDown.add(code);
          setProblem(inUse(taken));
        }
      }
      if (heldModifiers(event).length > 0) return;
      const alone = wentDown.size > 0 && [...wentDown].every(isModifier);
      wentDown.clear();
      if (!next) {
        if (alone) setProblem(platform.missingKeyHint);
        setPressed("");
        return;
      }
      // All keys are up, so the new shortcut can't start a dictation yet.
      const wanted = next;
      next = null;
      const worked = await app.changeShortcut(wanted);
      setPressed(null);
      setProblem(worked ? null : inUse(wanted));
    };
    addEventListener("keydown", down, true);
    addEventListener("keyup", up, true);
    addEventListener("blur", stop);
    return () => {
      removeEventListener("keydown", down, true);
      removeEventListener("keyup", up, true);
      removeEventListener("blur", stop);
    };
  }, [app, choosing]);

  const hint = problem
    ? problem
    : choosing
      ? "Press the new keys."
      : app.shortcut === "taken"
        ? "Another app uses it. Choose something else."
        : "Works in other apps too.";
  return (
    <Option
      name="Shortcut"
      hint={
        <span
          role="status"
          className={
            problem || (!choosing && app.shortcut === "taken")
              ? "bad"
              : undefined
          }
        >
          {hint}
        </span>
      }
    >
      <div className="controls">
        <Keys shortcut={pressed ?? shortcut} waiting={choosing} />
        <button
          type="button"
          className="button"
          onClick={() => (choosing ? stop() : void start())}
        >
          {choosing ? "Cancel" : "Change"}
        </button>
      </div>
    </Option>
  );
}

export function General() {
  const app = useApp();
  const opens = app.system?.opensAtLogin;
  return (
    <>
      <KeyOption />
      <MicrophoneOption />
      <ShortcutOption />
      <Choice
        name="How to talk"
        value={app.preferences.talk}
        choices={[
          {
            value: "hold",
            label: "Hold",
            hint: "Hold the shortcut while you talk.",
          },
          {
            value: "tap",
            label: "Tap",
            hint: "Press once to start, again to stop.",
          },
        ]}
        onChange={(talk) => app.setPreferences({ talk })}
      />
      {typeof opens === "boolean" && (
        <Switch
          name="Open when I sign in"
          on={opens}
          onChange={(on) => void app.setOpenAtLogin(on)}
        />
      )}
    </>
  );
}
