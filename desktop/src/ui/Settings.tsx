import type { ReactNode } from "react";
import type { Panel } from "../app.ts";
import { BackIcon } from "./icons.tsx";
import { Advanced } from "./settings/Advanced.tsx";
import { DictationPanel } from "./settings/Dictation.tsx";
import { General } from "./settings/General.tsx";
import { Vocabulary } from "./settings/Vocabulary.tsx";
import { useApp } from "./useApp.ts";

const panels: Record<Panel, { name: string; content: ReactNode }> = {
  general: { name: "General", content: <General /> },
  dictation: { name: "Dictation", content: <DictationPanel /> },
  vocabulary: { name: "Vocabulary", content: <Vocabulary /> },
  advanced: { name: "Advanced", content: <Advanced /> },
};

export function Settings({ panel }: { panel: Panel }) {
  const app = useApp();
  return (
    <>
      <header className="back">
        <button
          type="button"
          className="button quiet icon"
          aria-label="Back"
          onClick={() => app.go("home")}
        >
          <BackIcon />
        </button>
        <h1>Settings</h1>
      </header>
      <div className="settings">
        <nav aria-label="Settings">
          {(Object.keys(panels) as Panel[]).map((name) => (
            <button
              key={name}
              type="button"
              aria-current={name === panel ? "page" : undefined}
              onClick={() => app.go(name)}
            >
              {panels[name].name}
            </button>
          ))}
        </nav>
        <main className="panel" key={panel} aria-label={panels[panel].name}>
          {panels[panel].content}
          {app.unsaved && (
            <p className="problem" role="status">
              Your system couldn't save your settings. They last until you quit
              YapYap.
            </p>
          )}
        </main>
      </div>
    </>
  );
}
