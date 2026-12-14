import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  addTerms,
  learnedMessage,
  RULE_MIN_COUNT,
  type Learned,
  type Personalization,
} from "../personalization";
import { ui } from "./store";
import { useUi } from "./View";

const CHANGED = "yapyap-personalization-changed";
const empty: Personalization = {
  appContext: true,
  learnCorrections: true,
  terms: [],
  corrections: [],
};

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
                {fix.count < RULE_MIN_COUNT && (
                  <span className="hint">{" seen once"}</span>
                )}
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
          checked={data.learnCorrections}
          disabled={active}
          onChange={(event) =>
            void save(
              { ...data, learnCorrections: event.target.checked },
              event.target.checked
                ? "Learning from your corrections is on."
                : "Learning from your corrections is off.",
            )
          }
        />
        <span>
          {"Learn from words you correct after dictating"}
          <span className="hint">
            {
              "For a minute after each paste, YapYap rereads that text field on this device. When you fix a misheard word, it learns the spelling, and after the same fix twice it corrects it for you. Field text is never saved or sent; password fields and password managers are skipped."
            }
          </span>
        </span>
      </label>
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

/** Shows what YapYap just learned from an edit, with Undo. */
export function LearnedNotice() {
  const [learned, setLearned] = useState<Learned[] | null>(null);
  const [status, setStatus] = useState("");
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    listen<Learned[]>("personalization-learned", (event) => {
      if (!Array.isArray(event.payload) || event.payload.length === 0) return;
      setLearned(event.payload);
      setStatus("");
      window.dispatchEvent(new Event(CHANGED));
    })
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
  if (!learned && !status) return null;
  return (
    <section
      className="learned-notice"
      role="status"
      aria-label="Learned words"
    >
      <p>{learned ? learnedMessage(learned) : status}</p>
      {learned && (
        <div className="row">
          <button
            type="button"
            onClick={() => {
              const items = learned;
              setLearned(null);
              void Promise.all(
                items.map((item) =>
                  invoke("forget_learned", {
                    heard: item.heard,
                    meant: item.meant,
                  }),
                ),
              )
                .then(() => {
                  setStatus("Undone. YapYap forgot that fix.");
                  setTimeout(() => setStatus(""), 5000);
                })
                .catch(() => setStatus("Undo failed. Remove it in Settings."))
                .finally(() => window.dispatchEvent(new Event(CHANGED)));
            }}
          >
            {"Undo"}
          </button>
          <button
            type="button"
            className="quiet-button"
            onClick={() => setLearned(null)}
          >
            {"Dismiss"}
          </button>
        </div>
      )}
    </section>
  );
}
