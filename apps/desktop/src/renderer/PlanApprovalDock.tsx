import { Show, createSignal, createUniqueId } from "solid-js";
import type * as T from "@haarness/sdk";
import { t } from "./i18n";
import { useApp } from "./state";
import { Icon } from "./ui";
import { Markdown } from "./Markdown";
import { composing } from "./text-entry";
import { shortcutText } from "./search";
import { cardKeyboard } from "./card-keyboard";
import { forgetPlan, planDraft, planGone } from "./presentation";
import "./presentation.css";

/**
 * A plan an agent wants a decision on, docked above the message box: what it
 * comes to in a line or two, the plan itself scrolling inside the card, and
 * the four answers. The turn waits for one of them whatever the chat's
 * approval mode is. Cmd/Ctrl+Enter and Escape answer only from inside the
 * card, so neither is taken from the message box.
 */
export function PlanApprovalDock(props: {
  review: T.PendingPlanReview;
  /** How many requests wait in this chat, this one included. */
  queued: number;
}) {
  const app = useApp();
  // One card is one plan: the list these come from may be replaced.
  const review = props.review;
  const connection = app.state.connection?.id ?? "";
  const [draft, setDraft] = planDraft(connection, review.id);
  const [sent, setSent] = createSignal(false);
  const id = createUniqueId();
  let dock!: HTMLElement;
  let revise: HTMLButtonElement | undefined;

  /** The plan went away without an answer from here. */
  const cut = () =>
    !sent() &&
    app.state.connection?.id === connection &&
    !app.state.planReviews.some((item) => item.id === review.id);
  const holdKeyboard = cardKeyboard(() => dock, cut);

  const send = (reply: T.PlanReviewReply) => {
    if (sent()) return;
    setSent(true);
    void app.run(async () => {
      try {
        await app.api("replyPlanReview", review.id, reply);
        forgetPlan(review.id);
      } catch (error) {
        if (!planGone(error)) {
          setSent(false);
          throw error;
        }
        app.notify(t("Already answered"), "blocked");
      }
      await app.refresh();
    });
  };
  const sendFeedback = () => {
    const feedback = draft.feedback.trim();
    if (feedback) send({ action: "revise", feedback });
  };
  const leaveFeedback = () => {
    setDraft("writing", false);
    queueMicrotask(() => revise?.focus({ preventScroll: true }));
  };
  const keydown = (event: KeyboardEvent) => {
    if (event.defaultPrevented || composing(event)) return;
    const chord = event.metaKey || event.ctrlKey;
    if (event.key === "Escape") {
      // Here Escape is the card's: it does not go on to stop the turn.
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      if (draft.writing) leaveFeedback();
      else send({ action: "dismiss" });
    } else if (event.key === "Enter" && chord && !event.altKey && !event.shiftKey) {
      event.preventDefault();
      if (event.repeat) return;
      if (draft.writing) sendFeedback();
      else send({ action: "approve" });
    }
  };
  return (
    <section
      ref={(element) => {
        dock = element;
        holdKeyboard(element);
      }}
      class="prompt-dock plan-review"
      classList={{ folded: draft.folded }}
      tabindex="-1"
      aria-labelledby={`${id}-title`}
      aria-describedby={`${id}-summary`}
      onKeyDown={keydown}
    >
      <header class="prompt-head">
        <Icon name="book" size="sm" />
        <span class="plan-review-kind">{t("Plan")}</span>
        <Show when={props.queued > 1}>
          <span class="prompt-count">{t("{index} of {total}", { index: 1, total: props.queued })}</span>
        </Show>
        <button
          type="button"
          class="icon-button plan-review-fold"
          aria-label={draft.folded ? t("Expand plan") : t("Collapse plan")}
          title={draft.folded ? t("Expand plan") : t("Collapse plan")}
          aria-expanded={!draft.folded}
          aria-controls={`${id}-body`}
          onClick={() => setDraft("folded", !draft.folded)}
        >
          <Icon name="down" size="xs" />
        </button>
      </header>
      <div class="plan-review-lead">
        <h3 id={`${id}-title`} dir="auto">
          {review.title}
        </h3>
        <p id={`${id}-summary`} dir="auto">
          {review.summary}
        </p>
      </div>
      <div
        id={`${id}-body`}
        class="plan-review-body"
        role="group"
        aria-label={t("Plan")}
        tabindex="0"
        hidden={draft.folded}
      >
        <Markdown text={review.body} />
      </div>
      <Show
        when={draft.writing}
        fallback={
          <footer class="prompt-actions">
            <button
              type="button"
              class="ghost plan-review-dismiss"
              disabled={sent()}
              title={`${t("Dismiss")} — ${shortcutText("Esc", app.state.platform)}`}
              onClick={() => send({ action: "dismiss" })}
            >
              {t("Dismiss")}
            </button>
            <button
              ref={revise}
              type="button"
              class="ghost"
              disabled={sent()}
              onClick={() => setDraft("writing", true)}
            >
              {t("Request changes")}
            </button>
            <button
              type="button"
              disabled={sent()}
              title={t("Builds with a clean context that holds only this plan. The chat stays readable here.")}
              onClick={() => send({ action: "approve_clear" })}
            >
              {t("Approve & clear context")}
            </button>
            <button
              type="button"
              class="primary"
              disabled={sent()}
              title={`${t("Approve & build")} — ${shortcutText("Mod+Enter", app.state.platform)}`}
              onClick={() => send({ action: "approve" })}
            >
              {t("Approve & build")}
            </button>
          </footer>
        }
      >
        <form
          class="prompt-actions plan-review-feedback"
          onSubmit={(event) => {
            event.preventDefault();
            sendFeedback();
          }}
        >
          <textarea
            ref={(element) =>
              queueMicrotask(() => {
                // Back in this chat with the box already open, the keyboard
                // stays where the person put it.
                if (dock.contains(document.activeElement) || document.activeElement === document.body)
                  element.focus({ preventScroll: true });
              })
            }
            rows="1"
            dir="auto"
            aria-label={t("What would you change?")}
            placeholder={t("What would you change?")}
            value={draft.feedback}
            disabled={sent()}
            onInput={(event) => setDraft("feedback", event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.shiftKey || event.altKey || composing(event)) return;
              event.preventDefault();
              if (!event.repeat) sendFeedback();
            }}
          />
          <button type="button" class="ghost" disabled={sent()} onClick={leaveFeedback}>
            {t("Cancel")}
          </button>
          <button type="submit" class="primary" disabled={sent() || !draft.feedback.trim()}>
            {t("Send")}
          </button>
        </form>
      </Show>
    </section>
  );
}
