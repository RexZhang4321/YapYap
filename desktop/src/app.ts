// The main window's state and everything a user can do. React only draws it.
import * as platform from "#platform";
import { devBuild } from "./build.ts";
import { type Clock, pause, systemClock } from "./clock.ts";
import { isKeyProblem } from "./dictation.ts";
import { Dictations, type Entry } from "./dictations.ts";
import { microphoneNotice, type Notice, pasteTestResult } from "./messages.ts";
import type {
  Microphones,
  Native,
  Page,
  Permission,
  ScreenWordsReport,
  SystemStatus,
} from "./native.ts";
import { OverlayController } from "./overlayState.ts";
import { overlayView } from "./overlayView.ts";
import {
  addTerms,
  type Learned,
  type Personalization,
} from "./personalization.ts";
import {
  earlierUseKey,
  type Engine,
  type Preferences,
  preferencesKey,
  readPreferences,
  writePreferences,
} from "./preferences.ts";
import { Recorder, type Recording, type Take } from "./recorder.ts";
import {
  cancelShortcuts,
  ScopedShortcut,
  ShortcutBinding,
} from "./shortcuts.ts";
import type { Checked, UpdateStatus } from "./updateStatus.ts";

/** What is known about the saved OpenAI key. */
export type KeyState =
  | "loading"
  | "missing"
  /** Saved, and OpenAI hasn't said anything about it yet. */
  | "saved"
  | "working"
  | "rejected"
  /** The system wants to ask the user before handing it over. */
  | "locked"
  | "unreadable";

export type Panel = "general" | "dictation" | "vocabulary" | "advanced" | "dev";
export type Screen = "home" | Panel;

/** Settings panels in display order. The Dev panel exists only in dev builds. */
export function settingsPanels(isDev = devBuild): readonly Panel[] {
  return isDev
    ? ["general", "dictation", "vocabulary", "advanced", "dev"]
    : ["general", "dictation", "vocabulary", "advanced"];
}

export type StepName = "key" | "microphone" | "typing" | "try";
export interface FirstRunStep {
  name: StepName;
  done: boolean;
}

/** The microphone test in Settings. */
export type MicrophoneTest =
  | { state: "listening" | "heard" | "silent" }
  | { state: "failed"; problem: string };

/** What the browser side offers. */
export interface Browser {
  storage: Pick<Storage, "getItem" | "setItem">;
  /** Types at the cursor in YapYap itself. False when there is no text box. */
  typeAtCursor(text: string): boolean;
  /** YapYap is the app in front. */
  inFront(): boolean;
  /** The window isn't closed or minimized. */
  visible(): boolean;
  /** The name of a microphone stored before 0.3, if it's still known. */
  microphoneName(browserId: string): Promise<string | null>;
}

/** Louder than a quiet room. */
const CLEARLY_AUDIBLE = 0.01;
const TEST_MS = 6000;
const HEARD_MS = 1600;
const MAX_LOG = 200;
/** Wait this long at most before showing the window. */
const FIRST_LOOK_MS = 900;

const ignore = () => undefined;

export class App {
  preferences: Preferences;
  /** Preferences couldn't be stored, so they last until quitting. */
  unsaved = false;
  key: KeyState = "loading";
  checkingKey = false;
  system: SystemStatus | null = null;
  /** The app the last words were for isn't one the user allowed. */
  typingRefused = false;
  shortcut: "starting" | "ready" | "taken" | "paused" = "starting";
  screen: Screen = "home";
  /** Enough is known to draw something that won't change right away. */
  started = false;
  /** The first-run steps are on screen. */
  firstRun: boolean;
  /** Words have landed somewhere since the first-run steps appeared. */
  tried = false;
  microphones: Microphones | null = null;
  microphoneTest: MicrophoneTest | null = null;
  pasteTest: { countdown: number } | { result: string } | null = null;
  vocabulary: Personalization | null = null;
  lastScreenWords: ScreenWordsReport | null = null;
  update: UpdateStatus = { state: "idle" };
  updateCheck: Checked | { state: "checking" } | null = null;
  version = "";
  /** Dictated words for the first-run practice box, when it isn't focused. */
  practice: ((text: string) => void) | null = null;
  readonly events: { at: number; text: string }[] = [];
  readonly dictations: Dictations;

