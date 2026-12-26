import { type ReactNode, useEffect, useRef, useState } from "react";
import * as platform from "#platform";
import type { StepName } from "../app.ts";
import { typingSteps } from "../messages.ts";
import { usesFunctionKey } from "../shortcuts.ts";
import { Footer } from "./Footer.tsx";
import { Tick } from "./icons.tsx";
import { KeyForm } from "./KeyForm.tsx";
import { PressableKeys } from "./Keys.tsx";
import { useApp } from "./useApp.ts";

const numbers = ["No", "One", "Two", "Three", "Four"];

/** Stays after it worked, with the words in it. */
function Practice({ done }: { done: boolean }) {
  const app = useApp();
  const box = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState("");
  useEffect(() => {
    // The words also arrive when the cursor is somewhere else in the window.
    app.practice = (words) => setText(words);
    box.current?.focus({ preventScroll: true });
    return () => {
      app.practice = null;
    };
  }, [app]);
  // The words went into another app. That's fine too.
  if (done && !text) return null;
  return (
    <textarea
      ref={box}
      className="practice"
      aria-label="Practice box"
      placeholder={
        app.dictations.recording ? "Listening…" : "Your words appear here"
      }
      rows={2}
      value={text}
      onChange={(event) => setText(event.target.value)}
    />
  );
}

export function FirstRun() {
  const app = useApp();
  const { steps, system } = app;
  const { shortcut, talk } = app.preferences;
  const now = steps.find((step) => !step.done)?.name ?? null;
  // Counted once: "Three things" shouldn't become "Two" while they do them.
  const [things] = useState(() => steps.filter((step) => !step.done).length);
  const waiting = now === "microphone" || now === "typing";
  useEffect(() => (waiting ? app.watchSystem() : undefined), [app, waiting]);

  const blocked = system?.microphone === "blocked";
  const words: Record<
    StepName,
    { todo: string; done: string; action?: ReactNode; more: ReactNode }
  > = {
    key: {
      todo: "Add your OpenAI key",
      done: "Your OpenAI key works",
      more: <KeyForm focus />,
    },
    microphone: {
      todo: "Allow the microphone",
      done: "Microphone allowed",
      action: (
        <button
          type="button"
          className="button main"
          onClick={() => void app.allow("microphone")}
        >
          {blocked ? `Open ${platform.systemSettings}` : "Allow"}
        </button>
      ),
      more: blocked
        ? `Turn it on for ${platform.asksToType ? "YapYap" : "desktop apps"}. It's only on while you talk.`
        : "It's only on while you talk.",
    },
    typing: {
      todo: "Let YapYap type in other apps",
      done: "YapYap can type in other apps",
      action: (
        <button
          type="button"
          className="button main"
          onClick={() => void app.allow("typing")}
        >
          Open {platform.systemSettings}
        </button>
      ),
      more: (
        <>
          {typingSteps(system?.typingSetting)}{" "}
          {system?.typingSetting === "override" &&
            "Your Mac warns you about everything this allows. YapYap uses it to paste your words and to learn from your corrections."}
        </>
      ),
    },
    try: {
      todo: "Try it",
      done: "It works",
      action: !now && (
        <button
          type="button"
          className="button main"
          onClick={() => app.finishFirstRun()}
        >
          Start using YapYap
        </button>
      ),
      more: (
        <>
          {!app.tried && (
            <>
              {talk === "tap" ? "Press " : "Hold "}
              <PressableKeys />
              {talk === "tap"
                ? ", say hello, then press them again."
                : " and say hello."}
              {platform.functionKeyHint &&
                usesFunctionKey(shortcut) &&
                ` ${platform.functionKeyHint}`}
            </>
          )}
          <Practice done={app.tried} />
        </>
      ),
    },
  };

  return (
    <>
      <main className="page home">
        <div role="status">
          <h1>{now ? "Almost ready to talk." : "You're ready to talk."}</h1>
          <p className="sub">
            {now
              ? `${numbers[things] ?? things} quick ${things === 1 ? "thing" : "things"} first.`
              : "You can close this window. The shortcut keeps working."}
          </p>
        </div>
        <ol className="steps">
          {steps.map((step, index) => {
            const { todo, done, action, more } = words[step.name];
            const current = step.name === now;
            const open = current || (step.name === "try" && step.done);
            // An unchecked key is saved, but nobody knows yet if it works.
            const doneText =
              step.name === "key" && app.key === "saved"
                ? "Your OpenAI key is saved"
                : done;
            return (
              <li
                key={step.name}
                className={current ? "now" : step.done ? "done" : undefined}
                aria-current={current ? "step" : undefined}
              >
                <span className="number">
                  {step.done ? <Tick /> : index + 1}
                </span>
                <b>{step.done ? doneText : todo}</b>
                {open && action}
                {open && <div className="more">{more}</div>}
              </li>
            );
          })}
        </ol>
      </main>
      <Footer />
    </>
  );
}
