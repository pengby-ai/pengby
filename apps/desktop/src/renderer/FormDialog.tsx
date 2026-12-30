import { t } from "./i18n";
import { Show, createSignal, onMount, type Accessor, type JSX } from "solid-js";
import { Button, ErrorNotice, dismissOnBackdrop, focusFirstField } from "./ui";
import { cancelled } from "./error-text";

/** Preserve failed drafts and allow dismissal without waiting for pending writes. */
export function FormDialog(props: {
  title: string;
  description?: string;
  submit?: string;
  class?: string;
  submitDisabled?: boolean;
  pendingLabel?: string;
  pending?: boolean;
  save: () => Promise<unknown>;
  /** A second way to go on, between Cancel and the main one. */
  extra?: { label: string; pendingLabel: string; save: () => Promise<unknown> };
  close: () => void;
  children: (busy: Accessor<boolean>) => JSX.Element;
}) {
  const [busy, setBusy] = createSignal<false | "main" | "extra">(false);
  const [error, setError] = createSignal("");
  let dialog!: HTMLDialogElement;
  let alert!: HTMLParagraphElement;
  onMount(() => {
    dialog.showModal();
    // With nothing to fill in, on what the dialog is for.
    focusFirstField(dialog, dialog.querySelector<HTMLElement>("footer button[type=submit]:not(:disabled)"));
  });
  const locked = () => !!busy() || !!props.pending;
  const run = async (which: "main" | "extra", save: () => Promise<unknown>) => {
    setError("");
    setBusy(which);
    try {
      await save();
      setBusy(false);
      close();
    } catch (error) {
      setBusy(false);
      if (cancelled(error)) return;
      setError(error instanceof Error ? error.message : String(error));
      alert?.focus();
    }
  };
  const close = () => {
    if (!dialog.isConnected || !dialog.open) return;
    dialog.close();
    props.close();
  };
  return (
    <dialog
      ref={dialog}
      class={`dialog editor-dialog ${props.class ?? ""}`}
      aria-label={props.title}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      {...dismissOnBackdrop(close)}
    >
      <form
        onInput={() => setError("")}
        onChange={() => setError("")}
        onSubmit={(event) => {
          event.preventDefault();
          if (locked() || props.submitDisabled || !props.submit) return;
          void run("main", props.save);
        }}
      >
        <header>
          <div>
            <h2>{props.title}</h2>
            <Show when={props.description}>
              <p class="muted">{props.description}</p>
            </Show>
          </div>
          <Button
            icon="close"
            label={t("Close dialog")}
            onClick={close}
          />
        </header>
        {/* Clear a failed save on click, not pointerdown: dropping the alert
            shrinks the dialog, which re-centres, so the pointer would come up
            outside the control it pressed and the click would be lost. The
            capture phase also sees pickers, whose trigger stops the click. */}
        <fieldset
          disabled={locked()}
          on:click={{ handleEvent: () => setError(""), capture: true }}
          onKeyDown={() => setError("")}
        >
          {props.children(locked)}
        </fieldset>
        <Show when={error()}>
          <ErrorNotice ref={(element) => (alert = element)} error={error()} focusable />
        </Show>
        <footer>
          <button type="button" onClick={close}>
            {props.submit ? t("Cancel") : t("Close")}
          </button>
          <Show when={props.extra}>
            {(extra) => (
              <button
                type="button"
                disabled={locked() || props.submitDisabled}
                onClick={() => void run("extra", extra().save)}
              >
                {busy() === "extra" ? extra().pendingLabel : extra().label}
              </button>
            )}
          </Show>
          <Show when={props.submit}>
            <button
              class="primary"
              type="submit"
              disabled={locked() || props.submitDisabled}
            >
              {busy() === "main" ? (props.pendingLabel ?? t("Saving…")) : props.submit}
            </button>
          </Show>
        </footer>
      </form>
    </dialog>
  );
}
