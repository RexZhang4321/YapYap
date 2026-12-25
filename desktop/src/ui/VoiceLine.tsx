import { useEffect, useRef } from "react";
import { type BarsMode, VoiceBars } from "../voiceBars.ts";
import { useApp } from "./useApp.ts";

/** A dotted line that rises with the voice, and is flat when nobody listens. */
export function VoiceLine({
  mode,
  count,
  height,
  className = "",
}: {
  mode: BarsMode;
  count: number;
  height: number;
  className?: string;
}) {
  const app = useApp();
  const element = useRef<HTMLDivElement>(null);
  const bars = useRef<VoiceBars | null>(null);
  useEffect(() => {
    const line = new VoiceBars(element.current!, {
      count,
      height,
      bell: false,
    });
    bars.current = line;
    const stop = app.onLevel((rms) => line.hear(rms));
    return () => {
      stop();
      line.dispose();
    };
  }, [app, count, height]);
  useEffect(() => bars.current?.set(mode), [mode, count, height]);
  return (
    <div ref={element} className={`bars ${className}`} aria-hidden="true" />
  );
}
