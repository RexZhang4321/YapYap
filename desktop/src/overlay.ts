// The overlay's own window: draws what the main window decided to show.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { platformName } from "#platform";
import { OverlayReceiver, type OverlaySnapshot } from "./overlayState.ts";
import { Pill } from "./pill.ts";
import "./overlay.css";

document.documentElement.dataset.platform = platformName;
const pill = new Pill(document.body);
const receiver = new OverlayReceiver();
const receive = (snapshot: OverlaySnapshot) => {
  if (receiver.accept(snapshot)) pill.show(snapshot);
};

// Listen first; the receiver ignores a snapshot that events have overtaken.
void Promise.all([
  listen<OverlaySnapshot>("overlay-state", ({ payload }) => receive(payload)),
  listen<number>("voice-level", ({ payload }) => pill.hear(payload)),
])
  .then(() => invoke<OverlaySnapshot>("overlay_snapshot"))
  .then(receive);
