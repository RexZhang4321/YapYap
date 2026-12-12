import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { updateBarView, type UpdateStatus } from "../updateStatus";

// Shows update progress and the "Restart to update" action. The native
// updater (src-tauri/src/updater.rs) owns the state; this only displays it.
export function UpdateBar() {
  const [status, setStatus] = useState<UpdateStatus>({ state: "idle" });
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    listen<UpdateStatus>(
      "update-status",
      (event) => event.payload?.state && setStatus(event.payload),
    )
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => undefined);
    invoke<UpdateStatus>("update_status")
      .then((current) => {
        if (!disposed && current?.state) setStatus(current);
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const view = updateBarView(status);
  if (!view) return null;
  return (
    <section className="update-bar" role="status" aria-label="App update">
      <p>{view.text}</p>
      {view.progress !== null && (
        <progress
          max={100}
          value={view.progress}
          aria-label="Update download"
        />
      )}
      {view.action && (
        <button
          type="button"
          className="primary-button"
          onClick={() => {
            invoke("restart_to_update").catch(() => undefined);
          }}
        >
          {view.action}
        </button>
      )}
    </section>
  );
}
