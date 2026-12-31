import { Show, createSignal, createUniqueId, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { floatingSpan, onNativeArea } from "./native-area";
import "./tooltip.css";

/** What a control's tooltip says: its name, one line on what it does or how
 * it stands, and the shortcut that does the same. All already translated. */
export interface Tip {
  title: string;
  detail?: string;
  keys?: string;
}

/** Long enough that a pointer passing over the title bar shows nothing. */
const REST = 80;
/** After one tooltip closes, a neighbour's opens at once for this long. */
const NEIGHBOUR = 400;
/** Time for the pointer to cross from the control onto its tooltip. */
const CROSSING = 120;
const GAP = 6;
const EDGE = 8;

let lastClosed = -Infinity;
/** The tooltip on screen: another one opening closes it. */
let closeShown: (() => void) | undefined;

/**
 * A tooltip for one control, in place of the browser's own `title`: it opens
 * almost at once under the pointer and at once with keyboard focus, stays
 * while the pointer is over it, and goes with the pointer, the focus, a press
 * or Esc. Spread `handlers` on the control, point its `aria-describedby` at
 * `describedBy()` and render `view()` beside it.
 */
export function createTooltip(anchor: () => HTMLElement, tip: () => Tip | undefined) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const close = () => {
    clearTimeout(timer);
    if (!open()) return;
    setOpen(false);
    lastClosed = performance.now();
    if (closeShown === close) closeShown = undefined;
  };
  const show = () => {
    clearTimeout(timer);
    if (open() || !tip()) return;
    closeShown?.();
    closeShown = close;
    setOpen(true);
  };
  const leave = () => {
    clearTimeout(timer);
    timer = setTimeout(close, CROSSING);
  };
  onCleanup(close);
  return {
    describedBy: () => (open() && tip() ? id : undefined),
    handlers: {
      onPointerEnter: (event: PointerEvent) => {
        if (event.pointerType === "touch") return;
        clearTimeout(timer);
        // Between neighbours nothing waits, so the bar can be read across.
        if (closeShown || performance.now() - lastClosed < NEIGHBOUR) show();
        else timer = setTimeout(show, REST);
      },
      onPointerLeave: leave,
      onFocus: (event: FocusEvent) => {
        const keyboard = !document.documentElement.hasAttribute("data-pointer-focus");
        if (keyboard && (event.currentTarget as HTMLElement).matches(":focus-visible")) show();
      },
      onBlur: close,
      onPointerDown: close,
    },
    close,
    view: () => (
      <Show when={open() && tip()}>
        {(shown) => (
          <Tooltip id={id} anchor={anchor} tip={shown()} onEnter={() => clearTimeout(timer)} onLeave={leave} onClose={close} />
        )}
      </Show>
    ),
  };
}

function Tooltip(props: {
  id: string;
  anchor: () => HTMLElement;
  tip: Tip;
  onEnter: () => void;
  onLeave: () => void;
  onClose: () => void;
}) {
  const [place, setPlace] = createSignal<{ left: number; top: number }>();
  let box!: HTMLDivElement;
  const position = () => {
    const anchor = props.anchor().getBoundingClientRect();
    const { width, height } = box.getBoundingClientRect();
    const span = floatingSpan(anchor, width);
    const centred = anchor.left + anchor.width / 2 - width / 2;
    const below = anchor.bottom + GAP;
    setPlace({
      left: Math.round(Math.max(span.start + EDGE, Math.min(centred, span.end - EDGE - width))),
      top: Math.round(below + height > window.innerHeight - EDGE ? anchor.top - GAP - height : below),
    });
  };
  onMount(() => {
    position();
    // Its words can change while it shows: remote access connects, say.
    const observer = new ResizeObserver(position);
    observer.observe(box);
    const keys = (event: KeyboardEvent) => {
      if (event.key === "Escape") props.onClose();
    };
    // Before anything that keeps the key to itself.
    document.addEventListener("keydown", keys, true);
    window.addEventListener("resize", position);
    window.addEventListener("blur", props.onClose);
    onCleanup(onNativeArea(position));
    onCleanup(() => {
      observer.disconnect();
      document.removeEventListener("keydown", keys, true);
      window.removeEventListener("resize", position);
      window.removeEventListener("blur", props.onClose);
    });
  });
  return (
    <Portal>
      <div
        ref={box}
        id={props.id}
        class="tooltip"
        role="tooltip"
        style={{
          left: (place()?.left ?? 0) + "px",
          top: (place()?.top ?? 0) + "px",
          visibility: place() ? undefined : "hidden",
        }}
        onPointerEnter={props.onEnter}
        onPointerLeave={props.onLeave}
      >
        <span class="tooltip-title">
          <span>{props.tip.title}</span>
          <Show when={props.tip.keys}>
            <kbd>{props.tip.keys}</kbd>
          </Show>
        </span>
        <Show when={props.tip.detail}>
          <span class="tooltip-detail">{props.tip.detail}</span>
        </Show>
      </div>
    </Portal>
  );
}
