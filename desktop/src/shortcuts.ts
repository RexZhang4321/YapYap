export interface ShortcutKey {
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
  repeat: boolean;
}

const namedKeys: Readonly<Record<string, string>> = {
  Space: "Space",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Insert: "Insert",
  Delete: "Delete",
};

/** The modifiers being held, in the order a shortcut is stored in. */
export function heldModifiers(event: Omit<ShortcutKey, "code" | "repeat">) {
  return [
    event.ctrlKey && "Ctrl",
    event.altKey && "Alt",
    event.shiftKey && "Shift",
    event.metaKey && "Super",
  ].filter((name): name is string => typeof name === "string");
}

export function isModifier(code: string): boolean {
  return /^(Control|Alt|Shift|Meta|OS)/.test(code);
}

/** F1 to F12 need Fn on keyboards where they control sound and music. */
export function usesFunctionKey(shortcut: string): boolean {
  return /\+F\d+$/.test(shortcut);
}

export function shortcutFromKey(event: ShortcutKey): string | null {
  const { code } = event;
  if (event.repeat || isModifier(code)) return null;
  const key = /^Key[A-Z]$/.test(code)
    ? code.slice(3)
    : /^Digit[0-9]$/.test(code)
      ? code.slice(5)
      : /^F([1-9]|1[0-9]|2[0-4])$/.test(code)
        ? code
        : namedKeys[code];
  if (!key || (!event.ctrlKey && !event.altKey && !event.metaKey)) return null;
  return [...heldModifiers(event), key].join("+");
}

/** Ctrl, Alt or the system key, with one other key. */
export function acceptableShortcut(shortcut: string): boolean {
  return (
    /^(?:(?:Ctrl|Alt|Shift|Super)\+)+(?:[A-Z0-9]|F(?:[1-9]|1[0-9]|2[0-4])|Space|Up|Down|Left|Right|Home|End|PageUp|PageDown|Insert|Delete)$/.test(
      shortcut,
    ) && /(Ctrl|Alt|Super)\+/.test(shortcut)
  );
}

/**
 * Esc, alone and with the modifiers of the shortcut: they are still down when
 * someone changes their mind while holding it.
 */
export function cancelShortcuts(shortcut: string | null): string[] {
  const modifiers = shortcut?.split("+").slice(0, -1).join("+");
  return modifiers ? ["Escape", `${modifiers}+Escape`] : ["Escape"];
}

// Registration is transactional: a conflict leaves the working shortcut intact.
export class ShortcutBinding {
  active: string | null = null;
  private changing = false;
  private suspended = false;
  constructor(
    private readonly register: (shortcut: string) => Promise<void>,
    private readonly unregister: (shortcut: string) => Promise<void>,
  ) {}

  get available() {
    return this.active !== null && !this.suspended;
  }

  async apply(next: string): Promise<boolean> {
    if (this.changing) return false;
    if (next === this.active) {
      await this.resume();
      return true;
    }
    this.changing = true;
    const previous = this.active;
    try {
      try {
        await this.register(next);
      } catch (error) {
        await this.resume();
        throw error;
      }
      try {
        if (previous && !this.suspended) await this.unregister(previous);
      } catch (error) {
        await this.unregister(next).catch(() => undefined);
        throw error;
      }
      this.active = next;
      this.suspended = false;
      return true;
    } finally {
      this.changing = false;
    }
  }

  async suspend() {
    if (this.changing || this.suspended) return;
    if (this.active) await this.unregister(this.active);
    this.suspended = true;
  }

  async resume() {
    if (!this.suspended) return;
    if (this.active) await this.register(this.active);
    this.suspended = false;
  }
}

// Takes a key from other apps only while it is needed. Changes run one after
// another, so a slow registration can't leave the key taken afterwards.
export class ScopedShortcut {
  private wanted = false;
  private registered = false;
  private running: Promise<void> | null = null;
  private refused = false;
  constructor(
    private readonly register: () => Promise<void>,
    private readonly unregister: () => Promise<void>,
  ) {}

  setActive(active: boolean): Promise<void> {
    this.wanted = active;
    if (!active) this.refused = false;
    if (
      !this.running &&
      this.wanted !== this.registered &&
      !(active && this.refused)
    )
      this.running = this.reconcile().finally(() => {
        this.running = null;
      });
    return this.running ?? Promise.resolve();
  }

  private async reconcile() {
    while (this.wanted !== this.registered) {
      const next = this.wanted;
      try {
        if (next) await this.register();
        else await this.unregister();
        this.registered = next;
      } catch {
        // Another app has the key. Don't keep asking; the next dictation may.
        if (next) this.refused = this.wanted;
        return;
      }
    }
  }
}
