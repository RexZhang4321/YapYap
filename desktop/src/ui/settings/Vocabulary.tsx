import { type SubmitEvent, useState } from "react";
import {
  parseTerms,
  RULE_MIN_COUNT,
  termProblem,
} from "../../personalization.ts";
import { Switch } from "../controls.tsx";
import { useApp } from "../useApp.ts";

export function Vocabulary() {
  const app = useApp();
  const data = app.vocabulary;
  const [text, setText] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  if (!data) return null;

  const add = async (event: SubmitEvent) => {
    event.preventDefault();
    const terms = parseTerms(text);
    if (terms.length === 0) return;
    const wrong = terms.map(termProblem).find((reason) => reason !== null);
    if (wrong) {
      setProblem(wrong);
      return;
    }
    const saved = await app.addTerms(terms);
    setProblem(saved ? null : "Couldn't save that. Try again.");
    if (saved) setText("");
  };
  const remove = (gone: string) =>
    void app.changeVocabulary((now) => ({
      ...now,
      terms: now.terms.filter((term) => term.text !== gone),
    }));
  const terms = data.terms.filter((term) => !term.learned);
  // A word that was only learned, without a mistake to correct.
  const words = data.terms.filter(
    (term) =>
      term.learned &&
      !data.corrections.some((fix) => fix.meant === term.text),
  );

  return (
    <>
      <section className="block">
        <h2>Names and words to get right</h2>
        <form onSubmit={add}>
          <input
            type="text"
            className="field"
            placeholder="Add one and press Enter"
            aria-label="Add a name or word"
            aria-invalid={problem !== null}
            aria-describedby="term-problem"
            autoComplete="off"
            spellCheck={false}
            value={text}
            onChange={(event) => {
              setText(event.target.value);
              setProblem(null);
            }}
          />
          <p id="term-problem" className="problem" role="alert">
            {problem}
          </p>
        </form>
        <ul className="chips">
          {terms.map((term) => (
            <li key={term.text}>
              {term.text}
              <button
                type="button"
                aria-label={`Remove ${term.text}`}
                onClick={() => remove(term.text)}
              >
                ×
              </button>
            </li>
          ))}
        </ul>
      </section>
      {(data.corrections.length > 0 || words.length > 0) && (
        <section className="block">
          <h2>Learned from your corrections</h2>
          <ul className="learned">
            {data.corrections.map(({ heard, meant, count }) => (
              <li key={`${heard}→${meant}`}>
                <span>
                  <s>{heard}</s> {meant}
                  {count < RULE_MIN_COUNT && (
                    <span className="hint"> Once so far</span>
                  )}
                </span>
                <button
                  type="button"
                  className="button quiet"
                  onClick={() => void app.forgetLearned(heard, meant)}
                >
                  Forget
                </button>
              </li>
            ))}
            {words.map(({ text: word }) => (
              <li key={word}>
                <span>{word}</span>
                <button
                  type="button"
                  className="button quiet"
                  onClick={() => remove(word)}
                >
                  Forget
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
      <Switch
        name="Learn from my corrections"
        hint="Fix a word twice, and YapYap gets it right."
        on={data.learnCorrections}
        onChange={(on) =>
          void app.changeVocabulary((now) => ({
            ...now,
            learnCorrections: on,
          }))
        }
      />
    </>
  );
}
