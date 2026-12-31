import { Show } from "solid-js";
import { t } from "./i18n";
import { Icon } from "./ui";
import { Markdown } from "./Markdown";
import { isOpen, setOpen } from "./disclosure";
import { planOutcome, type PresentedPlan } from "./presentation";
import "./presentation.css";

/** A plan once it is decided on: what it was, what became of it, and the
 * plan itself to read again. */
export function PlanRecord(props: { id: string; plan: PresentedPlan; waiting: boolean }) {
  const key = () => `plan:${props.id}`;
  const outcome = () => planOutcome(props.plan, props.waiting);
  return (
    <details
      class="tool-call tool-question plan-record"
      data-status={props.waiting ? "running" : "done"}
      data-tone={outcome().tone}
      open={isOpen(key())}
      onToggle={(event) => setOpen(key(), event.currentTarget.open)}
    >
      <summary>
        <span class="tool-mark" aria-hidden="true">
          <Icon name="book" size="sm" />
        </span>
        <strong>{t("Plan")}</strong>
        <span class="tool-target" title={props.plan.title} dir="auto">
          {props.plan.title}
        </span>
        <span class="plan-outcome">
          <Show when={outcome().tone === "approved"}>
            <Icon name="check" size="xs" />
          </Show>
          <bdi>{outcome().text}</bdi>
        </span>
        <Icon name="chevron" size="xs" class="tool-chevron" />
      </summary>
      <Show when={isOpen(key())}>
        <div class="tool-body plan-record-body">
          <Show when={props.plan.feedback}>
            {(feedback) => (
              <blockquote class="plan-record-feedback" dir="auto">
                {feedback()}
              </blockquote>
            )}
          </Show>
          <p class="plan-record-summary" dir="auto">
            {props.plan.summary}
          </p>
          <Markdown text={props.plan.body} />
        </div>
      </Show>
    </details>
  );
}

/** Where the model started over from an approved plan: a rule across the
 * transcript that opens on what it started with. */
export function FreshContextDivider(props: { id: string; text: string }) {
  const key = () => `fresh:${props.id}`;
  const body = `fresh-${props.id}`;
  const shown = () => isOpen(key());
  return (
    <div class="handoff">
      <div class="fork-origin">
        <button
          type="button"
          class="fork-origin-link"
          aria-expanded={shown()}
          aria-controls={body}
          onClick={() => setOpen(key(), !shown())}
        >
          <Icon name="layers" size="sm" />
          <span>{t("Fresh context · only the approved plan")}</span>
          <Icon name="chevron" size="xs" class="handoff-chevron" />
        </button>
      </div>
      <Show when={shown()}>
        <div class="handoff-note" id={body}>
          <Markdown text={props.text} />
        </div>
      </Show>
    </div>
  );
}
