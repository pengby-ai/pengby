import { For } from "solid-js";

/** A few exclusive choices side by side, moved between with the arrow keys as radio buttons are. */
export function Segmented<V extends string>(props: {
  label: string;
  options: readonly { value: V; label: string; tone?: string }[];
  value: V | undefined;
  /** The choice stands by default, not because anyone made it. */
  quiet?: boolean;
  disabled?: boolean;
  onChange: (value: V) => void;
}) {
  let group!: HTMLDivElement;
  return (
    <div
      ref={group}
      class="segmented"
      role="radiogroup"
      aria-label={props.label}
      data-quiet={props.quiet ? "" : undefined}
      onKeyDown={(event) => {
        const forward = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
        if (!forward || props.disabled) return;
        event.preventDefault();
        const sideways = event.key === "ArrowLeft" || event.key === "ArrowRight";
        const flip = sideways && getComputedStyle(group).direction === "rtl" ? -1 : 1;
        const index = Math.max(0, props.options.findIndex((option) => option.value === props.value));
        const next = props.options[(index + forward * flip + props.options.length) % props.options.length];
        props.onChange(next.value);
        queueMicrotask(() => group.querySelector<HTMLElement>(`[data-value="${next.value}"]`)?.focus());
      }}
    >
      <For each={props.options}>
        {(option, index) => (
          <button
            type="button"
            role="radio"
            data-value={option.value}
            data-tone={option.tone}
            aria-checked={props.value === option.value}
            tabindex={props.value === option.value || (props.value === undefined && index() === 0) ? 0 : -1}
            disabled={props.disabled}
            onClick={() => (props.value !== option.value || props.quiet) && props.onChange(option.value)}
          >
            {option.label}
          </button>
        )}
      </For>
    </div>
  );
}
