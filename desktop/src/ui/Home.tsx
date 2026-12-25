import { useEffect, useState } from "react";
import * as platform from "#platform";
import { type HomeAction, homeView } from "../homeView.ts";
import { Clip } from "./Clip.tsx";
import { ConfirmButton } from "./controls.tsx";
import { Footer } from "./Footer.tsx";
import { KeyForm } from "./KeyForm.tsx";
import { PressableKeys } from "./Keys.tsx";
import { Said } from "./Said.tsx";
import { useApp } from "./useApp.ts";
import { VoiceLine } from "./VoiceLine.tsx";

export function Home() {
  const app = useApp();
  const { dictations } = app;
  const view = homeView(app);
  const [replacing, setReplacing] = useState(false);
  // Without any key there is nothing else to do, so the box is already open.
  const entering =
    view.actions.includes("key") &&
    (replacing || (app.key === "missing" && view.kind === "key"));

  // The headline goes away by itself once it's allowed in the system's settings.
  const asking = view.actions.some((action) =>
    ["microphone", "typing"].includes(action),
  );
  useEffect(() => (asking ? app.watchSystem() : undefined), [app, asking]);

  const labels: Record<HomeAction, string> = {
    key: app.key === "missing" ? "Add your key" : "Replace key",
    "check-key": app.checkingKey ? "Checking…" : "Check again",
    unlock: "Unlock",
    billing: "Check your credit",
    again: "Try again",
    none: "",
    microphone:
      app.system?.microphone === "ask"
        ? "Allow the microphone"
        : `Open ${platform.systemSettings}`,
    typing: `Open ${platform.systemSettings}`,
    shortcut: "Change shortcut",
  };
  const act: Record<HomeAction, () => void> = {
    key: () => setReplacing(true),
    "check-key": () => void app.lookForKeyAgain(),
    unlock: () => void app.unlockKey(),
    billing: () => app.openPage("openai-billing"),
    again: () => void dictations.retry(),
    none: () => {},
    microphone: () => void app.allow("microphone"),
    typing: () => void app.allow("typing"),
    shortcut: () => app.go("general"),
  };
  const discardAll = () => {
    for (const { dictation } of dictations.kept) dictations.discard(dictation);
  };
  const mode = dictations.recording
    ? "listen"
    : dictations.processing
      ? "work"
      : "rest";

  return (
    <>
      <main className="page home">
        <div role="status">
          <h1>
            {view.say ?? (
              <>
                {app.preferences.talk === "tap" ? "Press" : "Hold"}{" "}
                <PressableKeys /> and talk.
              </>
            )}
          </h1>
          <p className="sub">{view.sub}</p>
        </div>

        {view.kind === "ready" && (
          <VoiceLine mode={mode} count={58} height={44} className="line" />
        )}

        {entering ? (
          <KeyForm
            focus={replacing}
            save={dictations.kept.length > 0 ? "Save and finish" : "Save"}
            onSaved={() => setReplacing(false)}
            onCancel={replacing ? () => setReplacing(false) : undefined}
          />
        ) : (
          (view.actions.length > 0 || view.kind === "kept") && (
            <div className="actions">
              {view.actions.map((action, index) => (
                <button
                  key={action}
                  type="button"
                  className={index === 0 ? "button main" : "button"}
                  onClick={act[action]}
                >
                  {labels[action]}
                </button>
              ))}
              {view.kind === "kept" && (
                <ConfirmButton
                  label={
                    dictations.kept.length === 1
                      ? "Discard recording"
                      : "Discard recordings"
                  }
                  question="Discard for good?"
                  onConfirm={discardAll}
                />
              )}
            </div>
          )
        )}

        {dictations.stalled && (
          <div className="actions">
            <span className="hint">OpenAI is taking longer than usual.</span>
            <button
              type="button"
              className="button"
              onClick={() => dictations.stopWaiting()}
            >
              Stop waiting
            </button>
          </div>
        )}

        {dictations.kept.map((kept) => (
          <Clip
            key={kept.dictation.id}
            kept={kept}
            alone={dictations.kept.length === 1}
          />
        ))}
        <Said />
      </main>
      <Footer microphone />
    </>
  );
}
