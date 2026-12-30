import { For, Match, Show, Switch, createEffect, createSignal, createUniqueId, on, onCleanup, onMount } from "solid-js";
import { t } from "./i18n";
import { Button, Icon } from "./ui";
import { Markdown } from "./Markdown";
import { Shimmer } from "./Shimmer";
import { useApp } from "./state";
import { composing } from "./text-entry";
import { shortcutText } from "./search";
import {
  focusWanted,
  foldReviewThread,
  retryReview,
  reviewAnswer,
  reviewAsking,
  stopReview,
  takesFocus,
  type ReviewThread,
} from "./review-threads";
import type { ReviewTurn } from "./review-qa";
import "./review-thread.css";

/**
 * The questions asked under a line of the diff and their answers, with a box
 * for the next one. It folds to one line, and × puts it away. What is typed
 * in the box can also go to the chat's message, as a comment on the line.
 */
export function ReviewThreadCard(props: {
  view: string;
  anchor: string;
  thread: ReviewThread;
  label: string;
  /** The line reads differently now than when it was asked about. */
  changed: boolean;
  draft: string;
  onDraft: (value: string) => void;
  onAsk: (question: string) => void;
  /** Not there for a line the diff no longer has. */
  onAddComment?: (value: string) => Promise<void>;
  onAddAnswer: (turn: ReviewTurn) => Promise<void>;
  onClose: () => void;
}) {
  const app = useApp();
  const body = createUniqueId();
  let card!: HTMLElement;
  let toggle!: HTMLButtonElement;
  let input: HTMLTextAreaElement | undefined;
  const [adding, setAdding] = createSignal(false);
  const asking = () => reviewAsking(props.view, props.anchor);
  const ready = () => !!props.draft.trim() && !adding();
  const fit = () => {
    if (!input) return;
    input.style.height = "auto";
    input.style.height = input.scrollHeight + "px";
  };
  createEffect(on(() => props.draft, () => queueMicrotask(fit)));
  // Only a card a person just asked in or opened takes the keyboard: one that
  // comes back into view as the diff scrolls leaves it where it is.
  createEffect(
    on(focusWanted, (wanted) => {
      if (!wanted) return;
      const frame = requestAnimationFrame(() => {
        if (!input?.isConnected || !takesFocus(props.view, props.anchor)) return;
        input.focus({ preventScroll: true });
        card.scrollIntoView({ block: "nearest" });
      });
      onCleanup(() => cancelAnimationFrame(frame));
    }),
  );
  const fold = (collapsed: boolean) => foldReviewThread(props.view, props.anchor, collapsed);
  function ask() {
    if (!ready() || asking()) return;
    props.onAsk(props.draft.trim());
  }
  async function add() {
    if (!ready() || !props.onAddComment) return;
    setAdding(true);
    try {
      await props.onAddComment(props.draft.trim());
    } finally {
      setAdding(false);
    }
  }
  const keys = (shortcut: string) => shortcutText(shortcut, app.state.platform);
  return (
    <section
      ref={card}
      class="diff-comment review-thread"
      classList={{ collapsed: props.thread.collapsed }}
      aria-label={t("Questions about {target}", { target: props.label })}
      data-side={props.thread.target.side}
      onKeyDown={(event) => {
        if (composing(event) || event.key !== "Escape") return;
        event.preventDefault();
        event.stopPropagation();
        // Folded, the card keeps its answers and what is in its box.
        fold(true);
        toggle.focus({ preventScroll: true });
      }}
    >
      <header class="diff-comment-head">
        <button
          ref={toggle}
          type="button"
          class="review-thread-toggle"
          aria-expanded={!props.thread.collapsed}
          aria-controls={props.thread.collapsed ? undefined : body}
          onClick={() => fold(!props.thread.collapsed)}
        >
          <Icon name="chevron" size="sm" class="review-thread-chevron" />
          <span class="diff-comment-label" title={props.label}>
            {props.label}
          </span>
          <Show when={props.thread.collapsed}>
            <span class="review-thread-excerpt" dir="auto">
              {props.thread.turns.at(-1)?.question}
            </span>
          </Show>
          <Show when={props.thread.collapsed && asking()}>
            <span class="review-thread-status">
              <Shimmer>{t("Thinking…")}</Shimmer>
            </span>
          </Show>
        </button>
        <Button icon="close" size="sm" label={t("Close questions")} onClick={props.onClose} />
      </header>
      <Show when={!props.thread.collapsed}>
        <div class="review-thread-body" id={body}>
          <Show when={props.changed}>
            <p class="review-thread-note">{t("This line has changed since you asked.")}</p>
          </Show>
          <For each={props.thread.turns}>
            {(turn, at) => (
              <Turn
                turn={turn}
                answer={reviewAnswer(props.view, props.anchor, turn)}
                last={at() === props.thread.turns.length - 1}
                onRetry={() => retryReview(props.view, props.anchor)}
                onAdd={() => props.onAddAnswer(turn)}
              />
            )}
          </For>
          <form
            class="review-thread-box"
            onSubmit={(event) => {
              event.preventDefault();
              ask();
            }}
          >
            <textarea
              ref={(element) => {
                input = element;
                onMount(fit);
              }}
              rows={1}
              aria-label={t("Ask a follow-up")}
              placeholder={t("Ask a follow-up")}
              value={props.draft}
              disabled={adding()}
              onInput={(event) => props.onDraft(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (composing(event) || event.key !== "Enter") return;
                const mod = event.metaKey || event.ctrlKey;
                if (event.shiftKey && !mod) return;
                event.preventDefault();
                event.stopPropagation();
                if (mod && !event.shiftKey) void add();
                else ask();
              }}
            />
            <Show when={props.onAddComment}>
              <Button
                icon="compose"
                size="sm"
                label={t("Add to message")}
                hint={keys("Mod+Enter")}
                disabled={!ready()}
                onClick={() => void add()}
              />
            </Show>
            <Show
              when={asking()}
              fallback={
                <Button
                  icon="send"
                  size="sm"
                  class="review-thread-send"
                  label={t("Ask")}
                  hint={keys("Enter")}
                  disabled={!ready()}
                  onClick={ask}
                />
              }
            >
              <Button
                icon="stop"
                size="sm"
                class="review-thread-stop"
                label={t("Stop")}
                onClick={() => {
                  stopReview(props.view, props.anchor);
                  input?.focus({ preventScroll: true });
                }}
              />
            </Show>
          </form>
        </div>
      </Show>
    </section>
  );
}

