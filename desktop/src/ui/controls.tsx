import { type ReactNode, useEffect, useId, useState } from "react";

/** One line in Settings: a name, a short explanation, and a control. */
export function Option({
  name,
  hint,
  children,
  below,
  tall,
}: {
  name: ReactNode;
  hint?: ReactNode;
  children?: ReactNode;
  below?: ReactNode;
  /** The control is too wide to stand beside the name. */
  tall?: boolean;
}) {
  return (
    <div className={tall ? "option tall" : "option"}>
      <div className="about">
        <b>{name}</b>
        {hint && <span className="hint">{hint}</span>}
      </div>
      {children}
      {below}
    </div>
  );
}

export function Switch({
  name,
  hint,
  on,
  onChange,
}: {
  name: string;
  hint?: string;
  on: boolean;
  onChange: (on: boolean) => void;
}) {
  const id = useId();
  return (
    <Option
      name={<span id={`${id}-name`}>{name}</span>}
      hint={hint && <span id={`${id}-hint`}>{hint}</span>}
    >
      <button
        type="button"
        role="switch"
        className="switch"
        aria-checked={on}
        aria-labelledby={`${id}-name`}
        aria-describedby={hint ? `${id}-hint` : undefined}
        onClick={() => onChange(!on)}
      />
    </Option>
  );
}

/** A few choices side by side. The hint explains the chosen one. */
export function Choice<T extends string>({
  name,
  value,
  choices,
  onChange,
}: {
  name: string;
  value: T;
  choices: readonly { value: T; label: string; hint: string }[];
  onChange: (value: T) => void;
}) {
  return (
    <Option
      name={name}
      hint={choices.find((choice) => choice.value === value)?.hint}
      tall={choices.length > 2}
    >
      <div className="choices" role="group" aria-label={name}>
        {choices.map((choice) => (
          <button
            key={choice.value}
            type="button"
            aria-pressed={choice.value === value}
            onClick={() => onChange(choice.value)}
          >
            {choice.label}
          </button>
        ))}
      </div>
    </Option>
  );
}

/** Asks in place before doing something that can't be undone. */
export function ConfirmButton({
  label,
  question,
  onConfirm,
}: {
  label: string;
  question: string;
  onConfirm: () => void;
}) {
  const [asking, setAsking] = useState(false);
  useEffect(() => {
    if (!asking) return;
    const timer = setTimeout(() => setAsking(false), 4000);
    return () => clearTimeout(timer);
  }, [asking]);
  return (
    <button
      type="button"
      className={asking ? "button quiet sure" : "button quiet"}
      onBlur={() => setAsking(false)}
      onClick={() => {
        setAsking(!asking);
        if (asking) onConfirm();
      }}
    >
      {asking ? question : label}
    </button>
  );
}

/** Says what happened on the button itself, then turns back. */
export function CopyButton({
  onCopy,
  label = "Copy",
  className = "button",
}: {
  onCopy: () => Promise<boolean>;
  label?: string;
  className?: string;
}) {
  const [said, setSaid] = useState<string | null>(null);
  useEffect(() => {
    if (said === null) return;
    const timer = setTimeout(() => setSaid(null), 1400);
    return () => clearTimeout(timer);
  }, [said]);
  return (
    <button
      type="button"
      className={className}
      onClick={async () => setSaid((await onCopy()) ? "Copied" : "Try again")}
    >
      <span aria-live="polite">{said ?? label}</span>
    </button>
  );
}
