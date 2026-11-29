import {
  type ShortcutEvent,
} from "@tauri-apps/plugin-global-shortcut";
import {
  cancelShortcuts,
  formatShortcut,
  shortcutCaptureHint,
  shortcutUseHint,
} from "#platform";
import type { ApplicationModel } from "./applicationModel.ts";
import { shortcutFromKey, ScopedShortcut, ShortcutBinding } from "./shortcuts.ts";
import type { ControlId, ControlState } from "./ui/store.ts";

export function acceptableShortcut(shortcut: string) {
  return (
    /^(?:(?:Ctrl|Alt|Shift|Super)\+)+(?:[A-Z0-9]|F(?:[1-9]|1[0-9]|2[0-4])|Space|Up|Down|Left|Right|Home|End|PageUp|PageDown|Insert|Delete)$/.test(
      shortcut,
    ) && /(Ctrl|Alt|Super)\+/.test(shortcut)
  );
}

interface ShortcutUi {
  control(id: ControlId): ControlState;
  on(
    id: ControlId,
    event: string,
    handler: (event: Event) => void,
  ): unknown;
  focus(id: ControlId): void;
}

export function startShortcuts(deps: {
  ui: ShortcutUi;
  app: ApplicationModel;
  register: (
    shortcut: string,
    handler: (event: ShortcutEvent) => void,
  ) => Promise<void>;
  unregister: (shortcuts: string | string[]) => Promise<void>;
  onHold(event: ShortcutEvent): void;
  canCancel(): boolean;
  cancel(): void;
  refresh(): void;
  showHome(): void;
  showDraft(): void;
  save(): void;
  log(message: string): void;
  occupied(): boolean;
  listen(
    type: "keydown" | "keyup",
    listener: (event: KeyboardEvent) => void,
    capture?: boolean,
  ): void;
}) {
  const { ui, app } = deps;
  const shortcutBinding = new ShortcutBinding(
    (next) =>
      deps.register(next, (event) => {
        if (shortcutBinding.available && shortcutBinding.active === next)
          deps.onHold(event);
      }),
    (shortcut) => deps.unregister(shortcut),
  );
  let escapeShortcuts: string[] = [];
  const escapeBinding = new ScopedShortcut(
    async () => {
      // Global shortcuts match modifiers too, including those still held to talk.
      const shortcuts = cancelShortcuts(shortcutBinding.active);
      try {
        for (const shortcut of shortcuts) {
          await deps.register(shortcut, (event) => {
            if (event.state === "Pressed" && deps.canCancel()) deps.cancel();
          });
          escapeShortcuts.push(shortcut);
        }
      } catch (error) {
        // The plugin can register only part of a list before reporting a conflict.
        await deps.unregister(escapeShortcuts);
        escapeShortcuts = [];
        throw error;
      }
    },
    async () => {
      await deps.unregister(escapeShortcuts);
      escapeShortcuts = [];
    },
    (available) => {
      app.updateReadiness({ escapeAvailable: available });
      deps.showHome();
    },
  );

  async function applyShortcut(shortcut: string) {
    if (deps.occupied()) return;
    const next = shortcut.trim();
    if (!next) {
      ui.control("status").text = "Choose Record shortcut, then press your keys.";
      return;
    }
    if (!acceptableShortcut(next)) {
      ui.control("status").text = shortcutUseHint;
      return;
    }
    app.updateInteraction({ shortcutBusy: true });
    deps.refresh();

    try {
      if (!(await shortcutBinding.apply(next))) return;
      app.updateInteraction({
        held: false,
        heldAction: null,
        shortcutDraft: next,
      });
      ui.control("status").text = "Shortcut saved: " + formatShortcut(next);
      app.setPreferences({ shortcut: next });
      deps.save();
      deps.log("registered " + next);
    } catch {
      app.updateInteraction({ shortcutDraft: shortcutBinding.active ?? "" });
      ui.control("status").text =
        "That shortcut is unavailable. Try a different combination." +
        (shortcutBinding.available
          ? ` Your shortcut remains ${formatShortcut(shortcutBinding.active ?? "")}.`
          : " Choose Record shortcut to set an available combination.");
      deps.log("shortcut registration unavailable");
    } finally {
      app.updateInteraction({ shortcutBusy: false });
      deps.refresh();
    }
  }

  async function stopShortcutRecording(message: string) {
    app.updateInteraction({
      recordingShortcut: false,
      shortcutBusy: true,
      shortcutDraft: shortcutBinding.active ?? "",
    });
    ui.control("shortcut-record").text = "Record shortcut";
    try {
      await shortcutBinding.resume();
      ui.control("status").text = message;
    } catch {
      ui.control("status").text =
        "Could not restore the shortcut. Choose Record shortcut to set it again.";
    } finally {
      app.updateInteraction({ shortcutBusy: false });
    }
    deps.refresh();
  }

  ui.on("shortcut-record", "click", async () => {
    if (app.interaction.recordingShortcut) {
      void stopShortcutRecording("Shortcut unchanged.");
      return;
    }
    app.updateInteraction({ recordingShortcut: true, shortcutBusy: true });
    deps.refresh();
    try {
      await shortcutBinding.suspend();
    } catch {
      app.updateInteraction({ recordingShortcut: false, shortcutBusy: false });
      ui.control("status").text = "Could not pause the current shortcut. Try again.";
      deps.refresh();
      return;
    }
    app.updateInteraction({ shortcutBusy: false });
    ui.control("shortcut-record").text = "Cancel recording";
    ui.control("status").text = shortcutCaptureHint;
    app.updateInteraction({ shortcutDraft: "Press your shortcut…" });
    ui.focus("shortcut");
    deps.refresh();
  });
  deps.listen(
    "keydown",
    (event) => {
      if (app.interaction.recordingShortcut) {
        event.preventDefault();
        event.stopPropagation();
        if (app.interaction.shortcutBusy) return;
        if (event.key === "Escape") {
          void stopShortcutRecording("Shortcut unchanged.");
          return;
        }
        const shortcut = shortcutFromKey(event);
        if (!shortcut) {
          if (!event.repeat && !/^(Control|Alt|Shift|Meta)/.test(event.code))
            ui.control("status").text = shortcutUseHint;
          return;
        }
        // Wait for all keys to be released before enabling the global callback.
        app.updateInteraction({ shortcutDraft: shortcut });
        deps.showDraft();
        ui.control("status").text = "Release your keys to save the shortcut.";
        return;
      }
      if (event.key === "Escape" && deps.canCancel()) {
        event.preventDefault();
        deps.cancel();
      }
    },
    true,
  );
  deps.listen(
    "keyup",
    (event) => {
      if (!app.interaction.recordingShortcut) return;
      event.preventDefault();
      if (app.interaction.shortcutBusy) return;
      if (
        event.ctrlKey ||
        event.altKey ||
        event.shiftKey ||
        event.metaKey ||
        app.interaction.shortcutDraft === "Press your shortcut…"
      )
        return;
      const next = app.interaction.shortcutDraft;
      app.updateInteraction({ recordingShortcut: false });
      ui.control("shortcut-record").text = "Record shortcut";
      void applyShortcut(next);
    },
    true,
  );
  ui.on("settings-dialog", "close", () => {
    if (app.interaction.recordingShortcut)
      void stopShortcutRecording("Shortcut unchanged.");
  });
  ui.on("shortcut-form", "submit", (event) => {
    event.preventDefault();
    // The input is read-only presentation; platform labels must never become
    // the canonical accelerator stored in preferences or passed to the plugin.
    void applyShortcut(app.interaction.shortcutDraft);
  });

  return {
    shortcutBinding,
    escapeBinding,
    applyInitial: (shortcut: string) => applyShortcut(shortcut),
    dispose() {
      void escapeBinding.setActive(false);
      void shortcutBinding.suspend();
    },
  };
}
