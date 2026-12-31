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
        hint="Also keeps background noise from turning into words."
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
            hint: "Fastest. Skips the full recording.",
          },
          {
            value: "needed",
            label: "When needed",
            hint: "Only when the first result is missing or fails.",
          },
          {
            value: "always",
            label: "Always",
            hint: "Transcribes the full recording every time. A little slower.",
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
              With Use words on my screen on, up to 40 unusual words from the
              window you're in, like names and file names. The rest of the text
              stays on your device. Anything that looks like a password or key is
              left out, but YapYap can't recognise every one.
            </li>
          </ul>
        )}
      </div>
    </>
  );
}
