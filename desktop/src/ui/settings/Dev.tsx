import { useId } from "react";
import type { Engine } from "../../preferences.ts";
import { Option } from "../controls.tsx";
import { useApp } from "../useApp.ts";

const models: readonly { value: Engine; name: string; hint: string }[] = [
  {
    value: "today",
    name: "Today's models",
    hint: "Live words, then a clean-up when needed. About 1.8¢ a minute.",
  },
  {
    value: "realtime-mini",
    name: "GPT Realtime 2.1 mini",
    hint: "Writes the final text in one step. About 2.4¢ a minute with live words, 0.7¢ without.",
  },
  {
    value: "realtime",
    name: "GPT Realtime 2.1",
    hint: "The same with the bigger model. About 5¢ a minute with live words, 3.3¢ without.",
  },
];

const modelName: Record<Engine, string> = {
  today: "Today's models",
  "realtime-mini": "GPT Realtime 2.1 mini",
  realtime: "GPT Realtime 2.1",
};

export function Dev() {
  const app = useApp();
  const groupId = useId();
  const { engine, showWords, tidy } = app.preferences;
  const { recent } = app.dictations;
  const screenWords = app.lastScreenWords;
  return (
    <>
      <Option
        name="Speech model"
        hint="Applies from the next dictation."
        tall
        below={
          <>
            <div className="radios" role="radiogroup" aria-label="Speech model">
              {models.map((choice) => {
                const id = `${groupId}-${choice.value}`;
                return (
                  <label key={choice.value} className="radio">
                    <input
                      type="radio"
                      name={groupId}
                      value={choice.value}
                      checked={engine === choice.value}
                      aria-labelledby={`${id}-name`}
                      aria-describedby={`${id}-hint`}
                      onChange={() =>
                        app.setPreferences({ engine: choice.value })
                      }
                    />
                    <span>
                      <b id={`${id}-name`}>{choice.name}</b>
                      <span id={`${id}-hint`} className="hint">
                        {choice.hint}
                      </span>
                    </span>
                  </label>
                );
              })}
            </div>
            {!tidy ? (
              <p className="problem" role="status">
                Tidy up what I say is off, so today's models are used until it
                is on.
              </p>
            ) : (
              engine !== "today" &&
              !showWords && (
                <p className="problem" role="status">
                  Show words while I talk is off, so noise without speech can
                  turn into made-up text.
                </p>
              )
            )}
          </>
        }
      />
      <Option
        name="Last dictations"
        hint={
          recent.length === 0
            ? "Nothing yet since YapYap opened."
            : "The newest five that were pasted right away."
        }
        below={
          recent.length > 0 && (
            <ul className="rows">
              {recent.map((item, index) => {
                const notes: string[] = [];
                if (item.fallback) notes.push("fell back to today's models");
                if (item.tidied) notes.push("tidied");
                const label =
                  notes.length > 0
                    ? `${modelName[item.engine]} · ${notes.join(", ")}`
                    : modelName[item.engine];
                return (
                  <li key={recent.length - index}>
                    <span>{label}</span>
                    <span>{`${((item.total ?? 0) / 1000).toFixed(2)} s`}</span>
                  </li>
                );
              })}
            </ul>
          )
        }
      />
      <Option
        name="Words on your screen"
        hint={
          !screenWords
            ? "No screen read yet since YapYap opened."
            : `${screenWords.words.length} ${screenWords.words.length === 1 ? "word" : "words"} · ${screenWords.charsRead.toLocaleString()} chars read · ${screenWords.tookMs} ms`
        }
        below={
          screenWords && (
            <>
              {screenWords.reason && (
                <p className="hint">{screenWords.reason}</p>
              )}
              {screenWords.words.length > 0 && (
                <ul
                  className="chips plain"
                  aria-label="Words picked from the screen"
                >
                  {screenWords.words.map((word) => (
                    <li key={word}>{word}</li>
                  ))}
                </ul>
              )}
            </>
          )
        }
      />
    </>
  );
}
