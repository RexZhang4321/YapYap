import { useEffect } from "react";
import type { App } from "../app.ts";
import { FirstRun } from "./FirstRun.tsx";
import { Home } from "./Home.tsx";
import { Settings } from "./Settings.tsx";
import { UpdateBar } from "./UpdateBar.tsx";
import { AppContext, useApp } from "./useApp.ts";

function Screen() {
  const app = useApp();
  useEffect(() => {
    const returned = () => app.returned();
    // The global Esc covers other apps; this is for when it was refused.
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape" && app.dictations.cancel())
        event.preventDefault();
    };
    addEventListener("focus", returned);
    addEventListener("keydown", escape);
    return () => {
      removeEventListener("focus", returned);
      removeEventListener("keydown", escape);
    };
  }, [app]);
  // The window appears once this is known, so nothing wrong flashes by.
  if (!app.started) return null;
  if (app.screen !== "home") return <Settings panel={app.screen} />;
  return app.firstRun ? <FirstRun /> : <Home />;
}

export function Window({ app }: { app: App }) {
  return (
    <AppContext value={app}>
      <div className="window">
        <UpdateBar />
        <Screen />
      </div>
    </AppContext>
  );
}
