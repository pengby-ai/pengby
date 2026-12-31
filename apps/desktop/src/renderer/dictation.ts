import { createEffect, createSignal, onCleanup, on } from "solid-js";
import type { Connection, VoiceEvent } from "../shared";
import type { DictationPolishResponse } from "@haarness/sdk";
import { errorLine } from "./i18n";
import { cancelled } from "./error-text";
import { chooseDictation, nativeDictation, type DictationSource } from "./dictation-source";
import { createPolish, type DictatedSpan, type PolishEdit } from "./dictation-polish";

export function insertDictation(
  base: string,
  start: number,
  end: number,
  text: string,
) {
  const spoken = text.trim();
  if (!spoken) return { text: base, start, caret: start };
  const before = base.slice(0, start),
    after = base.slice(end);
  const prefix = before && !/\s$/.test(before) ? " " : "";
  const suffix = after && !/^[\s.,!?;:)]/.test(after) ? " " : "";
  return {
    text: before + prefix + spoken + suffix + after,
    /** Where the spoken words begin; they end at `caret`. */
    start: before.length + prefix.length,
    caret: before.length + prefix.length + spoken.length,
  };
}

const native = nativeDictation({
  voice: (action, id, locale) => window.haarness.voice(action, id, locale),
  listen: (receive) =>
    window.haarness.onEvent((event) => {
      if (event.kind === "voice") receive(event.id, event.data as VoiceEvent);
    }),
});
/** What listens for the main window's message boxes on `platform`. */
export const dictationSource = (platform: string) => chooseDictation(platform, native);

/** Dictated words put right by a light model of `model`'s provider, or of
 * the server's default one; nothing from a server that cannot. */
export async function polishWords(
  connection: Pick<Connection, "id" | "info"> | null | undefined,
  text: string,
  model?: { provider: string; model: string },
) {
  if (!connection?.info.capabilities.includes("dictation.polish.v1")) return;
  const answer = await window.haarness.api<DictationPolishResponse>(connection.id, "polishDictation", [
    { text, ...(model ? { provider: model.provider, model: model.model } : {}) },
  ]);
  return answer.polished ? answer.text : undefined;
}

export function createDictation(options: {
  owner: () => string;
  visible: () => boolean;
  /** What listens; nothing where dictation is not to be had. */
  source: () => DictationSource | undefined;
  /** Whether the shortcut is this message box's, with another one on screen. */
  shortcut?: () => boolean;
  textarea: () => HTMLTextAreaElement;
  read: () => string;
  write: (text: string) => void;
  /** Dictated words with their punctuation and capitals put right; nothing
   * when no model can do it or they are fine. */
  polish: (words: string) => Promise<string | undefined>;
  composing: () => boolean;
}) {
  const [status, setStatus] = createSignal<
    "idle" | "starting" | "listening" | "finishing"
  >("idle");
  const [error, setError] = createSignal("");
  const [preparation, setPreparation] = createSignal("Preparing dictation…");
  let run:
    | {
        id: string;
        owner: string;
        base: string;
        start: number;
        end: number;
        source: DictationSource;
        heard?: DictatedSpan;
      }
    | undefined;
  const active = () => status() !== "idle";
  const [polishing, setPolishing] = createSignal(false);
  let applying = false;
  const polish = createPolish({
    ask: options.polish,
    busy: setPolishing,
    composing: options.composing,
    apply,
  });
  /** Changes the dictated words alone: the caret or selection stays on the
   * text it was on, the box where it was scrolled, and Undo brings the words
   * back as they were heard. */
  function apply(edit: PolishEdit) {
    const element = options.textarea();
    const { selectionStart, selectionEnd, selectionDirection, scrollTop } = element;
    applying = true;
    try {
      element.setSelectionRange(edit.start, edit.end);
      if (
        document.activeElement !== element ||
        !document.execCommand("insertText", false, edit.words)
      ) {
        element.setRangeText(edit.words, edit.start, edit.end, "end");
        options.write(element.value);
      }
    } finally {
      applying = false;
    }
    element.setSelectionRange(
      edit.place(selectionStart),
      edit.place(selectionEnd),
      selectionDirection,
    );
    element.scrollTop = scrollTop;
  }
  function silence() {
    const previous = run;
    run = undefined;
    setStatus("idle");
    if (previous) void previous.source.cancel(previous.id).catch(() => {});
  }
  /** Stops listening, and leaves dictated words as they were heard. */
  function cancel() {
    silence();
    polish.drop();
  }
  /** The person changed the message box: what was still being heard no longer
   * fits it, and words being tidied are followed to their new place. */
  function edited(text: string) {
    if (applying) return;
    silence();
    polish.edited(text);
  }
  function receive(id: string | undefined, event: VoiceEvent) {
    const current = run;
    if (!current || current.id !== id || current.owner !== options.owner())
      return;
    if (event.type === "preparing") {
      if (status() === "starting") setPreparation(event.message);
    } else if (event.type === "started") {
      if (status() === "starting") setStatus("listening");
    } else if (event.type === "transcript") {
      const value = insertDictation(
        current.base,
        current.start,
        current.end,
        event.text,
      );
      current.heard = { text: value.text, start: value.start, end: value.caret };
      options.write(value.text);
      options.textarea()?.setSelectionRange(value.caret, value.caret);
    } else if (event.type === "error") {
      setError(event.message);
      cancel();
    } else if (event.type === "ended") {
      run = undefined;
      setStatus("idle");
      if (current.heard && options.read() === current.heard.text) void polish.begin(current.heard);
    }
  }
  createEffect(
    on(options.source, (source) => {
      if (source) onCleanup(source.listen(receive));
    }),
  );
  async function toggle() {
    if (active()) {
      if (!run) return;
      setStatus("finishing");
      await run.source.stop(run.id).catch((error) => {
        if (!cancelled(error)) setError(errorLine(error));
        cancel();
      });
      return;
    }
    const source = options.source();
    if (!source || !options.visible()) return;
    polish.drop();
    const element = options.textarea();
    const current: NonNullable<typeof run> = {
      id: crypto.randomUUID(),
      owner: options.owner(),
      source,
      base: options.read(),
      start: element.selectionStart,
      end: element.selectionEnd,
    };
    run = current;
    setError("");
    setPreparation("Preparing dictation…");
    setStatus("starting");
    element.focus();
    try {
      await source.start(current.id, navigator.language);
    } catch (error) {
      if (run !== current) return;
      if (!cancelled(error)) setError(errorLine(error));
      cancel();
    }
  }
  createEffect(
    on(
      () => options.owner() + ":" + options.visible(),
      () => {
        cancel();
        setError("");
      },
    ),
  );
  const shortcut = (event: KeyboardEvent) => {
    if (
      options.visible() &&
      (options.shortcut?.() ?? true) &&
      options.source() &&
      (event.metaKey || event.ctrlKey) &&
      event.shiftKey &&
      event.code === "KeyM"
    ) {
      event.preventDefault();
      void toggle();
    }
  };
  document.addEventListener("keydown", shortcut);
  onCleanup(() => {
    cancel();
    document.removeEventListener("keydown", shortcut);
  });
  return {
    supported: () => !!options.source(),
    status,
    preparation,
    active,
    polishing,
    error,
    clearError: () => setError(""),
    cancel,
    edited,
    /** The words are on their way as they stand. */
    keep: polish.drop,
    toggle,
  };
}
