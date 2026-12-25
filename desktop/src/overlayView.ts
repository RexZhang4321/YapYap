// Which one thing the overlay shows right now.
import { type Dictations, STILL_WORKING_MS, TAP_MS } from "./dictations.ts";
import { nothingShown, type OverlayContent } from "./overlayState.ts";

export function overlayView(
  dictations: Dictations,
  showWords: boolean,
  shortcut: string[],
): OverlayContent {
  const { recording, processing, clock, cutShort } = dictations;
  const notice = cutShort ?? dictations.notice;
  const now = clock.now();
  // A press that may turn out to be the tap that pastes leaves the notice up.
  const undecided =
    notice?.again !== undefined &&
    recording !== null &&
    now - recording.pressedAt < TAP_MS;
  if (recording && !undecided)
    return {
      ...nothingShown,
      phase: "listening",
      text: showWords ? recording.heard : "",
    };
  if (!recording && !cutShort && (processing || dictations.pastingAgain)) {
    const slow =
      processing !== null && dictations.waited(processing) >= STILL_WORKING_MS;
    // The last words arrive just before the tick. The pill would leap to their
    // size and back, so it keeps the words it had.
    const words = showWords && processing ? processing.heardWhenStopped : "";
    return {
      ...nothingShown,
      phase: "working",
      text: slow ? "Still working…" : words,
    };
  }
  if (notice)
    return {
      phase: "notice",
      text: notice.text,
      hint: notice.hint ?? "",
      keys: notice.keys ? shortcut : [],
      tone: notice.tone,
      learned: notice.learned ?? null,
    };
  if (now < dictations.doneUntil) return { ...nothingShown, phase: "done" };
  return nothingShown;
}
