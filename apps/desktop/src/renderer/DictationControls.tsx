import { Show } from "solid-js";
import type { createDictation } from "./dictation";
import { t } from "./i18n";
import { shortcutText } from "./search";
import { Button, Icon } from "./ui";

type Dictation = ReturnType<typeof createDictation>;

/** A message box's microphone, with what it is doing beside it; nothing
 * where no dictation is to be had. */
export function DictationButton(props: { voice: Dictation; platform: string; disabled?: boolean; class?: string }) {
  const name = () => (props.voice.active() ? t("Stop dictation") : t("Start dictation"));
  return (
    <Show when={props.voice.supported()}>
      <Show when={props.voice.active() || props.voice.polishing()}>
        <span class="dictation-status" classList={{ polishing: !props.voice.active() }} role="status">
          {props.voice.status() === "starting"
            ? t(props.voice.preparation())
            : props.voice.status() === "finishing"
              ? t("Finishing…")
              : props.voice.active()
                ? t("Listening…")
                : t("Polishing…")}
        </span>
      </Show>
      <button
        type="button"
        class={"icon-button dictation-button" + (props.class ? " " + props.class : "")}
        classList={{ recording: props.voice.active() }}
        aria-label={name()}
        title={props.voice.active() ? name() : `${name()} (${shortcutText("Mod+Shift+M", props.platform)})`}
        aria-pressed={props.voice.active()}
        disabled={props.disabled || props.voice.status() === "finishing"}
        // The message box keeps the keyboard.
        onPointerDown={(event) => event.preventDefault()}
        onClick={() => void props.voice.toggle()}
      >
        <Icon name="mic" size="lg" />
      </button>
    </Show>
  );
}

/** Why dictation could not go on, until it is put away or starts again. */
export function DictationError(props: { voice: Dictation }) {
  return (
    <Show when={props.voice.error()}>
      <div class="dictation-error" role="alert">
        <span>{props.voice.error()}</span>
        <Button icon="close" label={t("Dismiss dictation error")} onClick={props.voice.clearError} />
      </div>
    </Show>
  );
}
