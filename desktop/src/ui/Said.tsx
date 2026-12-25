import { useState } from "react";
import type { Entry } from "../dictations.ts";
import { ago } from "../format.ts";
import { CopyButton } from "./controls.tsx";
import { useApp, useNow } from "./useApp.ts";

const SHOWN = 3;
/** Longer texts are folded, so one dictation doesn't fill the window. */
const LONG = 320;

function Item({ entry, now }: { entry: Entry; now: number }) {
  const app = useApp();
  const [unfolded, setUnfolded] = useState(false);
  const [original, setOriginal] = useState(false);
  const text = original && entry.original ? entry.original : entry.text;
  const long = text.length > LONG;
  return (
    <li>
      <p className={long && !unfolded ? "folded" : undefined}>{text}</p>
      <div className="about-words">
        <time dateTime={new Date(entry.at).toISOString()}>
          {ago(entry.at, now)}
        </time>
        {!entry.placed && !entry.copied && (
          <span className="unplaced">Not pasted</span>
        )}
        {long && (
          <button
            type="button"
            className="link"
            onClick={() => setUnfolded(!unfolded)}
          >
            {unfolded ? "Show less" : "Show all"}
          </button>
        )}
        {entry.original && (
          <button
            type="button"
            className="link later"
            onClick={() => setOriginal(!original)}
          >
            {original ? "Show tidied" : "Show original"}
          </button>
        )}
      </div>
      <CopyButton onCopy={() => app.copy(text, entry)} />
    </li>
  );
}

/** What was said lately. */
export function Said() {
  const app = useApp();
  const now = useNow(20_000);
  const [all, setAll] = useState(false);
  const { entries } = app.dictations;
  if (entries.length === 0) return null;
  const shown = all ? entries : entries.slice(0, SHOWN);
  const more = entries.length - shown.length;
  return (
    <section aria-label="What you said">
      <ul className="said">
        {shown.map((entry) => (
          <Item key={entry.id} entry={entry} now={now} />
        ))}
      </ul>
      <p className="forgets">
        YapYap forgets these when you quit.
        {more > 0 && (
          <button type="button" className="link" onClick={() => setAll(true)}>
            Show {more} more
          </button>
        )}
      </p>
    </section>
  );
}