  private readonly recorder: Recorder;
  private readonly overlay: OverlayController;
  private readonly binding: ShortcutBinding;
  private readonly escape: ScopedShortcut;
  private readonly watchers = new Set<() => void>();
  private readonly listeners = new Set<(rms: number) => void>();
  private readonly returning: boolean;
  private readonly browserMicrophone: string;
  private revision = 0;
  private warm: string | null = null;
  private take: Take | null = null;
  private hadActiveDictation = false;

  constructor(
    private readonly native: Native,
    private readonly browser: Browser,
    private readonly clock: Clock = systemClock,
    private readonly isDev = devBuild,
  ) {
    let raw: string | null = null;
    let usedEarlier = false;
    try {
      raw = browser.storage.getItem(preferencesKey);
      usedEarlier = browser.storage.getItem(earlierUseKey) !== null;
    } catch {
      this.unsaved = true;
    }
    const stored = readPreferences(raw, usedEarlier, this.isDev);
    this.preferences = stored.preferences;
    this.returning = stored.returning;
    this.browserMicrophone = stored.browserMicrophone;
    this.firstRun = !this.preferences.welcomed;
    this.recorder = new Recorder(native.capture, clock);
    this.dictations = new Dictations(
      native.dictation,
      this.recorder,
      {
        preferences: () => this.preferences,
        obstacle: () => this.obstacle(),
        recheck: () => this.lookAgain(),
        starting: () => {
          this.typingRefused = false;
          this.stopMicrophoneTest();
        },
        level: (rms) => this.hear(rms),
        typeHere: (text) => this.typeHere(text),
        worked: () => {
          this.key = "working";
        },
        placed: () => this.placed(),
        problem: (code) => this.learnFrom(code),
        log: (event) => this.log(event),
        changed: () => this.changed(),
      },
      clock,
    );
    this.overlay = new OverlayController(
      () => native.claimOverlay(),
      (snapshot) => native.updateOverlay(snapshot),
      () => this.log("The overlay could not be updated"),
    );
    this.binding = new ShortcutBinding(
      (shortcut) =>
        native.register(shortcut, (pressed) => {
          if (!this.binding.available || this.binding.active !== shortcut)
            return;
          if (pressed) this.dictations.press();
          else this.dictations.release();
        }),
      (shortcut) => native.unregister([shortcut]),
    );
    let taken: string[] = [];
    this.escape = new ScopedShortcut(
      async () => {
        taken = [];
        for (const shortcut of cancelShortcuts(this.binding.active)) {
          try {
            await native.register(shortcut, (pressed) => {
              if (pressed) this.dictations.cancel();
            });
            taken.push(shortcut);
          } catch {
            // Another app has this one. The other still cancels.
          }
        }
        if (taken.length === 0) throw "shortcut_taken";
      },
      () => native.unregister(taken),
    );
  }

  // ---- Drawing ----

  readonly subscribe = (watcher: () => void): (() => void) => {
    this.watchers.add(watcher);
    return () => {
      this.watchers.delete(watcher);
    };
  };
  readonly snapshot = (): number => this.revision;

