import { useState } from "react";
import { Choice, Switch } from "../controls.tsx";
import { useApp } from "../useApp.ts";

export function DictationPanel() {
  const app = useApp();
  const { showWords, tidy, check } = app.preferences;
  const [open, setOpen] = useState(false);
  return (
    <>
      <Switch
        name="Show words while I talk"
        on={showWords}
        onChange={(on) => app.setPreferences({ showWords: on })}
      />
      <Switch
        name="Tidy up what I say"
        hint="Fixes punctuation and drops ums."
        on={tidy}
        onChange={(on) => app.setPreferences({ tidy: on })}
      />
      <Choice
        name="Double-check the full recording"
        value={check}
        choices={[
          {
            value: "never",
            label: "Never",
            hint: "Fastest. Uses the live words as they are.",
          },
          {
            value: "needed",
            label: "When needed",
            hint: "Only when the live words look incomplete.",
          },
          {
            value: "always",
            label: "Always",
            hint: "Most accurate, and a little slower.",
          },
        ]}
        onChange={(value) => app.setPreferences({ check: value })}
      />
      {app.vocabulary && (
        <>
          <Switch
            name="Match the app I'm in"
            hint="Casual in chat, exact in code, with programming terms in coding apps."
            on={app.vocabulary.appContext}
            onChange={(on) =>
              void app.changeVocabulary((data) => ({ ...data, appContext: on }))
            }
          />
          <Switch
            name="Use words on my screen"
            hint="Helps with names and code. Only the unusual words are sent to OpenAI."
            on={app.vocabulary.screenWords}
            onChange={(on) =>
              void app.changeVocabulary((data) => ({
                ...data,
                screenWords: on,
              }))
            }
          />
        </>
      )}
      <div className="sends">
        <button
          type="button"
          className="link"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          What YapYap sends to OpenAI
        </button>
        {open && (
          <ul>
            <li>Your voice, to turn it into words.</li>
            <li>Those words, if you have them tidied up.</li>
            <li>Your vocabulary, as spelling hints for transcription.</li>
            <li>
              With Match the app I'm in on, the kind of app you're in, plus
              common programming terms in coding apps.
            </li>
            <li>
              With Use words on my screen on, YapYap reads visible text in the
              front window on your device when you start talking and sends only
              up to 40 unusual words (such as names, identifiers and file names)
              as spelling hints—never surrounding sentences, app names, window
              titles, password fields, private apps or anything that looks like
              a secret. Some Chromium or Electron apps keep accessibility
              enabled until restarted, which may use a little more memory. Turn
              it off here at any time.
            </li>
          </ul>
        )}
      </div>
    </>
  );
}
