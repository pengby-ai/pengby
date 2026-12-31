import { onCleanup, onMount } from "solid-js";
import { isTextEntry } from "./text-entry";

/**
 * The keyboard around a card docked above the message box. A card never
 * takes the keyboard from where it is: the message box stays in view under
 * it, so what is typed there stays the next message, and Shift+Tab or the
 * pointer reaches the card's answers. Only when nothing has the keyboard, or
 * in an agent's chat, which has no message box, the card itself takes it
 * (never one of its answers), so Tab reaches them and no key answers by
 * itself. Answered with the keyboard inside it, a card gives the keyboard
 * back to the message box, or to the transcript in an agent's chat.
 */
export function cardKeyboard(
  dock: () => HTMLElement | undefined,
  /** Whether what is typed next was meant for the card, which left by itself:
   * the keyboard then goes to the transcript, so none of it lands in the
   * message box. */
  interrupted: () => boolean = () => false,
) {
  let holding = false;
  onMount(() => {
    const element = dock();
    if (!element) return;
    const active = document.activeElement;
    const idle = !active || active === document.body;
    const agentChat =
      !document.querySelector("[data-composer-input]") &&
      !!active?.closest(".conversation") &&
      !isTextEntry(active);
    if (idle || agentChat) element.focus({ preventScroll: true });
  });
  onCleanup(() => {
    if (!holding) return;
    const cut = interrupted();
    queueMicrotask(() => {
      const active = document.activeElement;
      // The next card took it, or the person put it somewhere.
      if (active && active !== document.body && active.isConnected) return;
      const box = cut ? null : document.querySelector<HTMLTextAreaElement>("[data-composer-input]");
      (box && !box.disabled ? box : document.querySelector<HTMLElement>(".transcript"))?.focus({
        preventScroll: true,
      });
    });
  });
  return (element: HTMLElement) => {
    // The card itself binds no key; what is typed on it goes to the message
    // box, where it was meant.
    element.addEventListener("keydown", (event) => {
      const box = document.querySelector<HTMLTextAreaElement>("[data-composer-input]");
      if (
        event.target !== element ||
        event.key.length !== 1 ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        event.isComposing ||
        !box ||
        box.disabled
      )
        return;
      event.preventDefault();
      box.focus({ preventScroll: true });
      if (!document.execCommand("insertText", false, event.key)) {
        box.setRangeText(event.key, box.selectionStart, box.selectionEnd, "end");
        box.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    element.addEventListener("focusin", () => (holding = true));
    element.addEventListener("focusout", (event) => {
      // Focus lost with its button (answered, disabled) is still held here.
      const next = event.relatedTarget;
      if (next instanceof Node && !element.contains(next)) holding = false;
    });
  };
}
