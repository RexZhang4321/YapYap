import { MicrophoneIcon, SettingsIcon } from "./icons.tsx";
import { useApp } from "./useApp.ts";

export function Footer({ microphone }: { microphone?: boolean }) {
  const app = useApp();
  return (
    <footer>
      {microphone ? (
        <button
          type="button"
          className="button quiet"
          title="Microphone"
          onClick={() => app.go("general")}
        >
          <MicrophoneIcon />
          <span className="name">
            {app.preferences.microphone || "System default"}
          </span>
        </button>
      ) : (
        <span />
      )}
      <button
        type="button"
        className="button quiet"
        onClick={() => app.go("general")}
      >
        <SettingsIcon />
        Settings
      </button>
    </footer>
  );
}
