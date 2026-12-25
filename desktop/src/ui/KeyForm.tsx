import { type SubmitEvent, useRef, useState } from "react";
import { keyMessage } from "../messages.ts";
import { useApp } from "./useApp.ts";

/** Takes an OpenAI key. The key leaves this window at once and never returns. */
export function KeyForm({
  save = "Save",
  onSaved,
  onCancel,
  focus,
}: {
  save?: string;
  onSaved?: () => void;
  onCancel?: () => void;
  focus?: boolean;
}) {
  const app = useApp();
  const input = useRef<HTMLInputElement>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    if (app.checkingKey || !input.current) return;
    const key = input.current.value;
    input.current.value = "";
    setProblem(null);
    const code = await app.saveKey(key);
    if (code === null) onSaved?.();
    else {
      setProblem(keyMessage(code));
      input.current?.focus();
    }
  };
  return (
    <form className="key-form" onSubmit={submit}>
      <div className="field-row">
        <input
          ref={input}
          className="field"
          type="password"
          placeholder="Paste your key"
          aria-label="OpenAI key"
          aria-invalid={problem !== null}
          aria-describedby="key-problem"
          autoComplete="off"
          spellCheck={false}
          autoFocus={focus}
          disabled={app.checkingKey}
          onKeyDown={(event) => {
            if (event.key === "Escape") onCancel?.();
          }}
        />
        <button
          type="submit"
          className="button main"
          disabled={app.checkingKey}
        >
          {app.checkingKey ? "Checking…" : save}
        </button>
        {onCancel && (
          <button type="button" className="button quiet" onClick={onCancel}>
            Cancel
          </button>
        )}
      </div>
      <p id="key-problem" className="problem" role="alert">
        {problem}
      </p>
      <button
        type="button"
        className="link"
        onClick={() => app.openPage("openai-keys")}
      >
        Where do I get a key?
      </button>
    </form>
  );
}
