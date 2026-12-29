import { createEffect, createSignal, createUniqueId, onCleanup, Show } from "solid-js";
import { t } from "./i18n";
import { Icon } from "./ui";

/** Beside a request that came in a chat set to answer by itself: a quiet
 * button that says why this one is a person's to answer all the same. */
export function AskedBecause(props: { reason: string }) {
  const [open, setOpen] = createSignal(false);
  const id = createUniqueId();
  let holder!: HTMLSpanElement;
  createEffect(() => {
    if (!open()) return;
    const away = (event: Event) => {
      if (!holder.contains(event.target as Node)) setOpen(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // Only the note closes: not the dialog, nor the work under way.
      event.preventDefault();
      event.stopImmediatePropagation();
      setOpen(false);
      holder.querySelector("button")?.focus({ preventScroll: true });
    };
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    document.addEventListener("keydown", escape, true);
    onCleanup(() => {
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
      document.removeEventListener("keydown", escape, true);
    });
  });
  return (
    <span class="asked-because" ref={holder}>
      <button
        type="button"
        class="icon-button"
        aria-label={t("Why am I being asked?")}
        title={t("Why am I being asked?")}
        aria-expanded={open()}
        aria-controls={open() ? id : undefined}
        onClick={() => setOpen((value) => !value)}
      >
        <Icon name="info" size="sm" />
      </button>
      <Show when={open()}>
        <div class="asked-because-note popover" id={id} role="status">
          <strong>{t("Why am I being asked?")}</strong>
          <p dir="auto">{props.reason}</p>
        </div>
      </Show>
    </span>
  );
}
