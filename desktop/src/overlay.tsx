import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openApp } from "#platform";
import {
  OVERLAY_BASE,
  OverlayReceiver,
  clampOverlay,
  overlayGrows,
  overlayLimits,
  overlayPresentation,
  type OverlaySize,
  type OverlaySnapshot,
} from "./overlayState";

// Measure the size the content needs: its natural one-line width, then the
// height it takes at the width the overlay may grow to.
function measure(
  main: HTMLElement,
  text: HTMLElement,
  grows: boolean,
): OverlaySize {
  const limits = overlayLimits({
    width: screen.availWidth,
    height: screen.availHeight,
  });
  const style = main.style.cssText;
  main.style.height = "auto";
  main.style.width = "max-content";
  // A live transcript wraps at whatever width the title and hint need.
  if (!grows) text.style.display = "none";
  const width = clampOverlay(
    main.getBoundingClientRect().width,
    OVERLAY_BASE.width,
    limits.width,
  );
  text.style.display = "";
  main.style.width = `${width}px`;
  const height = grows
    ? clampOverlay(
        main.getBoundingClientRect().height,
        OVERLAY_BASE.height,
        limits.height,
      )
    : OVERLAY_BASE.height;
  main.style.cssText = style;
  return { width, height };
}
import "./overlay.css";

export function Overlay() {
  const [snapshot, setSnapshot] = useState<OverlaySnapshot>({
    epoch: 0,
    revision: 0,
    phase: "hidden",
    text: "",
    preview: "off",
    hasGap: false,
    notice: "",
    pasteKey: "",
    escapeKey: false,
  });
  const [failed, setFailed] = useState(false);
  const text = useRef<HTMLParagraphElement>(null);
  const main = useRef<HTMLElement>(null);
  const fitted = useRef<string>("");
  const copy = overlayPresentation(snapshot);
  const title = failed ? openApp : copy.title;
  const grows = overlayGrows(snapshot, copy);
  useLayoutEffect(() => {
    if (snapshot.phase === "hidden") {
      // The native side returns a hidden overlay to its base size.
      fitted.current = "";
      return;
    }
    if (!main.current || !text.current) return;
    const size = measure(main.current, text.current, grows);
    const key = `${size.width}x${size.height}`;
    if (key === fitted.current) return;
    fitted.current = key;
    invoke("fit_overlay", { width: size.width, height: size.height }).catch(
      () => {
        fitted.current = "";
      },
    );
  }, [snapshot.phase, title, copy.label, copy.text, copy.hint, grows]);
  useLayoutEffect(() => {
    if (text.current) text.current.scrollTop = text.current.scrollHeight;
  }, [copy.text]);
  useEffect(() => {
    const receiver = new OverlayReceiver();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const receive = (value: OverlaySnapshot) => {
      if (!disposed && receiver.accept(value)) {
        setSnapshot(value);
        setFailed(false);
      }
    };
    void (async () => {
      // Subscribe first; revision guards reject a snapshot overtaken by events.
      unlisten = await listen<OverlaySnapshot>("overlay-state", (event) =>
        receive(event.payload),
      );
      if (disposed) {
        unlisten();
        return;
      }
      receive(await invoke<OverlaySnapshot>("overlay_snapshot"));
    })().catch(() => {
      if (!disposed) setFailed(true);
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
  return (
    <main
      id="overlay"
      ref={main}
      data-phase={snapshot.phase}
      data-warning={String(copy.warning)}
      role="status"
      aria-live="polite"
    >
      <header>
        <span className="signal" aria-hidden="true" />
        <h1 id="overlay-title">{title}</h1>
        <span className="brand" id="overlay-label">
          {copy.label}
        </span>
      </header>
      <p id="overlay-text" ref={text}>
        {copy.text}
      </p>
      <p id="overlay-hint">{copy.hint}</p>
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<Overlay />);
