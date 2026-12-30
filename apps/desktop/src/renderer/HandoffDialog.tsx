import type { HandoffMode, HandoffThreadResponse } from "@haarness/sdk";
import { createMemo, Show } from "solid-js";
import { focusComposerWhenShown } from "./composer-focus";
import { ENGINE_CHOICE, engineRef } from "./engines";
import { FormDialog } from "./FormDialog";
import { t } from "./i18n";
import { useApp } from "./state";

/** Moves a chat to another engine, or starts a copy of it there. Another
 * engine cannot take a session over, so this says what it does get. */
export function HandoffDialog() {
  const app = useApp();
  return (
    <Show when={app.state.handoff} keyed>
      {(request) => {
        const engine = createMemo(() => app.engines().find((item) => item.id === request.engine));
        const name = () => (request.engine ? (engine()?.name ?? request.engine) : "Pengby");
        const working = () => app.state.turns.some((turn) => turn.threadId === request.thread);
        // Through the tools Pengby shares with it, unless they are turned off.
        const reads = () => !!engine()?.hostMcp && !!engine()?.capabilities?.hostMcpBridge;
        const hand = async (mode: HandoffMode) => {
          const connection = app.state.connection?.id;
          const target = engine();
          if (request.engine && !target) throw Error(t("This engine is no longer available."));
          const { thread } = await app.api<HandoffThreadResponse>("handoffThread", request.thread, {
            mode,
            targetEngine: target ? engineRef(target) : { type: "native" },
            ...(request.provider ? { targetProvider: request.provider } : {}),
            ...(request.model && request.model !== ENGINE_CHOICE ? { targetModel: request.model } : {}),
            ...(request.agent ? { targetAgent: request.agent } : {}),
          });
          if (app.state.connection?.id !== connection) return;
          await app.refresh();
          // The person may have opened another chat meanwhile.
          if (mode === "fork" && app.state.connection?.id === connection && app.state.selected === request.thread)
            await app.choose(thread.id, "chat", { tab: "keep" });
        };
        return (
          <FormDialog
            class="handoff-dialog"
            title={t("Switch to {engine}", { engine: name() })}
            submit={t("Hand off this chat")}
            pendingLabel={t("Handing off…")}
            submitDisabled={working()}
            save={() => hand("in_place")}
            extra={{
              label: t("Fork into {engine}", { engine: name() }),
              pendingLabel: t("Forking…"),
              save: () => hand("fork"),
            }}
            close={() => {
              app.set("handoff", null);
              // The picker this came from is gone by now.
              focusComposerWhenShown(null);
            }}
          >
            {() => (
              <>
                <p class="handoff-about">
                  <Show
                    when={request.engine}
                    fallback={t("Goes on with Pengby's own agent, which reads the messages of this chat itself.")}
                  >
                    {t("Starts a new {engine} session with a summary of recent messages.", { engine: name() })}{" "}
                    {reads()
                      ? t("Earlier messages stay readable through Pengby's transcript tool.")
                      : t("It cannot look up earlier messages, since Pengby's tools are not shared with it.")}
                  </Show>
                </p>
                <Show when={request.agent}>
                  {(agent) => (
                    <p class="handoff-about">{t('The chat goes on with your agent "{agent}".', { agent: agent() })}</p>
                  )}
                </Show>
                <p class="muted handoff-about">{t("A fork leaves this chat as it is.")}</p>
                <Show when={working()}>
                  <p class="handoff-wait" role="status">
                    {t("Wait for the reply to end, or stop it, first.")}
                  </p>
                </Show>
              </>
            )}
          </FormDialog>
        );
      }}
    </Show>
  );
}