function Turn(props: {
  turn: ReviewTurn;
  answer: string;
  last: boolean;
  onRetry: () => void;
  onAdd: () => Promise<void>;
}) {
  const app = useApp();
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  async function copy() {
    await navigator.clipboard.writeText(props.answer);
    setCopied(true);
    clearTimeout(timer);
    timer = setTimeout(() => setCopied(false), 1600);
  }
  return (
    <article class="review-turn" aria-busy={props.turn.state === "pending"}>
      <p class="review-turn-question" dir="auto">
        {props.turn.question}
      </p>
      <Show when={props.answer}>
        <Markdown text={props.answer} live={props.turn.state === "pending"} />
      </Show>
      <Switch>
        <Match when={props.turn.state === "pending" && !props.answer}>
          <p class="review-thread-status" role="status">
            <Shimmer>{t("Thinking…")}</Shimmer>
          </p>
        </Match>
        <Match when={props.turn.state === "error" || props.turn.state === "stopped"}>
          <p
            class="review-turn-ended"
            classList={{ failed: props.turn.state === "error" }}
            role={props.turn.state === "error" ? "alert" : undefined}
          >
            <span dir="auto">{props.turn.state === "error" ? props.turn.error : t("Stopped")}</span>
            <Show when={props.last}>
              <button type="button" class="review-turn-action" onClick={props.onRetry}>
                <Icon name="refresh" size="xs" />
                {t("Retry")}
              </button>
            </Show>
          </p>
        </Match>
      </Switch>
      <Show when={props.turn.state === "done" && props.answer}>
        <div class="review-turn-actions">
          <button type="button" class="review-turn-action" onClick={() => void app.run(copy)}>
            <Icon name={copied() ? "check" : "copy"} size="xs" />
            {copied() ? t("Copied") : t("Copy")}
          </button>
          <button type="button" class="review-turn-action" onClick={() => void app.run(props.onAdd)}>
            <Icon name="compose" size="xs" />
            {t("Add to chat")}
          </button>
        </div>
      </Show>
    </article>
  );
}
