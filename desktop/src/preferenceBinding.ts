import { preferencesKey, type ApplicationModel } from "./applicationModel.ts";
import { preferencesSaveFailed } from "#platform";
import type { ControlId, ControlState } from "./ui/store.ts";

// Inward preference events. Paint stays in the session presenter.
export interface PreferenceUi {
  control(id: ControlId): ControlState;
  on(id: ControlId, event: string, handler: () => void): unknown;
}

export function bindPreferences(
  ui: PreferenceUi,
  app: ApplicationModel,
  refresh: () => void,
) {
  try {
    app.loadPreferences(localStorage.getItem(preferencesKey));
  } catch {
    app.loadPreferences(null);
  }
  function save() {
    try {
      localStorage.setItem(preferencesKey, app.serializePreferences());
    } catch {
      ui.control("status").text = preferencesSaveFailed;
    }
  }
  ui.on("cleanup-enabled", "change", () => {
    app.setPreferences({ cleanup: ui.control("cleanup-enabled").checked });
    save();
    refresh();
  });
  ui.on("main-cleanup-enabled", "change", () => {
    app.setPreferences({ cleanup: ui.control("main-cleanup-enabled").checked });
    save();
    refresh();
  });
  ui.on("full-audio-enabled", "change", () => {
    app.setPreferences({ fullAudio: ui.control("full-audio-enabled").checked });
    save();
    refresh();
  });
  ui.on("auto-decide-enabled", "change", () => {
    app.setPreferences({ autoDecide: ui.control("auto-decide-enabled").checked });
    save();
    refresh();
  });
  ui.on("live-enabled", "change", () => {
    app.setPreferences({ live: ui.control("live-enabled").checked });
    save();
    refresh();
  });
  ui.on("microphone", "change", () => {
    const value = ui.control("microphone").value;
    app.updateReadiness({ selectedMicrophone: value });
    app.setPreferences({ microphone: value });
    save();
  });
  return { save };
}
