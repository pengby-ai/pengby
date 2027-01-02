import { t } from "./i18n";
import { ProviderLabel } from "./ProviderIcon";
import { modelName } from "../model-names";
import { formatNumber, language } from "./i18n";
import { focusComposerWhenShown } from "./composer-focus";
import { ENGINE_CHOICE, engineId } from "./engines";
import { agentEngineId } from "./agent-engines";
import { EngineMark } from "./EngineMark";
import { ranFor } from "./shell-commands";
import { toolActivity } from "./transcript";
import { Shimmer } from "./Shimmer";
import { Show, createMemo, createSignal, onCleanup } from "solid-js";
import { commandsOffered } from "./background-work";
import type { Turn } from "@haarness/sdk";
import { useApp } from "./state";
import { Icon } from "./ui";
import {
  agentTaskActiveTurn,
  agentTaskError,
  agentTaskStatus,
  engineRun,
  type AgentTask as Task,
} from "./agent-tasks";

export function AgentTask(props: { task: Task }) {
  const app = useApp();
  let openButton!: HTMLButtonElement;
  const stopping = () => app.stopping(childId());
  const childId = () => props.task.link?.child_thread_id;
  const child = () =>
    app.state.threads.find((thread) => thread.id === childId());
  const progress = () => app.state.tasks?.[props.task.key];
  const args = () => {
    const value = props.task.call?.arguments;
    return value && typeof value === "object" && !Array.isArray(value)
      ? value
      : {};
  };
  const text = (value: unknown) =>
    typeof value === "string" ? value.trim() : "";
  const error = () => agentTaskError(props.task);
  const title = () =>
    text(args().description) ||
    child()?.title ||
    text(args().prompt) ||
    t("Agent task");
  const asked = () => text(args().agent) || text(args().subagent_type);
  const agent = () => {
    const id = child()?.agent || asked();
    return (
      app.state.agents.find((agent) => agent.id === id)?.name || id || t("Agent")
    );
  };
  /** The external engine doing the task; undefined for Pengby's own agents. */
  const engine = createMemo(() => {
    const chat = child();
    // An agent's file may name an engine it did not have when an old task ran.
    const known = chat
      ? engineId(chat)
      : props.task.result || props.task.link
        ? ""
        : agentEngineId(app.state.agents.find((item) => item.id === asked()));
    const run = engineRun(props.task, progress(), known);
    if (!run || run.name !== run.id) return run;
    // Until the engine reports, its call only has what it was asked for by.
    const listed = app.engines().find((item) => item.id === run.id || item.aliases?.includes(run.id));
    return listed ? { ...run, name: listed.name } : run;
  });
  const turn = () =>
    app.state.turns.find((turn) => turn.threadId === childId());
  const model = () => {
    const id = child()?.model || turn()?.model;
    const run = engine();
    if (run?.model) return run.model;
    if (run)
      return id === ENGINE_CHOICE
        ? ""
        : (app.engines().find((item) => item.id === run.id)?.models?.find((item) => item.id === id)?.name ?? id);
    const provider = child()?.provider || turn()?.provider;
    return modelName(provider, id, app.state.providers);
  };
  const status = createMemo(() => {
    const base = agentTaskStatus(props.task, progress());
    if (["completed", "failed", "stopped"].includes(base)) return base;
    if (app.state.permissions.some((item) => item.threadId === childId()))
      return "approval";
    if ([...app.state.questions, ...app.state.elicitations, ...app.state.planReviews].some((item) => item.threadId === childId()))
      return "question";
    return base;
  });
  const label = () =>
    ({
      completed: t("Completed"),
      stopped: t("Stopped"),
      failed: t("Failed"),
      approval: t("Needs approval"),
      question: t("Needs an answer"),
      starting: t("Starting…"),
      background: t("Working in background"),
      running: t("Working"),
    })[status()];
  const working = () =>
    ["starting", "running", "background"].includes(status());
  const active = createMemo(() =>
    agentTaskActiveTurn(props.task, progress(), app.state.turns),
  );
  const stop = async () => {
    const target = active();
    if (!target || stopping()) return;
    // Keep focus in the row when the stop control disappears on completion.
    openButton.focus({ preventScroll: true });
    await app.stopChat(target.threadId, async () => {
      const current = await app.api<Turn | null>(
        "activeTurn",
        target.threadId,
      );
      if (
        current?.id === target.id &&
        ["running", "queued"].includes(current.status)
      )
        await app.api("interruptThreadTree", target.threadId);
      await app.refresh();
    });
  };
  // A foreground subagent its parent waits for can go on in the background,
  // so the reply carries on (servers with background-commands.v1).
  const offered = commandsOffered();
  const [moving, setMoving] = createSignal(false);
  // A subagent waits for the agent tasks it starts: in its chat they stay.
  const inSubagent = () =>
    !!app.state.threads.find((thread) => thread.id === props.task.item.threadId)
      ?.isSubagent;
  const movable = () =>
    !engine() && offered() && status() === "running" && !!active() && !!childId() && !inSubagent();
  const move = async () => {
    if (!movable() || moving()) return;
    setMoving(true);
    try {
      await app.api("promoteBackgroundTasks", props.task.item.threadId, {
        childThreadId: childId(),
      });
    } finally {
      setMoving(false);
    }
  };
  /** The width the row keeps free for Send to background beside Stop. */
  const [room, setRoom] = createSignal(0);
  const measure = (element: HTMLElement) => {
    const observer = new ResizeObserver(() => setRoom(element.offsetWidth));
    observer.observe(element);
    onCleanup(() => {
      observer.disconnect();
      setRoom(0);
    });
  };
  // An engine's finished task can go on as a chat of its own there.
  const [promoting, setPromoting] = createSignal(false);
  const continuable = () => {
    const chat = child();
    return (
      !!engine() &&
      !!chat?.isSubagent &&
      ["completed", "failed", "stopped"].includes(status()) &&
      app.capabilitiesForThread(chat).promoteToThread
    );
  };
  const promote = async () => {
    const id = childId();
    if (!id || promoting()) return;
    const connection = app.state.connection?.id;
    const from = document.activeElement;
    setPromoting(true);
    try {
      await app.api("promoteThread", id, {});
      if (app.state.connection?.id !== connection) return;
      await app.refresh();
      if (app.state.connection?.id !== connection) return;
      await app.choose(id);
      focusComposerWhenShown(from);
    } finally {
      setPromoting(false);
    }
  };
  const detail = () => {
    const run = engine();
    if (run && !working())
      return [
        run.steps ? (run.steps === 1 ? t("1 step") : t("{count} steps", { count: formatNumber(run.steps) })) : "",
        run.durationMs ? ranFor(run.durationMs, language()) : "",
      ]
        .filter(Boolean)
        .join(" · ");
    if (run?.step) return run.step;
    if (!working()) return "";
    const name = progress()?.lastTool;
    return name ? toolActivity(name) : "";
  };
  return (
    <div class="agent-task-row">
      <button
        ref={openButton}
        type="button"
        class="agent-task"
        data-status={status()}
        data-child-id={childId()}
        disabled={!childId()}
        aria-label={`${childId() ? t("Open agent task") : t("Agent task")}: ${title()}`}
        aria-description={label()}
        onClick={() => {
          const id = childId();
          if (id) void app.run(() => app.choose(id));
        }}
      >
        <span class="agent-task-mark" title={label()} aria-hidden="true">
          <Icon
            name={
              status() === "approval"
                ? "alert"
                : status() === "question"
                  ? "question"
                  : "agents"
            }
            size="md"
          />
        </span>
        <span class="agent-task-body">
          <span class="agent-task-title" title={title()}>
            {/* One moving line at a time: an engine says what it is doing. */}
            <Shimmer active={working() && !engine()?.step}>{title()}</Shimmer>
          </span>
          <Show when={props.task.result?.is_error}>
            <span class="agent-task-error" title={error()}>
              {error()}
            </span>
          </Show>
          <span class="agent-task-meta">
            <Show when={engine()} fallback={<span class="agent-task-agent">{agent()}</span>}>
              {(run) => (
                <>
                  <Show when={run().agent}>
                    <bdi class="agent-task-name">{run().agent}</bdi>
                  </Show>
                  <span class="agent-task-engine">
                    <EngineMark name={run().name} size="sm" />
                    {run().name}
                  </span>
                </>
              )}
            </Show>
            <Show when={model()}>
              <span class="agent-task-model">
                <Show when={!engine()} fallback={model()}>
                  <ProviderLabel
                    provider={child()?.provider || turn()?.provider}
                    size="xs"
                  >
                    {model()}
                  </ProviderLabel>
                </Show>
              </span>
            </Show>
            <Show when={engine()?.effort}>
              {(effort) => <bdi class="agent-task-model">{effort()}</bdi>}
            </Show>
            <Show when={detail()}>
              <span class="agent-task-detail" title={engine() && working() ? detail() : undefined}>
                <Shimmer active={working() && !!engine()?.step}>{detail()}</Shimmer>
              </span>
            </Show>
          </span>
        </span>
        <Show when={room()}>
          <span
            class="agent-task-room"
            style={{ width: `calc(${room()}px + var(--s1) - var(--s3))` }}
            aria-hidden="true"
          />
        </Show>
        <span class="agent-task-status" title={label()} aria-hidden="true">
          <Show when={status() === "completed"}>
            <Icon name="check" size="xs" />
          </Show>
          <Show when={status() === "failed"}>
            <Icon name="error" size="xs" />
          </Show>
          <Show when={status() === "stopped"}>
            <Icon name="stop" size="xs" />
          </Show>
        </span>
        <Icon name="chevron" size="xs" class="agent-task-chevron" />
      </button>
      <Show when={movable()}>
        <button
          ref={measure}
          type="button"
          class="agent-task-send"
          aria-label={`${t("Send to background")}: ${title()}`}
          disabled={moving()}
          onClick={() => void app.run(move)}
        >
          {t("Send to background")}
        </button>
      </Show>
      <Show when={continuable()}>
        <button
          ref={measure}
          type="button"
          class="agent-task-send"
          aria-label={`${t("Continue in {engine}", { engine: engine()?.name ?? "" })}: ${title()}`}
          title={t("Makes this task a chat of its own")}
          disabled={promoting()}
          onClick={() => void app.run(promote)}
        >
          {t("Continue in {engine}", { engine: engine()?.name ?? "" })}
        </button>
      </Show>
      <Show when={active()}>
        <button
          type="button"
          class="icon-button agent-task-stop"
          aria-label={`${stopping() ? t("Stopping agent task") : t("Stop agent task")}: ${title()}`}
          title={stopping() ? t("Stopping…") : t("Stop agent")}
          disabled={stopping()}
          onClick={() => void app.run(stop)}
        >
          <Icon name="stop" size="xs" />
        </button>
      </Show>
    </div>
  );
}
