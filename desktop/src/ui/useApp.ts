import {
  createContext,
  useContext,
  useEffect,
  useState,
  useSyncExternalStore,
} from "react";
import type { App } from "../app.ts";

export const AppContext = createContext<App | null>(null);

/** The app's state. Draws again whenever anything in it changes. */
export function useApp(): App {
  const app = useContext(AppContext);
  if (!app) throw new Error("Outside of the app");
  useSyncExternalStore(app.subscribe, app.snapshot);
  return app;
}

/** The current time, for "2 min ago". */
export function useNow(every: number): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), every);
    return () => clearInterval(timer);
  }, [every]);
  // Something newer than the last tick was just said.
  return Math.max(now, Date.now());
}
