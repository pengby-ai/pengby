/**
 * What hears dictated words. On macOS it is Desktop's own helper, which uses
 * the system's speech recognition; elsewhere the browser engine's, where it
 * has one. Both report the same events, so the message boxes need not know
 * which one listens.
 */
import type { VoiceEvent } from "../shared";
import { t } from "./i18n";

export interface DictationSource {
  /** Begins to listen as run `id`, whose events carry it. */
  start(id: string, locale: string): Promise<unknown>;
  /** Ends the run once the words said so far are in. */
  stop(id: string): Promise<unknown>;
  /** Ends the run at once; words still on their way are dropped. */
  cancel(id: string): Promise<unknown>;
  listen(receive: (id: string | undefined, event: VoiceEvent) => void): () => void;
}

/** The part of the browser's `SpeechRecognition` used here. */
export interface Recognizer {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onstart: (() => void) | null;
  onend: (() => void) | null;
  onerror: ((event: { error?: string }) => void) | null;
  onresult: ((event: { results: ArrayLike<HeardPart> }) => void) | null;
  start(): void;
  stop(): void;
  abort(): void;
}
type HeardPart = ArrayLike<{ transcript: string }> & { isFinal?: boolean };

/** A recognizer that does not end after it was told to is given up after this. */
export const FINISH_WITHIN = 10_000;

/** The parts of one run as one text. Some engines begin a part with its
 * space and some do not; languages written without spaces get none. */
export function heardText(parts: ArrayLike<HeardPart>) {
  let text = "";
  for (const part of Array.from(parts)) {
    const next = part[0]?.transcript ?? "";
    const apart = /[\p{L}\p{N}\p{P}]$/u.test(text) && /^[\p{L}\p{N}]/u.test(next);
    const spaceless = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}。、，！？]$/u.test(text);
    text += (apart && !spaceless ? " " : "") + next;
  }
  return text.trim();
}

/** Why the engine stopped listening, in the reader's language; nothing when
 * it was told to. */
function refusal(error = "") {
  switch (error) {
    case "aborted":
      return undefined;
    case "no-speech":
      return t("No speech was heard. Try again closer to the microphone.");
    case "not-allowed":
      return t("Pengby may not use the microphone. Allow it in the system settings, then try again.");
    case "audio-capture":
      return t("No microphone was found. Connect one, then try again.");
    case "language-not-supported":
      return t("Dictation does not know this computer’s language.");
    case "network":
    case "service-not-allowed":
      return t("The speech recognition service can’t be reached from here.");
    default:
      return t("Dictation stopped unexpectedly. Try again.");
  }
}

/** The browser engine's recognizer: one run at a time, as with one microphone. */
export function webDictation(create: () => Recognizer, wait = FINISH_WITHIN): DictationSource {
  const listeners = new Set<(id: string | undefined, event: VoiceEvent) => void>();
  let current: { id: string; recognizer: Recognizer; timer?: ReturnType<typeof setTimeout> } | undefined;
  const emit = (id: string, event: VoiceEvent) => listeners.forEach((receive) => receive(id, event));
  function end(run: NonNullable<typeof current>, error?: string) {
    if (current !== run) return;
    current = undefined;
    clearTimeout(run.timer);
    if (error) emit(run.id, { type: "error", message: error });
    emit(run.id, { type: "ended" });
  }
  function drop(id?: string) {
    const run = current;
    if (!run || (id && run.id !== id)) return;
    end(run);
    run.recognizer.abort();
  }
  return {
    async start(id, locale) {
      drop();
      const recognizer = create();
      const run: NonNullable<typeof current> = { id, recognizer };
      current = run;
      recognizer.continuous = true;
      recognizer.interimResults = true;
      recognizer.lang = locale;
      const live = () => current === run;
      recognizer.onstart = () => live() && emit(id, { type: "started" });
      recognizer.onresult = ({ results }) => {
        const text = heardText(results);
        if (live() && text)
          emit(id, { type: "transcript", text, isFinal: Array.from(results).every((part) => !!part.isFinal) });
      };
      recognizer.onerror = ({ error }) => end(run, refusal(error));
      recognizer.onend = () => end(run);
      try {
        recognizer.start();
      } catch (error) {
        if (live()) current = undefined;
        throw error;
      }
    },
    async stop(id) {
      const run = current;
      if (!run || run.id !== id) return;
      run.timer = setTimeout(() => drop(id), wait);
      run.recognizer.stop();
    },
    async cancel(id) {
      drop(id);
    },
    listen(receive) {
      listeners.add(receive);
      return () => void listeners.delete(receive);
    },
  };
}

/** Desktop's own helper, reached through `voice` of the page's bridge. */
export function nativeDictation(bridge: {
  voice(action: "start" | "stop" | "cancel", id: string, locale?: string): Promise<unknown>;
  listen: DictationSource["listen"];
}): DictationSource {
  return {
    start: (id, locale) => bridge.voice("start", id, locale),
    stop: (id) => bridge.voice("stop", id),
    cancel: (id) => bridge.voice("cancel", id),
    listen: bridge.listen,
  };
}

type Engine = { SpeechRecognition?: new () => Recognizer; webkitSpeechRecognition?: new () => Recognizer };
let web: DictationSource | undefined;
/** What listens on `platform`: `native` on macOS, elsewhere the browser
 * engine's recognizer; nothing where there is neither, which leaves the
 * microphone out. */
export function chooseDictation(
  platform: string,
  native: DictationSource,
  engine: Engine = globalThis as Engine,
): DictationSource | undefined {
  if (platform === "darwin") return native;
  // Not known yet: a page that has only begun to load.
  const Recognition = platform ? (engine.SpeechRecognition ?? engine.webkitSpeechRecognition) : undefined;
  if (!Recognition) return undefined;
  // One for all of a page's message boxes, so one ends what another began.
  return (web ??= webDictation(() => new Recognition()));
}
