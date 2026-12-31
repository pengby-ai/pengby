import type { PromptEnhanceResponse, Turn } from "@haarness/sdk";
import { createEffect, createMemo, createSignal, on, onCleanup, Show } from "solid-js";
import { enhanceable, keepMentions, PROMPT_ENHANCE } from "./draft-enhance";
import { nextPrompt } from "./ghost-text";
import { errorLine, t } from "./i18n";
import { matchesShortcut, shortcutText } from "./search";
import { useApp } from "./state";
import { Icon } from "./ui";
import "./composer-assist.css";

/**
 * Two quiet helps with the message box: rewriting what is in it, which one
 * key takes back, and the next thing to ask, offered in the empty box after
 * a turn that ended well.
 */
export function createComposerAssist(box: {
  draft: () => string;
  change: (text: string) => void;
  composer: () => HTMLTextAreaElement | undefined;
  /** The chat (or new chat) the box writes for. */
  owner: () => string;
  /** The box can be written in, and nothing above it waits for an answer. */
  free: () => boolean;
  /** Nothing else is going out with the message: no file, no chip. */
  bare: () => boolean;
}) {
  const app = useApp();
  const { state } = app;
  // ---- Rewriting the draft
  const [enhancing, setEnhancing] = createSignal(false);
  /** The draft as it was, and what it became. */
  const [rewritten, setRewritten] = createSignal<{ owner: string; before: string; after: string }>();
  let request = 0;
  const offered = () => !!state.connection?.info.capabilities.includes(PROMPT_ENHANCE);
  const canEnhance = () => offered() && box.free() && enhanceable(box.draft());
  /** The rewritten text still stands as it came, so it can be taken back. */
  const undoable = () => {
    const last = rewritten();
    return !!last && last.owner === box.owner() && box.draft() === last.after;
  };
  /** As typing it would, so the box's own undo takes it back as well. */
  function replace(text: string) {
    const composer = box.composer();
    if (!composer || composer.disabled) return box.change(text);
    composer.focus({ preventScroll: true });
    composer.setSelectionRange(0, composer.value.length);
    if (!document.execCommand("insertText", false, text) || composer.value !== text) box.change(text);
    composer.setSelectionRange(text.length, text.length);
  }
  const stop = () => {
    request++;
    setEnhancing(false);
  };
  async function enhance() {
    if (enhancing()) return stop();
    if (!canEnhance()) return;
    const mine = ++request;
    const before = box.draft();
    const owner = box.owner();
    setEnhancing(true);
    try {
      const answer = await app.api<PromptEnhanceResponse>("enhancePrompt", {
        draft: before,
        ...(state.selected ? { threadId: state.selected } : {}),
      });
      if (mine !== request) return;
      // Written on, sent or left meanwhile: the person's own words win.
      if (box.owner() !== owner || box.draft() !== before) return;
      const after = keepMentions(before, answer.text);
      if (!after || after === before.trim()) return app.notify(t("Your message already reads well."));
      setRewritten({ owner, before, after });
      replace(after);
    } catch (error) {
      if (mine === request) app.notify(errorLine(error));
    } finally {
      if (mine === request) setEnhancing(false);
    }
  }
  function undo() {
    const last = rewritten();
    if (!last || !undoable()) return;
    setRewritten(undefined);
    replace(last.before);
  }
  createEffect(on(box.owner, stop, { defer: true }));
  onCleanup(stop);

  // ---- The next prompt
  /** The last turn that ended well, as the server says. */
  const [clean, setClean] = createSignal("");
  /** The turn whose suggestion was typed over or put away. */
  const [dismissed, setDismissed] = createSignal("");
  const working = () => state.turns.some((turn) => turn.threadId === state.selected);
  const next = createMemo(() =>
    state.preferences.suggestNext && state.selected && !working() && !state.loadingChat ? nextPrompt(state.items) : undefined,
  );
  createEffect(
    on(
      () => next()?.turn,
      (turn) => {
        if (!turn || turn === clean()) return;
        void app
          .api<Turn>("getTurn", turn)
          .then((answer) => {
            if (answer.status === "completed" && next()?.turn === turn) setClean(turn);
          })
          .catch(() => {});
      },
    ),
  );
  createEffect(
    on(box.draft, (text) => {
      const turn = next()?.turn;
      if (text && turn) setDismissed(turn);
    }),
  );
  const ghost = () => {
    const suggestion = next();
    if (!suggestion || suggestion.turn !== clean() || suggestion.turn === dismissed()) return;
    if (box.draft() || !box.free() || !box.bare()) return;
    return suggestion.hint ? t(suggestion.text) : suggestion.text;
  };

  return {
    offered,
    canEnhance,
    enhancing,
    enhance,
    undoable,
    undo,
    ghost,
    /** The box's keys of its own: Tab takes the suggestion, Escape puts it
     * away, and the shortcut rewrites. True when it took the key. */
    key(event: KeyboardEvent) {
      const plain = !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
      const suggestion = plain && (event.key === "Tab" || event.key === "Escape") ? ghost() : undefined;
      if (suggestion) {
        event.preventDefault();
        event.stopPropagation();
        if (event.key === "Tab") replace(suggestion);
        else setDismissed(next()?.turn ?? "");
        return true;
      }
      if (event.key === "Escape" && plain && enhancing()) {
        event.preventDefault();
        event.stopPropagation();
        stop();
        return true;
      }
      const shortcut = state.preferences.shortcuts.enhance;
      if (!shortcut || !matchesShortcut(event, shortcut, state.platform) || !(canEnhance() || enhancing())) return false;
      event.preventDefault();
      if (!event.repeat) void enhance();
      return true;
    },
  };
}
export type ComposerAssist = ReturnType<typeof createComposerAssist>;

/** Rewrite the draft, or take that back: one of them at a time, as a narrow
 * box has little room. Absent while the box is empty. */
export function EnhanceControls(props: { assist: ComposerAssist }) {
  const app = useApp();
  const keys = () => shortcutText(app.state.preferences.shortcuts.enhance ?? "", app.state.platform);
  const name = () => (props.assist.enhancing() ? t("Stop improving") : t("Improve this message"));
  return (
    <>
      <Show when={props.assist.undoable()}>
        <button
          type="button"
          class="enhance-undo"
          aria-label={t("Undo")}
          title={t("Bring back what you wrote")}
          onPointerDown={(event) => event.preventDefault()}
          onClick={props.assist.undo}
        >
          <Icon name="undo" size="xs" />
          <span>{t("Undo")}</span>
        </button>
      </Show>
      <Show when={(props.assist.canEnhance() && !props.assist.undoable()) || props.assist.enhancing()}>
        <button
          type="button"
          class="icon-button enhance-button"
          classList={{ working: props.assist.enhancing() }}
          aria-label={name()}
          aria-busy={props.assist.enhancing() || undefined}
          title={keys() && !props.assist.enhancing() ? `${name()} (${keys()})` : name()}
          onPointerDown={(event) => event.preventDefault()}
          onClick={() => void props.assist.enhance()}
        >
          <Icon name="enhance" size="lg" />
        </button>
      </Show>
      <span class="sr-only" role="status">
        {props.assist.enhancing() ? t("Improving your message…") : props.assist.undoable() ? t("Message improved") : ""}
      </span>
    </>
  );
}

/** The key that takes the suggestion, at the end of the empty box. */
export function GhostHint(props: { assist: ComposerAssist }) {
  return (
    <Show when={props.assist.ghost()}>
      <kbd class="ghost-key" aria-hidden="true">Tab</kbd>
    </Show>
  );
}
