import { t } from "./i18n";
import { Show, createSignal, onCleanup, onMount } from "solid-js";
import { Button } from "./ui";
import { composing } from "./text-entry";

/**
 * A comment typed under what it is about: a diff line in Review, or lines of a
 * Markdown file's Preview. Enter adds it to the message, Shift+Enter starts a
 * new line, Escape cancels. Where a question can be asked right there
 * (Review), Ask stands beside it, with Mod+Shift+Enter.
 */
export function InlineComment(props: {
  label: string;
  side?: "original" | "updated";
  /** The text box's name and placeholder; a diff line's by default. */
  inputLabel?: string;
  placeholder?: string;
  /** Whether the text box takes the keyboard when it is drawn (it does by default). */
  autofocus?: boolean;
  value: string;
  onInput: (value: string) => void;
  onCancel: () => void;
  onSubmit: (value: string) => Promise<void>;
  /** Asks what is typed as a question instead, answered under the line. */
  ask?: {
    run: (value: string) => Promise<void>;
    /** The keys for both actions, as this system writes them. */
    askKeys: string;
    addKeys: string;
  };
}) {
  let input!: HTMLTextAreaElement;
  const [busy, setBusy] = createSignal(false);
  async function submit(action = props.onSubmit) {
    const value = props.value.trim();
    if (!value || busy()) return;
    setBusy(true);
    try {
      await action(value);
    } finally {
      setBusy(false);
    }
  }
  onMount(() => {
    if (props.autofocus === false) return;
    const frame = requestAnimationFrame(() => {
      input.focus({ preventScroll: true });
      input.closest(".diff-comment")?.scrollIntoView({ block: "nearest" });
    });
    onCleanup(() => cancelAnimationFrame(frame));
  });
  return (
    <form
      class="diff-comment"
      data-side={props.side}
      aria-label={t("Comment on {target}", { target: props.label })}
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
      onKeyDown={(event) => {
        if (composing(event)) return;
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          if (!busy()) props.onCancel();
        }
      }}
    >
      <Show when={props.ask}>
        <header class="diff-comment-head">
          <span class="diff-comment-label" title={props.label}>
            {props.label}
          </span>
          <Button icon="close" size="sm" label={t("Cancel")} disabled={busy()} onClick={props.onCancel} />
        </header>
      </Show>
      <label>
        <Show when={!props.ask}>
          <span class="diff-comment-label" title={props.label}>
            {props.label}
          </span>
        </Show>
        <textarea
          ref={input}
          rows={3}
          aria-label={props.inputLabel ?? t("Review comment")}
          placeholder={props.placeholder ?? t("Comment on this line…")}
          value={props.value}
          disabled={busy()}
          onInput={(event) => props.onInput(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (composing(event) || event.key !== "Enter") return;
            const ask = event.shiftKey && (event.metaKey || event.ctrlKey) ? props.ask : undefined;
            if (event.shiftKey && !ask) return;
            event.preventDefault();
            event.stopPropagation();
            void submit(ask?.run);
          }}
        />
      </label>
      <footer>
        <span class="diff-comment-hint">{t("Shift+Enter for a new line")}</span>
        <Show
          when={props.ask}
          fallback={
            <button type="button" disabled={busy()} onClick={props.onCancel}>
              {t("Cancel")}
            </button>
          }
        >
          {(ask) => (
            <button
              type="button"
              disabled={busy() || !props.value.trim()}
              title={`${t("Ask")} — ${ask().askKeys}`}
              onClick={() => void submit(ask().run)}
            >
              {t("Ask")}
              <kbd aria-hidden="true">{ask().askKeys}</kbd>
            </button>
          )}
        </Show>
        <button
          type="submit"
          class="primary"
          disabled={busy() || !props.value.trim()}
          title={props.ask && `${t("Add to message")} — ${props.ask.addKeys}`}
        >
          {t("Add to message")}
          <Show when={props.ask}>
            {(ask) => <kbd aria-hidden="true">{ask().addKeys}</kbd>}
          </Show>
        </button>
      </footer>
    </form>
  );
}
