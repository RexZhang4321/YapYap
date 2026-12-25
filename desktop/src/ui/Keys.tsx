import { type KeyboardEvent, type PointerEvent, useRef } from "react";
import * as platform from "#platform";
import { drawnKey } from "../keyCaps.ts";
import { useApp } from "./useApp.ts";

function Cap({ name }: { name: string }) {
  const drawn = drawnKey(name);
  return (
    <kbd>
      {drawn ? (
        <svg viewBox="0 0 12 12" role="img" aria-label={drawn.name}>
          <path d={drawn.path} />
        </svg>
      ) : (
        name
      )}
    </kbd>
  );
}

/** Key caps for a stored shortcut, or while one is being pressed. */
export function Keys({
  shortcut,
  waiting,
}: {
  shortcut: string;
  waiting?: boolean;
}) {
  const keys = platform.shortcutKeys(shortcut);
  return (
    <span className={waiting ? "keys waiting" : "keys"}>
      {keys.length > 0 ? (
        keys.map((key) => <Cap key={key} name={key} />)
      ) : (
        <kbd>…</kbd>
      )}
    </span>
  );
}

/** The shortcut's key caps, which work like the keys when pressed on screen. */
export function PressableKeys() {
  const app = useApp();
  const down = useRef(false);
  const { shortcut, talk } = app.preferences;
  const press = () => {
    if (down.current) return;
    down.current = true;
    app.dictations.press();
  };
  const release = () => {
    if (!down.current) return;
    down.current = false;
    app.dictations.release();
  };
  const onKey = (event: KeyboardEvent) => {
    if (event.key !== " " && event.key !== "Enter") return;
    event.preventDefault();
    if (event.type === "keyup") release();
    else if (!event.repeat) press();
  };
  return (
    <button
      type="button"
      className={app.dictations.recording ? "combo held" : "combo"}
      aria-label={`${talk === "tap" ? "Press" : "Hold"} ${platform.shortcutName(shortcut)}`}
      // Keep the cursor in the text box the words are for.
      onMouseDown={(event) => event.preventDefault()}
      onPointerDown={(event: PointerEvent<HTMLButtonElement>) => {
        if (event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        press();
      }}
      onPointerUp={release}
      onPointerCancel={release}
      onLostPointerCapture={release}
      onKeyDown={onKey}
      onKeyUp={onKey}
      onBlur={release}
    >
      <Keys shortcut={shortcut} />
    </button>
  );
}