  /** Loudness while the microphone is on. */
  onLevel(listener: (rms: number) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private changed() {
    this.revision += 1;
    this.overlay.update(
      overlayView(
        this.dictations,
        this.preferences.showWords,
        platform.shortcutKeys(this.preferences.shortcut),
      ),
    );
    void this.escape.setActive(this.dictations.cancellable !== null);
    this.dictations.reportUnfinishedWork();
    this.keepWarm();
    const activeNow = this.dictations.active.length > 0;
    if (this.isDev && this.hadActiveDictation && !activeNow) {
      void this.loadLastScreenWords();
    }
    this.hadActiveDictation = activeNow;
    for (const watcher of this.watchers) watcher();
  }

  private hear(rms: number) {
    for (const listener of this.listeners) listener(rms);
  }

  // ---- Starting ----

  async start(): Promise<void> {
    const { native } = this;
    void native.version().then((version) => {
      this.version = version;
      this.changed();
    }, ignore);
    void native.on<Screen>("open-settings", () => this.go("general"));
    void native.on<Learned[]>("personalization-learned", (learned) =>
      this.showLearned(learned),
    );
    void native.on<UpdateStatus>("update-status", (status) => {
      this.update = status;
      this.changed();
    });
    void native.updateStatus().then((status) => {
      this.update = status;
      this.changed();
    }, ignore);
    const looked = Promise.all([this.lookForKey(), this.lookAtSystem()]);
    void this.registerFirst();
    void this.bringMicrophone();
    await Promise.race([looked, pause(this.clock, FIRST_LOOK_MS)]);
    // Someone who used YapYap before these steps existed doesn't need them.
    if (
      this.returning &&
      this.key !== "missing" &&
      !this.preferences.welcomed
    ) {
      this.setPreferences({ welcomed: true });
      this.firstRun = false;
    }
    this.started = true;
    this.changed();
    await native.ready().catch(ignore);
  }

  private async registerFirst() {
    try {
      await this.binding.apply(this.preferences.shortcut);
      this.shortcut = "ready";
    } catch {
      this.shortcut = "taken";
      this.log("The shortcut is taken");
    }
    this.changed();
  }

  /** Before 0.3 the chosen microphone was stored under the browser's id. */
  private async bringMicrophone() {
    if (!this.browserMicrophone) return;
    const name = await this.browser
      .microphoneName(this.browserMicrophone)
      .catch(() => null);
    this.setPreferences({ microphone: name ?? "" });
  }

  setPreferences(patch: Partial<Preferences>): void {
    const { talk } = this.preferences;
    const next = { ...this.preferences, ...patch };
    if (!this.isDev) next.engine = "today";
    this.preferences = next;
    try {
      this.browser.storage.setItem(
        preferencesKey,
        writePreferences(this.preferences),
      );
      this.unsaved = false;
    } catch {
      this.unsaved = true;
    }
    // A recording started the old way can't be stopped the new way.
    if (talk !== this.preferences.talk) this.dictations.stopRecording();
    this.changed();
  }

  go(screen: Screen): void {
    if (screen === "dev" && !this.isDev) return;
    this.screen = screen;
    this.pasteTest = null;
    if (screen !== "general") this.stopMicrophoneTest();
    if (screen === "general") {
      void this.listMicrophones();
      void this.lookAtSystem();
      // Settings says whether the key works, so find out.
      if (this.key === "saved") void this.checkKey();
    }
    if (screen === "vocabulary" || screen === "dictation")
      void this.loadVocabulary();
    if (screen === "dev") void this.loadLastScreenWords();
    this.changed();
  }

  /** The user came back, perhaps from changing something elsewhere. */
  returned(): void {
    if (this.preferences.welcomed) this.firstRun = false;
    void this.lookAtSystem();
    if (this.key === "locked" || this.key === "unreadable")
      void this.lookForKey();
    if (this.screen === "general") void this.listMicrophones();
    if (this.screen === "dev") void this.loadLastScreenWords();
  }

  // ---- What dictation needs ----

  private obstacle(): Notice | null {
    const say = (text: string, hint: string): Notice => ({
      text,
      hint,
      tone: "warn",
      ms: 5000,
    });
    switch (this.key) {
      case "missing":
        return say("Add your OpenAI key first.", "Open YapYap to add it.");
      case "rejected":
        return say(
          "OpenAI didn't accept your key.",
          "Open YapYap to replace it.",
        );
      case "locked":
        return say("Your saved key is locked.", "Open YapYap to unlock it.");
      case "unreadable":
        return say(
          "YapYap can't read your saved key.",
          "Open YapYap to add it again.",
        );
    }
    if (this.system && this.system.microphone !== "ready")
      return microphoneNotice("microphone_denied");
    return null;
  }

  private async lookAgain(): Promise<void> {
    await Promise.all([
      this.lookAtSystem(),
      this.key === "locked" || this.key === "unreadable"
        ? this.lookForKey()
        : undefined,
    ]);
  }

  private async lookAtSystem(): Promise<void> {
    try {
      this.system = await this.native.systemStatus();
      this.changed();
    } catch {
      // Dictation still tells the user what is missing.
    }
  }

  private async lookForKey(): Promise<void> {
    try {
      this.key = (await this.native.hasKey()) ? "saved" : "missing";
    } catch (code) {
      this.key = code === "credential_access_denied" ? "locked" : "unreadable";
    }
    this.changed();
  }

  get steps(): FirstRunStep[] {
    const steps: FirstRunStep[] = [
      { name: "key", done: this.key === "saved" || this.key === "working" },
      { name: "microphone", done: this.system?.microphone === "ready" },
    ];
    if (platform.asksToType)
      steps.push({ name: "typing", done: this.system?.typing === "ready" });
    steps.push({ name: "try", done: this.tried });
    return steps;
  }

  finishFirstRun(): void {
    this.firstRun = false;
    this.setPreferences({ welcomed: true });
  }

  async allow(kind: Permission): Promise<void> {
    if (kind === "typing") this.typingRefused = false;
    await this.native.requestAccess(kind).catch(ignore);
    await this.lookAtSystem();
  }

  /** While the window asks for a permission that is changed elsewhere. */
  watchSystem(): () => void {
    let stop = ignore as () => void;
    const look = () => {
      if (this.browser.visible()) void this.lookAtSystem();
      stop = this.clock.after(1000, look);
    };
    stop = this.clock.after(1000, look);
    return () => stop();
  }

  // ---- The OpenAI key ----

  /** Returns why the key wasn't saved, or null. Finishes kept recordings. */
  async saveKey(key: string): Promise<string | null> {
    this.checkingKey = true;
    this.changed();
    try {
      const known = await this.native.saveKey(key);
      this.key = known === "working" ? "working" : "saved";
    } catch (code) {
      return String(code);
    } finally {
      this.checkingKey = false;
      this.changed();
    }
    void this.dictations.retry();
    return null;
  }

  async removeKey(): Promise<boolean> {
    try {
      await this.native.removeKey();
      this.key = "missing";
      return true;
    } catch {
      return false;
    } finally {
      this.changed();
    }
  }

  async checkKey(): Promise<void> {
    if (this.checkingKey) return;
    this.checkingKey = true;
    this.changed();
    try {
      await this.native.checkKey();
      this.key = "working";
    } catch (code) {
      this.learnFrom(String(code));
    }
    this.checkingKey = false;
    this.changed();
  }

  /** "Check again": the key was turned down, or couldn't be read. */
  async lookForKeyAgain(): Promise<void> {
    if (this.key !== "rejected") await this.lookForKey();
    if (this.key === "saved" || this.key === "rejected") await this.checkKey();
  }

  async unlockKey(): Promise<void> {
    try {
      this.key = (await this.native.unlockKey()) ? "saved" : "missing";
    } catch {
      // Still locked: the user said no, or macOS did.
    }
    this.changed();
    if (this.key === "saved") void this.dictations.retry();
  }

  private placed() {
    if (!this.firstRun) return;
    this.tried = true;
    // They may just close the window now. That's fine too.
    if (this.steps.every((step) => step.done))
      this.setPreferences({ welcomed: true });
  }

  /** What a failure says about the key or a permission. */
  private learnFrom(code: string) {
    if (code.endsWith("_unauthorized")) this.key = "rejected";
    else if (code === "key_missing") this.key = "missing";
    else if (code === "credential_access_denied") this.key = "locked";
    else if (isKeyProblem(code)) this.key = "unreadable";
    const untyped = code === "insertion_accessibility_denied";
    if (untyped) this.typingRefused = true;
    if (untyped || code === "microphone_denied") void this.lookAtSystem();
  }

  openPage(page: Page): void {
    void this.native.openPage(page).catch(ignore);
  }

  /** Connections that stay ready before the shortcut is pressed. */
  private keepWarm() {
    if (this.key === "loading") return;
    const { showWords, check, tidy, engine } = this.preferences;
    const ready = this.key === "saved" || this.key === "working";
    const effective: Engine = tidy && engine !== "today" ? engine : "today";
    const engines: Engine[] = [];
    if (ready) {
      if (effective === "today") {
        if (showWords || check !== "always") engines.push("today");
      } else {
        if (showWords) engines.push("today");
        engines.push(effective);
      }
    }
    const key = engines.join(",");
    if (key === this.warm) return;
    this.warm = key;
    void this.native.dictation.live.prewarm(engines).catch(ignore);
  }

  // ---- The shortcut ----

  /** Stops listening for the shortcut while the user presses a new one. */
  async pauseShortcut(): Promise<void> {
    await this.binding.suspend().catch(ignore);
    this.shortcut = "paused";
    this.changed();
  }

  /** Returns false when another app already uses it. */
  async changeShortcut(shortcut: string): Promise<boolean> {
    try {
      if (!(await this.binding.apply(shortcut))) return false;
      this.shortcut = "ready";
      this.setPreferences({ shortcut });
      return true;
    } catch {
      this.shortcut = this.binding.available ? "ready" : "taken";
      this.changed();
      return false;
    }
  }

  async keepShortcut(): Promise<void> {
    try {
      await this.binding.resume();
      this.shortcut = this.binding.available ? "ready" : "taken";
    } catch {
      this.shortcut = "taken";
    }
    this.changed();
  }

  // ---- The microphone ----

  async listMicrophones(): Promise<void> {
    try {
      this.microphones = await this.native.microphones();
      this.changed();
    } catch {
      // The system default can still be used.
    }
  }

  testMicrophone(): void {
    if (this.take || this.dictations.recording) return;
    let loud = 0;
    const show = (test: MicrophoneTest | null) => {
      if (this.take !== take) return;
      this.microphoneTest = test;
      this.changed();
    };
    const take = this.recorder.record(this.preferences.microphone, {
      level: (rms) => {
        if (this.take !== take) return;
        this.hear(rms);
        if (rms >= CLEARLY_AUDIBLE) loud += 1;
        if (loud === 3) {
          show({ state: "heard" });
          this.clock.after(HEARD_MS, () => {
            if (this.take === take) this.stopMicrophoneTest();
          });
        }
      },
    });
    this.take = take;
    show({ state: "listening" });
    const giveUp = async () => {
      if (this.take !== take || loud >= 3) return;
      take.cancel();
      show({ state: "silent" });
      await pause(this.clock, 4000);
      if (this.take === take) this.stopMicrophoneTest();
    };
    take.opened.then(
      () => this.clock.after(TEST_MS, () => void giveUp()),
      (code: unknown) => {
        this.learnFrom(String(code));
        const { text } = microphoneNotice(String(code));
        show({ state: "failed", problem: text });
        this.clock.after(5000, () => {
          if (this.take === take) this.stopMicrophoneTest();
        });
      },
    );
  }

  stopMicrophoneTest(): void {
    if (!this.take) return;
    this.take.cancel();
    this.take = null;
    this.microphoneTest = null;
    this.changed();
  }

  // ---- Words ----

  /** Puts words into YapYap's own window, when that is in front. */
  private typeHere(text: string): boolean {
    if (!this.browser.inFront()) return false;
    if (this.browser.typeAtCursor(text)) return true;
    if (this.practice) {
      this.practice(text);
      return true;
    }
    // Without a text box they are in the list, if that's on screen.
    return this.screen === "home" && !this.firstRun;
  }

  async copy(text: string, entry?: Entry): Promise<boolean> {
    try {
      await this.native.copy(text);
      if (entry) this.dictations.markCopied(entry);
      return true;
    } catch {
      return false;
    }
  }

  saveRecording(recording: Recording): Promise<boolean> {
    return this.native.saveRecording(recording.wav).then(
      () => true,
      () => false,
    );
  }

  private showLearned(learned: Learned[]) {
    const last = learned.at(-1);
    void this.loadVocabulary();
    if (!last) return;
    this.dictations.show({
      text: last.meant,
      learned: { heard: last.heard, meant: last.meant },
      tone: "voice",
      ms: 4000,
    });
  }

  // ---- Vocabulary ----

  async loadVocabulary(): Promise<void> {
    try {
      this.vocabulary = await this.native.vocabulary();
      this.changed();
    } catch {
      // The panel stays empty rather than wrong.
    }
  }

  async loadLastScreenWords(): Promise<void> {
    if (!this.isDev) return;
    try {
      this.lastScreenWords = await this.native.lastScreenWords();
      this.changed();
    } catch {
      // Dev diagnostics only.
    }
  }

  async changeVocabulary(
    change: (data: Personalization) => Personalization,
  ): Promise<boolean> {
    if (!this.vocabulary) return false;
    try {
      this.vocabulary = await this.native.saveVocabulary(
        change(this.vocabulary),
      );
      if (this.isDev && !this.vocabulary.screenWords) {
        this.lastScreenWords = null;
      }
      return true;
    } catch {
      return false;
    } finally {
      this.changed();
    }
  }

  addTerms(terms: readonly string[]): Promise<boolean> {
    return this.changeVocabulary((data) => addTerms(data, terms));
  }

  async forgetLearned(heard: string, meant: string): Promise<void> {
    try {
      this.vocabulary = await this.native.forgetLearned(heard, meant);
    } catch {
      // It stays in the list, so the user sees it didn't work.
    }
    this.changed();
  }

  // ---- The rest of Settings ----

  async setOpenAtLogin(enabled: boolean): Promise<void> {
    try {
      const opensAtLogin = await this.native.setOpenAtLogin(enabled);
      if (this.system) this.system = { ...this.system, opensAtLogin };
    } catch {
      await this.lookAtSystem();
    }
    this.changed();
  }

  async checkForUpdates(): Promise<void> {
    this.updateCheck = { state: "checking" };
    this.changed();
    this.updateCheck = await this.native
      .checkForUpdates()
      .catch((): Checked => ({ state: "failed" }));
    this.changed();
  }

  restartToUpdate(): void {
    void this.native.restartToUpdate().catch(ignore);
  }

  /** Pastes a short line wherever the user clicks in the next seconds. */
  async testPaste(): Promise<void> {
    if (this.pasteTest && "countdown" in this.pasteTest) return;
    const { dictation } = this.native;
    const test = { countdown: 5 };
    this.pasteTest = test;
    for (; test.countdown > 0; test.countdown -= 1) {
      this.changed();
      await pause(this.clock, 1000);
      if (this.pasteTest !== test) return;
    }
    const id = crypto.randomUUID();
    let code: string | null = null;
    try {
      await dictation.rememberPlace(id, false);
      const result = await dictation.paste(id, platform.insertionTestText);
      if (!result.pasteSent) code = result.message;
    } catch (error) {
      code = String(error);
    }
    void dictation.forgetPlace(id).catch(ignore);
    this.log(code ? `Paste test failed: ${code}` : "Paste test worked");
    this.pasteTest = { result: pasteTestResult(code) };
    this.changed();
  }

  /** Never pass anything the user said, or a key. */
  private log(text: string) {
    this.events.unshift({ at: Date.now(), text });
    this.events.length = Math.min(this.events.length, MAX_LOG);
  }
}
