import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  addTerms,
  learnedSummary,
  type Learned,
  type Personalization,
} from "../personalization";
import { ui } from "./store";
import { useUi } from "./View";

const CHANGED = "yapyap-personalization-changed";
const empty: Personalization = { appContext: true, terms: [], corrections: [] };

export function VocabularySettings() {
  const [data, setData] = useState<Personalization | null>(null);
  const [draft, setDraft] = useState("");
  const [status, setStatus] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);
  const active = useUi(ui.active);

  async function load() {
    try {
      setData(await invoke<Personalization>("get_personalization"));
    } catch {
      setData(empty);
      setStatus("Your vocabulary could not be loaded.");
    }
  }
  useEffect(() => {
    void load();
    const refresh = () => void load();
    window.addEventListener(CHANGED, refresh);
    return () => window.removeEventListener(CHANGED, refresh);
  }, []);

  async function save(next: Personalization, done: string) {
    try {
      setData(
        await invoke<Personalization>("save_personalization", { data: next }),
      );
      setStatus(done);
    } catch {
      setStatus("Changes could not be saved. Try again.");
    }
  }

  if (!data) return null;
  const terms = data.terms;
  const fixes = data.corrections;
  return (
    <section className="settings-section" aria-labelledby="vocabulary-heading">
      <h3 id="vocabulary-heading">{"Vocabulary and context"}</h3>
      <p className="hint">
        {
          "Names and terms you use often. They are sent to OpenAI as spelling hints and fixed to your casing. Stored only on this device."
        }
      </p>
      <form
        className="row"
        onSubmit={(event) => {
          event.preventDefault();
          if (!draft.trim()) return;
          void save(addTerms(data, draft), "Vocabulary saved.");
          setDraft("");
        }}
      >
        <label className="sr-only" htmlFor="vocabulary-input">
          {"Add words, separated by commas"}
        </label>
        <input
          id="vocabulary-input"
          value={draft}
          placeholder="YapYap, Tauri, Jingxuan"
          spellCheck={false}
          disabled={active}
          onChange={(event) => setDraft(event.target.value)}
        />
        <button type="submit" disabled={active || !draft.trim()}>
          {"Add"}
        </button>
      </form>
      {terms.length > 0 && (
        <ul className="vocabulary-list" aria-label="Your vocabulary">
          {terms.map((term) => (
            <li key={term.text}>
              <span>{term.text}</span>
              {term.learned && <span className="hint">{" learned"}</span>}
              <button
                type="button"
                className="quiet-button"
                aria-label={`Remove ${term.text}`}
                disabled={active}
                onClick={() =>
                  void save(
                    { ...data, terms: terms.filter((t) => t !== term) },
                    `Removed ${term.text}.`,
                  )
                }
              >
                {"Remove"}
              </button>
            </li>
          ))}
        </ul>
      )}
      {fixes.length > 0 && (
        <>
          <h4>{"Learned fixes"}</h4>
          <ul className="vocabulary-list" aria-label="Learned fixes">
            {fixes.map((fix) => (
              <li key={fix.heard}>
                <span>{`“${fix.heard}” → “${fix.meant}”`}</span>
                <button
                  type="button"
                  className="quiet-button"
                  aria-label={`Forget the fix for ${fix.heard}`}
                  disabled={active}
                  onClick={() =>
                    void save(
                      { ...data, corrections: fixes.filter((f) => f !== fix) },
                      `Forgot the fix for “${fix.heard}”.`,
                    )
                  }
                >
                  {"Forget"}
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
      <label className="check-row">
        <input
          type="checkbox"
          checked={data.appContext}
          disabled={active}
          onChange={(event) =>
            void save(
              { ...data, appContext: event.target.checked },
              event.target.checked
                ? "App context is on."
                : "App context is off.",
            )
          }
        />
        <span>
          {"Adapt to the app you're dictating into"}
          <span className="hint">
            {
              "YapYap checks which kind of app is in front (code editor, terminal, chat, email or document) and sends only that kind to OpenAI. It never reads window titles or text."
            }
          </span>
        </span>
      </label>
      {(terms.length > 0 || fixes.length > 0) && (
        <button
          type="button"
          className="quiet-button"
          disabled={active}
          onClick={() => {
            if (!confirmClear) {
              setConfirmClear(true);
              return;
            }
            setConfirmClear(false);
            void save(
              { ...data, terms: [], corrections: [] },
              "Vocabulary and learned fixes cleared.",
            );
          }}
          onBlur={() => setConfirmClear(false)}
        >
          {confirmClear
            ? "Select again to clear everything"
            : "Clear vocabulary and learned fixes"}
        </button>
      )}
      <p className="hint" role="status">
        {status}
      </p>
    </section>
  );
}

/** Lets the user correct misheard words in a transcript so YapYap learns them. */
export function FixWords({ text, label }: { text: string; label: string }) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(text);
  const [status, setStatus] = useState("");
  useEffect(() => {
    setEditing(false);
    setDraft(text);
    setStatus("");
  }, [text]);
  if (!text) return null;
  return (
    <div className="fix-words">
      {!editing ? (
        <button
          type="button"
          onClick={() => {
            setDraft(text);
            setStatus("");
            setEditing(true);
          }}
        >
          {"Fix a word"}
        </button>
      ) : (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void invoke<Learned[]>("learn_correction", {
              original: text,
              corrected: draft,
            })
              .then((learned) => {
                setStatus(learnedSummary(learned));
                if (learned.length > 0) {
                  setEditing(false);
                  window.dispatchEvent(new Event(CHANGED));
                }
              })
              .catch(() => setStatus("YapYap could not save this fix."));
          }}
        >
          <label htmlFor={`fix-${label}`}>
            {"Correct the misheard words, then choose Learn"}
          </label>
          <textarea
            id={`fix-${label}`}
            rows={3}
            value={draft}
            spellCheck={false}
            onChange={(event) => setDraft(event.target.value)}
          />
          <div className="row">
            <button
              type="submit"
              className="primary-button"
              disabled={draft === text}
            >
              {"Learn"}
            </button>
            <button type="button" onClick={() => setEditing(false)}>
              {"Cancel"}
            </button>
          </div>
        </form>
      )}
      <p className="hint" role="status">
        {status}
      </p>
    </div>
  );
}

export function CurrentFixWords() {
  const text = useUi(() => ui.snapshot("transcript").value);
  return <FixWords text={text} label="current" />;
}
