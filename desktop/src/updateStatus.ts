// Mirrors updater::UpdateStatus in src-tauri/src/updater.rs.
export type UpdateStatus =
  | { state: "idle" }
  | { state: "downloading"; version: string; percent: number }
  | { state: "ready"; version: string }
  | { state: "waiting"; version: string }
  | { state: "installing"; version: string };

/** The answer to "Check again". Mirrors updater::Checked. */
export type Checked =
  | { state: "latest" | "failed" | "busy" }
  | { state: "ready"; version: string };

export interface UpdateBarView {
  text: string;
  /** Label of the restart button, or null when there is no action. */
  action: string | null;
  /** 0–100 for a progress bar, or null for none. */
  progress: number | null;
}

export function updateBarView(
  status: UpdateStatus | null | undefined,
): UpdateBarView | null {
  switch (status?.state) {
    case "downloading":
      return {
        text: `Updating YapYap to ${status.version}…`,
        action: null,
        progress: Math.max(0, Math.min(100, Math.round(status.percent))),
      };
    case "ready":
      return {
        text: `YapYap ${status.version} is ready.`,
        action: "Restart to update",
        progress: null,
      };
    case "waiting":
      return {
        text: `YapYap restarts to update to ${status.version} when this dictation finishes.`,
        action: null,
        progress: null,
      };
    case "installing":
      return {
        text: `Installing YapYap ${status.version}. It reopens in a moment.`,
        action: null,
        progress: null,
      };
    default:
      return null;
  }
}
