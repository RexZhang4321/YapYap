// What only the page itself can do: storage, focus and typing.
import type { Browser } from "./app.ts";
import { apartFrom } from "./format.ts";

/** The text box that has the cursor. Password boxes never get dictated words. */
function focusedBox(): HTMLInputElement | HTMLTextAreaElement | null {
  const focused = document.activeElement;
  const box =
    focused instanceof HTMLTextAreaElement ||
    (focused instanceof HTMLInputElement && focused.type === "text");
  return box && !focused.readOnly && !focused.disabled ? focused : null;
}

export const browser: Browser = {
  storage: localStorage,
  typeAtCursor(text) {
    const box = focusedBox();
    if (!box) return false;
    const before = box.value.slice(0, box.selectionStart ?? 0);
    // Unlike setting the value, this can be undone and is noticed by React.
    return document.execCommand("insertText", false, apartFrom(before, text));
  },
  inFront: () => document.hasFocus(),
  visible: () => !document.hidden,
  async microphoneName(browserId) {
    const devices = await navigator.mediaDevices?.enumerateDevices();
    const device = devices?.find(
      (item) => item.kind === "audioinput" && item.deviceId === browserId,
    );
    return device?.label || null;
  },
};

/** Browser keys that would reload the window or leave it. */
export function isBrowserKey(event: KeyboardEvent): boolean {
  const command = event.ctrlKey || event.metaKey;
  const key = event.key.toLowerCase();
  return (
    ["f3", "f5", "f7", "browserback", "browserforward"].includes(key) ||
    (command && ["r", "p", "f", "g", "u", "j", "s", "o", "d"].includes(key)) ||
    (event.altKey && ["arrowleft", "arrowright"].includes(key) && !focusedBox())
  );
}

/** This is an app, not a web page: no reloading, going back or page menus. */
export function actLikeAnApp(): void {
  addEventListener(
    "keydown",
    (event) => {
      if (isBrowserKey(event)) event.preventDefault();
    },
    true,
  );
  addEventListener("contextmenu", (event) => {
    const text = (event.target as Element).closest?.("input, textarea");
    if (!text && !getSelection()?.toString()) event.preventDefault();
  });
  for (const name of ["dragover", "drop"])
    addEventListener(name, (event) => event.preventDefault());
}
