import { Match, Show, Switch, createEffect, createMemo, createSignal, on } from "solid-js";
import type * as T from "@haarness/sdk";
import { t } from "./i18n";
import { focusComposerWhenShown } from "./composer-focus";
import { EngineMark } from "./EngineMark";
import { engineId } from "./engines";
import { ProviderLabel } from "./ProviderIcon";
import { useApp } from "./state";
import {
  delegatedRun,
  subagentState,
  subagentWho,
  subagentWords,
  whoLine,
  type SubagentWho,
} from "./subagent-view";
import { Icon } from "./ui";
import "./subagent-view.css";

/** Makes an engine's finished task a chat of its own, and opens it. */
export async function continueAsChat(app: ReturnType<typeof useApp>, id: string) {
  const connection = app.state.connection?.id;
  const from = document.activeElement;
  await app.api("promoteThread", id, {});
  if (app.state.connection?.id !== connection) return;
  await app.refresh();
  if (app.state.connection?.id !== connection) return;
  await app.choose(id);
  focusComposerWhenShown(from);
}

/** The open subagent's chat: who works in it and how the work stands. */
export function createSubagent(chat: () => T.Thread | undefined, active: () => T.Turn | undefined) {
  const app = useApp();
  const { state } = app;
  const connection = () => state.connection?.id ?? "";
  const progress = () =>
    Object.values(state.tasks ?? {}).findLast((task) => task?.childThreadId === chat()?.id);
  // The effort an engine was given, and the agent it works as, are in the
  // delegation's own words. Its live reports carry them too; where none came
  // (after a reload), the parent's transcript is read once.
  const [told, setTold] = createSignal<{ key: string; items: T.Item[] }>();
  const parent = createMemo(() => {
    const thread = chat();
    return engineId(thread) && !progress()?.engineId ? (thread?.parentId ?? "") : "";
  });
  const askedOf = () => `${connection()}:${parent()}`;
  createEffect(
    on(askedOf, (key) => {
      if (!parent() || told()?.key === key) return;
      app
        .api<T.Item[]>("listItems", parent())
        .then((items) => key === askedOf() && setTold({ key, items }))
        .catch(() => {});
    }),
  );
  const run = createMemo(() => {
    const thread = chat();
    const read = told();
    return thread && delegatedRun(thread, read && read.key === askedOf() ? read.items : [], progress());
  });
  const who = createMemo(() => {
    const thread = chat();
    return thread && subagentWho(thread, run(), state);
  });
  // A finished turn leaves the list of those at work, so how it ended is asked.
  const [last, setLast] = createSignal<T.Turn>();
  const ended = createMemo(() =>
    chat() && !active() ? (state.items.findLast((item) => item.turnId)?.turnId ?? "") : "",
  );
  createEffect(
    on([connection, ended], ([, turn]) => {
      if (!turn || last()?.id === turn) return;
      app
        .api<T.Turn>("getTurn", turn)
        .then((value) => turn === ended() && setLast(value))
        .catch(() => {});
    }),
  );
  const waits = (list: { threadId: string }[]) => list.some((item) => item.threadId === chat()?.id);
  const member = () => app.swarm.of(chat()?.id ?? "")?.members.find((item) => item.threadId === chat()?.id);
  const now = createMemo(() =>
    subagentState({
      working: !!active(),
      approval: waits(state.permissions),
      question: waits([...state.questions, ...state.elicitations, ...state.planReviews]),
      last: last()?.id === ended() ? last()?.status : undefined,
      member: member()?.status,
    }),
  );
  const promotable = () => {
    const thread = chat();
    return !!thread?.isSubagent && !active() && !!engineId(thread) && app.capabilitiesForThread(thread).promoteToThread;
  };
  return { id: () => chat()?.id ?? "", who, now, step: () => run()?.step ?? "", promotable };
}
type Subagent = ReturnType<typeof createSubagent>;

/** Who does the work, in one quiet line. It is told, not offered: nothing here
 * opens or reacts to the pointer. */
export function SubagentIdentity(props: { who: SubagentWho }) {
  return (
    <span class="subagent-identity" title={whoLine(props.who)}>
      <Show when={props.who.agent}>
        <bdi class="subagent-name">{props.who.agent}</bdi>
      </Show>
      <Show when={props.who.engine}>
        {(engine) => (
          <span class="subagent-engine">
            <EngineMark name={engine()} size="sm" />
            <bdi class="subagent-name">{engine()}</bdi>
          </span>
        )}
      </Show>
      <Show when={props.who.model}>
        {(model) => (
          <span class="subagent-model">
            <Show when={props.who.provider} fallback={<bdi>{model()}</bdi>}>
              {(provider) => (
                <ProviderLabel provider={provider()} size="xs">
                  {model()}
                </ProviderLabel>
              )}
            </Show>
          </span>
        )}
      </Show>
      <Show when={props.who.effort}>
        {(effort) => (
          <span class="subagent-effort">
            <bdi>{effort()}</bdi>
          </span>
        )}
      </Show>
    </span>
  );
}

/** What stands where the message box would, in a subagent's chat that takes no
 * message: who works or worked there, how it stands, and the one thing left to
 * do about it. */
export function SubagentBar(props: { subagent: Subagent; stopping: boolean; working: boolean; onStop: () => void }) {
  const app = useApp();
  const [promoting, setPromoting] = createSignal(false);
  const engine = () => props.subagent.who()?.engine ?? "";
  const promote = async () => {
    if (promoting()) return;
    setPromoting(true);
    try {
      await continueAsChat(app, props.subagent.id());
    } finally {
      setPromoting(false);
    }
  };
  return (
    <div class="subagent-bar" role="group" aria-label={t("Subagent")} data-state={props.subagent.now()}>
      <span class="subagent-glyph" aria-hidden="true">
        <Switch>
          <Match when={props.subagent.now() === "running"}>
            <span class="subagent-pulse" />
          </Match>
          <Match when={props.subagent.now() === "approval"}>
            <Icon name="alert" size="sm" />
          </Match>
          <Match when={props.subagent.now() === "question"}>
            <Icon name="question" size="sm" />
          </Match>
          <Match when={props.subagent.now() === "completed"}>
            <Icon name="check" size="sm" />
          </Match>
          <Match when={props.subagent.now() === "failed"}>
            <Icon name="error" size="sm" />
          </Match>
          <Match when={props.subagent.now() === "stopped"}>
            <Icon name="stop" size="xs" filled />
          </Match>
        </Switch>
      </span>
      <Show when={props.subagent.who()}>{(who) => <SubagentIdentity who={who()} />}</Show>
      <Show when={props.subagent.now()}>
        {(now) => <span class="subagent-state">{t(subagentWords[now()])}</span>}
      </Show>
      <Show when={props.subagent.now() === "running" && props.subagent.step()}>
        {(step) => (
          <span class="subagent-step" title={step()}>
            <bdi>{step()}</bdi>
          </span>
        )}
      </Show>
      <Show when={props.working}>
        <button
          type="button"
          class="subagent-action"
          title={props.stopping ? t("Stopping…") : t("Stop agent")}
          disabled={props.stopping}
          onClick={() => props.onStop()}
        >
          <Icon name="stop" size="xs" filled />
          {t("Stop")}
        </button>
      </Show>
      <Show when={!props.working && props.subagent.promotable()}>
        <button
          type="button"
          class="subagent-action subagent-continue"
          title={t("Makes this task a chat of its own")}
          disabled={promoting()}
          onClick={() => void app.run(promote)}
        >
          <span>{t("Continue in {engine}", { engine: engine() })}</span>
        </button>
      </Show>
    </div>
  );
}
