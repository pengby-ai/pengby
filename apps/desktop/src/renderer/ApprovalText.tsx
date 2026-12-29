import { createMemo, createSignal, For, Show } from "solid-js";
import { approvalParts, longText } from "./approval-text";
import { formatNumber, t } from "./i18n";

function Named(props: { text: string }) {
  return (
    <For each={approvalParts(props.text)}>
      {(part) =>
        part.named ? (
          <span class="spelled-code named-character" title={t("A character that does not show, or changes the order the text is read in")}>
            {part.text}
          </span>
        ) : (
          part.text
        )
      }
    </For>
  );
}

/** Text a request carries (a command, a path, a rule) as its approval card
 * shows it: nothing in it hides or reorders the rest (`approval-text.ts`).
 * With `cut`, a very long one shows its two ends and says what is between. */
export function ApprovalText(props: { text: string; cut?: boolean }) {
  const long = createMemo(() => (props.cut ? longText(props.text) : undefined));
  const [whole, setWhole] = createSignal(false);
  return (
    <Show when={!whole() && long()} fallback={<Named text={props.text} />}>
      {(cut) => (
        <>
          <Named text={cut().head} />
          <button type="button" class="approval-cut" onClick={() => setWhole(true)}>
            <span>
              {cut().lines > 1
                ? t("{count} more lines", { count: formatNumber(cut().lines) })
                : t("{count} more characters", { count: formatNumber(cut().characters) })}
              <Show when={cut().named}>
                <span class="approval-cut-named">
                  {" · "}
                  {t("{count} of its characters do not show", { count: formatNumber(cut().named) })}
                </span>
              </Show>
            </span>
            <span class="approval-cut-show">{t("Show all")}</span>
          </button>
          <Named text={cut().tail} />
        </>
      )}
    </Show>
  );
}
