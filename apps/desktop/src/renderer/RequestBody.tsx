import { For, Show } from "solid-js";
import type { WaitingRequest } from "../activity";
import { ApprovalText } from "./ApprovalText";
import { turnsDirection } from "./display-text";
import { t } from "./i18n";
import type { QuickApproval } from "./quick-approval";
import { SpelledOut } from "./SpelledOut";
import { changeRows } from "./transcript";
import "./request-body.css";

/** What a chat waits to hear, in words short enough for a heading. */
export const requestTitle = (item: WaitingRequest, approval: QuickApproval | undefined) =>
  approval
    ? t(approval.title, { engine: approval.engine })
    : item.kind === "plan"
      ? t("A plan waits for your review")
      : t("Needs an answer");

/**
 * A request as it reads outside its chat (the menu bar's panel, Now). An
 * approval shows everything there is to weigh, or says that there is more.
 */
export function RequestBody(props: { item: WaitingRequest; approval: QuickApproval | undefined }) {
  return (
    <div class="request-body">
      <h2>{requestTitle(props.item, props.approval)}</h2>
      <Show when={props.approval} fallback={<p class="request-words" dir="auto">{props.item.prompt}</p>}>
        {(request) => (
          <>
            <Show when={request().subject}>
              <pre class="request-subject">
                <ApprovalText text={request().subject} cut />
              </pre>
            </Show>
            <Show when={request().whole}>
              <For each={request().changes}>
                {(change) => (
                  <div class="request-change">
                    <For each={changeRows(change)}>
                      {(row) => (
                        <div class={"diff-line " + row.kind}>
                          <span class="diff-sign">{row.kind === "add" ? "+" : row.kind === "remove" ? "−" : " "}</span>
                          <code>
                            <SpelledOut text={row.text || " "} shows={turnsDirection} />
                          </code>
                        </div>
                      )}
                    </For>
                  </div>
                )}
              </For>
            </Show>
            <Show when={request().reason}>
              {(reason) => (
                <p class="request-words">
                  <ApprovalText text={reason()} />
                </p>
              )}
            </Show>
            <Show when={!request().whole}>
              <p class="request-note">{t("There is more to this request. Open the chat to see it before you allow it.")}</p>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
