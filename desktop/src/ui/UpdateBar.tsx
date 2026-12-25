import { updateBarView } from "../updateStatus.ts";
import { useApp } from "./useApp.ts";

export function UpdateBar() {
  const app = useApp();
  const view = updateBarView(app.update);
  if (!view) return null;
  return (
    <div className="update" role="status">
      <span>{view.text}</span>
      {view.progress !== null && (
        <progress max={100} value={view.progress} aria-label="Download" />
      )}
      {view.action && (
        <button
          type="button"
          className="button"
          onClick={() => app.restartToUpdate()}
        >
          {view.action}
        </button>
      )}
    </div>
  );
}
