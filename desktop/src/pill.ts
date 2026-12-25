// The pill at the bottom of the screen. It only ever grows while someone talks,
// so the words don't jump around.
import { drawnKey } from "./keyCaps.ts";
import type { OverlayContent, OverlayPhase } from "./overlayState.ts";
import { VoiceBars } from "./voiceBars.ts";

const LINE = 22;
const REST_WIDTH = 136;
const REST_HEIGHT = 44;
/** The bars and the space around the words. */
const AROUND_WORDS = 81;
const MOST_WORDS = 372;
const MOST_NOTICE = 430;
const WORD_LINES = 2;
const NOTICE_LINES = 3;
/** The newest words stay dim until more arrive: they may still change. */
const UNSETTLED = 2;

const SVG = "http://www.w3.org/2000/svg";

function element<K extends keyof HTMLElementTagNameMap>(
  name: K,
  className = "",
  ...children: (Node | string)[]
): HTMLElementTagNameMap[K] {
  const created = document.createElement(name);
  if (className) created.className = className;
  created.append(...children);
  return created;
}

function picture(box: string, path: string, className = ""): SVGSVGElement {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", box);
  const line = document.createElementNS(SVG, "path");
  line.setAttribute("d", path);
  if (className) line.setAttribute("class", className);
  svg.append(line);
  return svg;
}

function keyCaps(keys: readonly string[]): HTMLElement {
  return element(
    "span",
    "keys",
    ...keys.map((key) => {
      const drawn = drawnKey(key);
      return element("kbd", "", drawn ? picture("0 0 12 12", drawn.path) : key);
    }),
  );
}

export class Pill {
  private readonly pill = element("div", "pill");
  private readonly bars = element("div", "bars");
  private readonly words = element("div", "words");
  private readonly flow = element("div", "flow");
  private readonly gauge = element("div", "gauge");
  private readonly status = element("span", "sr");
  private readonly voice: VoiceBars;
  private phase: OverlayPhase = "hidden";
  private said: string[] = [];
  private width = REST_WIDTH;

  constructor(parent: HTMLElement) {
    this.status.setAttribute("role", "status");
    this.pill.setAttribute("aria-hidden", "true");
    this.words.append(this.flow);
    this.pill.append(
      this.bars,
      this.words,
      picture("0 0 24 24", "M5 12.8l4.6 4.6L19 7.6", "tick"),
    );
    parent.replaceChildren(this.pill, this.gauge, this.status);
    this.voice = new VoiceBars(this.bars, {
      count: 17,
      height: 24,
      bell: true,
    });
  }

  hear(rms: number): void {
    this.voice.hear(rms);
  }

  show(content: OverlayContent): void {
    const { phase } = content;
    const before = this.phase;
    this.phase = phase;
    this.status.textContent = this.readOut(content);
    this.voice.set(
      phase === "listening" ? "listen" : phase === "working" ? "work" : "rest",
    );
    if (phase === "hidden") {
      // It fades out the way it looked.
      this.pill.dataset.phase = phase;
      return;
    }
    this.pill.dataset.tone = content.tone;
    // Everything starts with the small pill, and so does the next dictation.
    if (before === "hidden") this.reset(false);
    else if (phase === "listening" && before !== phase) this.reset(true);
    this.pill.dataset.phase = phase;
    this.pill.classList.toggle("pasted", phase === "done");
    this.pill.classList.toggle("learned", content.learned !== null);
    if (phase === "listening" || phase === "working")
      this.talk(content.text, phase === "listening");
    if (phase === "notice") this.tell(content);
    if (phase === "done") this.size(REST_HEIGHT, REST_HEIGHT);
  }

  private reset(animate: boolean) {
    this.said = [];
    this.flow.replaceChildren();
    this.pill.classList.toggle("instant", !animate);
    this.pill.classList.remove("worded", "pasted", "learned");
    this.voice.compact = false;
    this.size(REST_WIDTH, REST_HEIGHT);
    // Apply this before the pill fades in with its transitions.
    if (!animate) void this.pill.offsetWidth;
    this.pill.classList.remove("instant");
  }

  private talk(text: string, listening: boolean) {
    const words = text.split(/\s+/).filter(Boolean);
    if (words.length === 0) return;
    let same = 0;
    while (same < this.said.length && this.said[same] === words[same]) same++;
    // Entirely different words, such as "Still working…", get their own size.
    const fresh = same === 0;
    if (fresh) this.flow.replaceChildren();
    while (this.flow.childElementCount > same)
      this.flow.lastElementChild!.remove();
    for (const word of words.slice(same))
      this.flow.append(element("b", "", `${word} `));
    this.said = words;
    const settled = listening ? words.length - UNSETTLED : words.length;
    [...this.flow.children].forEach((word, index) =>
      word.classList.toggle("settled", index < settled),
    );
    this.fit([words.join(" ")], MOST_WORDS, WORD_LINES, !fresh);
  }

  private tell(content: OverlayContent) {
    const { learned, hint, keys } = content;
    const lines: (Node | string)[] = [];
    if (learned) {
      lines.push("Learned: ");
      if (learned.heard.toLowerCase() !== learned.meant.toLowerCase())
        lines.push(element("s", "", learned.heard), " ");
      lines.push(learned.meant);
    } else lines.push(content.text);
    if (hint) lines.push(element("br"), hint);
    if (keys.length > 0) lines.push(" ", keyCaps(keys));
    this.said = [];
    this.flow.replaceChildren(...lines);
    const copy = lines.map((part) =>
      typeof part === "string" ? part : part.cloneNode(true),
    );
    this.fit(copy, MOST_NOTICE, NOTICE_LINES, false);
  }

  /** Makes room for the words, measured in an invisible copy. */
  private fit(
    words: (Node | string)[],
    most: number,
    mostLines: number,
    growOnly: boolean,
  ) {
    this.gauge.style.maxWidth = `${most}px`;
    this.gauge.replaceChildren(...words);
    const box = this.gauge.getBoundingClientRect();
    const all = Math.max(1, Math.round(box.height / LINE));
    const lines = Math.min(mostLines, all);
    const width = Math.ceil(box.width) + 1;
    const pill = Math.max(REST_WIDTH, width + AROUND_WORDS);
    this.words.style.width = `${width}px`;
    this.words.style.height = `${lines * LINE}px`;
    this.words.classList.toggle("more", all > lines);
    this.pill.classList.add("worded");
    this.voice.compact = true;
    this.size(
      growOnly ? Math.max(this.width, pill) : pill,
      REST_HEIGHT + (lines - 1) * LINE,
    );
  }

  private size(width: number, height: number) {
    this.width = width;
    this.pill.style.width = `${width}px`;
    this.pill.style.height = `${height}px`;
  }

  /** Live words change too often to be read out. */
  private readOut(content: OverlayContent): string {
    switch (content.phase) {
      case "listening":
        return "Listening";
      case "working":
        return "Finishing";
      case "done":
        return "Pasted";
      case "notice":
        return content.learned
          ? `Learned ${content.learned.meant}`
          : [content.text, content.hint, content.keys.join(" ")]
              .filter(Boolean)
              .join(" ");
      default:
        return "";
    }
  }
}
