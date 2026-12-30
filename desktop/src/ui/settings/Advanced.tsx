import { useState } from "react";
import * as platform from "#platform";
import { devBuild } from "../../build.ts";
import { seconds } from "../../format.ts";
import type { Step, Timings } from "../../timings.ts";
import { CopyButton, Option } from "../controls.tsx";
import { useApp } from "../useApp.ts";

const steps: Record<Step, string> = {
  closing: "Closing the recording",
  realtime: "Realtime reply",
  live: "Last live words",
  recording: "Checking the recording",
  tidying: "Tidying up",
  pasting: "Pasting",
};

function Details({ timings }: { timings: Timings }) {
  const rows = timings.steps.map(({ step, ms }) => [
    steps[step],
    `${(ms / 1000).toFixed(2)} s`,
  ]);
  if (timings.get("tidying") === null)
    rows.splice(-1, 0, [steps.tidying, "Not needed"]);
  return (
    <ul className="rows">
      {rows.map(([name, value]) => (
        <li key={name}>
          <span>{name}</span>
          <span>{value}</span>
        </li>
      ))}
    </ul>
  );
}

function LastDictation() {
  const app = useApp();
  const [open, setOpen] = useState(false);
  const { last } = app.dictations;
  const after =
    app.preferences.talk === "tap" ? "after you stopped" : "after you let go";
  return (
    <Option
      name="Last dictation"
      hint={
        last
          ? `Pasted ${seconds(last.total ?? 0)} ${after}.`
          : "Nothing yet since YapYap opened."
      }
      below={open && last && <Details timings={last} />}
    >
      {last && (
        <button
          type="button"
          className="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          Details
        </button>
      )}
    </Option>
  );
}

function PasteTest() {
  const app = useApp();
  const test = app.pasteTest;
  const counting = test !== null && "countdown" in test;
  return (
    <div className="paste-test">
      <button
        type="button"
        className="button"
        disabled={counting}
        onClick={() => void app.testPaste()}
      >
        Test a paste
      </button>
      <span className="hint" role="status">
        {test === null
          ? "Then click a text box in any app. YapYap pastes a short line there."
          : "countdown" in test
            ? `Click a text box now. Pasting in ${test.countdown}…`
            : test.result}
      </span>
    </div>
  );
}

function Happened() {
  const app = useApp();
  const time = new Intl.DateTimeFormat(undefined, { timeStyle: "medium" });
  const copy = () =>
    app.copy(
      [
        `YapYap ${app.version} on ${platform.platformName}`,
        ...app.events.map(
          (event) => `${new Date(event.at).toISOString()} ${event.text}`,
        ),
      ].join("\n"),
    );
  return (
    <div className="happened">
      <p className="hint">
        What happened lately. It never includes what you said.
      </p>
      {app.events.length === 0 ? (
        <p className="hint">Nothing yet.</p>
      ) : (
        <>
          <ol tabIndex={0} aria-label="What happened lately">
            {app.events.map((event, index) => (
              <li key={app.events.length - index}>
                <time>{time.format(event.at)}</time>
                <span>{event.text}</span>
              </li>
            ))}
          </ol>
          <CopyButton onCopy={copy} label="Copy all" />
        </>
      )}
    </div>
  );
}

function Version() {
  const app = useApp();
  const { update, updateCheck } = app;
  const waiting = update.state !== "idle";
  const hint = () => {
    if (update.state === "ready" || update.state === "waiting")
      return `YapYap ${update.version} is ready.`;
    if (waiting || updateCheck?.state === "checking") return "Checking…";
    switch (updateCheck?.state) {
      case "latest":
        return "Up to date.";
      case "failed":
        return "Couldn't check. Are you online?";
      case "busy":
        return "Already checking.";
      default:
        return "It looks for updates each time it opens.";
    }
  };
  if (devBuild)
    return (
      <Option
        name={`YapYap ${app.version}`}
        hint="A dev build. It doesn't update itself."
      />
    );
  return (
    <Option
      name={`YapYap ${app.version}`}
      hint={<span role="status">{hint()}</span>}
    >
      {update.state === "ready" ? (
        <button
          type="button"
          className="button main"
          onClick={() => app.restartToUpdate()}
        >
          Restart to update
        </button>
      ) : (
        <button
          type="button"
          className="button"
          disabled={waiting || updateCheck?.state === "checking"}
          onClick={() => void app.checkForUpdates()}
        >
          {updateCheck ? "Check again" : "Check now"}
        </button>
      )}
    </Option>
  );
}

export function Advanced() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <LastDictation />
      <Option
        name="Troubleshooting"
        hint="Test a paste, or see what happened."
        below={
          open && (
            <div className="trouble">
              <PasteTest />
              <Happened />
            </div>
          )
        }
      >
        <button
          type="button"
          className="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          {open ? "Close" : "Open"}
        </button>
      </Option>
      <Version />
    </>
  );
}
