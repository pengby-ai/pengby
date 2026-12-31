import { For, Match, Show, Switch, createEffect, createMemo, createResource, createSignal, on, onCleanup, onMount } from "solid-js";
import type * as T from "@haarness/sdk";
import type { Connection } from "../shared";
import { RUNS_READ } from "./chat-work";
import { now } from "./clock";
import { errorText } from "./error-text";
import { drawFigure, isDrawing, type Drawing } from "./figure-draw";
import { figureTheme } from "./figure-theme";
import { drawingElement } from "./figure-view";
import { openFigure } from "./FigureViewer";
import { language, t } from "./i18n";
import { Select } from "./Select";
import { elapsed, ranFor } from "./shell-commands";
import { useApp } from "./state";
import { Button, Empty, ErrorNotice, Icon, ago, confirm, dismissOnBackdrop, stringify } from "./ui";
import { runOpen, startArguments, workflowDiagram, workflowStages } from "./work-state";
import "./workflow-runs.css";

/*
 * The project's workflow runs: on the left every run, the latest first, on
 * the right one of them as it goes, drawn step by step, or the form that
 * starts another.
 */
export function WorkflowRuns(props: { connection: Connection; run?: string; start?: string; close: () => void }) {
  const app = useApp();
  const connection = props.connection;
  let dialog!: HTMLDialogElement;
  const runs = createMemo(() => app.work.runs());
  const [chosen, setChosen] = createSignal(props.run ?? "");
  const [starting, setStarting] = createSignal(props.start !== undefined);
  const [failure, setFailure] = createSignal<unknown>();
  const [reading, setReading] = createSignal(true);
  const [found] = createResource(() => app.api<T.WorkflowListResponse>("workflows"));
  const run = createMemo(() => runs().find((item) => item.id === chosen()) ?? (chosen() ? undefined : runs()[0]));
  onMount(() => {
    dialog.showModal();
    dialog.querySelector<HTMLElement>("[data-first]")?.focus();
    void app
      .api<T.WorkflowRun[]>("listWorkflowRuns", { limit: RUNS_READ })
      .then((list) => {
        for (const item of list) if (!app.work.state.runs[item.id]) app.work.setRun(item);
      })
      .catch(setFailure)
      .finally(() => setReading(false));
  });
  // Another project's runs are not this window's.
  createEffect(on(() => app.state.connection?.id, (id) => id !== connection.id && close(), { defer: true }));
  const close = () => {
    if (dialog.open) dialog.close();
    props.close();
  };
  const act = async (work: () => Promise<unknown>) => {
    setFailure(undefined);
    try {
      await work();
    } catch (error) {
      setFailure(error);
    }
  };
  const change = (method: "pauseWorkflowRun" | "resumeWorkflowRun" | "cancelWorkflowRun", id: string) =>
    act(async () => app.work.setRun(await app.api<T.WorkflowRun>(method, id)));
  const remove = (item: T.WorkflowRun) =>
    act(async () => {
      const agreed = await confirm("Delete workflow run?", "Remove this run from history.", { submit: "Delete", danger: true });
      if (!agreed) return;
      await app.api("deleteWorkflowRun", item.id);
      app.work.dropRun(item.id);
      setChosen("");
    });
  return (
    <dialog
      ref={dialog}
      class="dialog workflow-dialog"
      aria-label={t("Workflows")}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      {...dismissOnBackdrop(close)}
    >
      <aside class="workflow-list">
        <header>
          <h2>{t("Workflows")}</h2>
        </header>
        <button
          type="button"
          class="workflow-new"
          classList={{ selected: starting() }}
          data-first=""
          onClick={() => setStarting(true)}
        >
          <Icon name="start" size="sm" />
          {t("Run workflow")}
        </button>
        <nav aria-label={t("Run history")}>
          <For each={runs()} fallback={<p class="muted workflow-none">{reading() ? t("Loading…") : t("Nothing has run yet.")}</p>}>
            {(item) => (
              <button
                type="button"
                class="workflow-row"
                classList={{ selected: !starting() && run()?.id === item.id }}
                aria-current={!starting() && run()?.id === item.id ? "true" : undefined}
                onClick={() => {
                  setStarting(false);
                  setChosen(item.id);
                }}
              >
                <RunMark status={item.status} />
                <span class="workflow-row-name" dir="auto">{item.workflowName}</span>
                <small>{ago(item.time.created)}</small>
              </button>
            )}
          </For>
        </nav>
      </aside>
      <section class="workflow-detail">
        <Button class="workflow-close" icon="close" label={t("Close dialog")} onClick={close} />
        <Show when={failure()}>
          <ErrorNotice error={errorText(failure())} />
        </Show>
        <Switch
          fallback={
            <Show when={!reading()}>
              <Empty
                title="Nothing has run yet."
                detail="Workflows are scripts in .pengby/workflows that orchestrate several agents deterministically."
              />
            </Show>
          }
        >
          <Match when={starting()}>
            <StartForm
              workflows={found()?.workflows}
              invalid={found()?.invalid ?? []}
              first={props.start}
              start={async (definition, args) => {
                await act(async () => {
                  const chat = app.state.selected;
                  const made = await app.api<T.WorkflowRun>("startWorkflow", {
                    name: definition.invocation,
                    ...(args === undefined ? {} : { args }),
                    ...(chat ? { threadId: chat } : {}),
                  });
                  app.work.setRun(made);
                  setChosen(made.id);
                  setStarting(false);
                });
              }}
            />
          </Match>
          <Match when={run()}>
            {(item) => (
              <RunDetail
                run={item()}
                onChange={(method) => change(method, item().id)}
                onDelete={() => remove(item())}
                onOpen={(thread) => {
                  close();
                  void app.run(() => app.choose(thread));
                }}
              />
            )}
          </Match>
        </Switch>
      </section>
    </dialog>
  );
}

function RunMark(props: { status: T.WorkflowRunStatus | "waiting" }) {
  return (
    <span class="workflow-mark" data-status={props.status} aria-hidden="true">
      <Show when={props.status === "running"}>
        <span class="spinner" />
      </Show>
      <Show when={props.status !== "running"}>
        <Icon
          size="sm"
          name={
            props.status === "completed"
              ? "todo-done"
              : props.status === "failed"
                ? "error"
                : props.status === "paused"
                  ? "pause"
                  : props.status === "waiting"
                    ? "todo-open"
                    : "todo-cancelled"
          }
        />
      </Show>
    </span>
  );
}

function RunDetail(props: {
  run: T.WorkflowRun;
  onChange: (method: "pauseWorkflowRun" | "resumeWorkflowRun" | "cancelWorkflowRun") => Promise<unknown>;
  onDelete: () => Promise<unknown>;
  onOpen: (thread: string) => void;
}) {
  const app = useApp();
  const [busy, setBusy] = createSignal(false);
  const act = async (work: () => Promise<unknown>) => {
    if (busy()) return;
    setBusy(true);
    await work().finally(() => setBusy(false));
  };
  const stages = createMemo(() => workflowStages(props.run));
  const lasted = () => {
    const { started, created, completed, updated } = props.run.time;
    const ms = elapsed(started ?? created, props.run.status === "running" ? now() : completed ?? updated);
    return ms === undefined ? "" : ranFor(ms, language());
  };
  const agentTime = (agent: T.WorkflowRunAgent) => {
    const ms = agent.status === "running" ? undefined : elapsed(agent.startedAt, agent.completedAt ?? undefined);
    return agent.completedAt && ms !== undefined ? ranFor(ms, language()) : "";
  };
  const source = createMemo(() => {
    const theme = figureTheme();
    return workflowDiagram(
      stages(),
      {
        agents: (count) => t("{count} more agents", { count }),
        time: agentTime,
        loose: t("Agents"),
      },
      {
        done: theme.green,
        running: theme.accent,
        failed: theme.danger,
        quiet: theme.line,
        ground: theme.raised,
        text: theme.text,
        muted: theme.muted,
      },
    );
  });
  const [drawing, setDrawing] = createSignal<{ of: string; made: Drawing }>();
  let latest = 0;
  createEffect(() => {
    if (!stages().length) return void setDrawing(undefined);
    const turn = ++latest;
    const [of, text, theme] = [props.run.id, source(), figureTheme()];
    // The last picture stays until the next one is drawn.
    void drawFigure("diagram", text, 0, theme).then((made) => {
      if (turn === latest && isDrawing(made)) setDrawing({ of, made });
    });
  });
  onCleanup(() => latest++);
  const shown = () => {
    const last = drawing();
    return last?.of === props.run.id ? last.made : undefined;
  };
  const picture = createMemo(() => {
    const made = shown();
    if (!made) return undefined;
    const svg = drawingElement(made.svg);
    svg?.setAttribute("width", String(made.width));
    svg?.removeAttribute("height");
    return svg;
  });
  let graph!: HTMLButtonElement;
  const time = (value: string) =>
    new Intl.DateTimeFormat(language(), { hour: "numeric", minute: "2-digit", second: "2-digit" }).format(new Date(value));
  const open = () => runOpen(props.run);
  return (
    <>
      <header class="workflow-head">
        <h2 dir="auto">{props.run.workflowName}</h2>
        <p class="muted">
          <span class={"badge " + props.run.status}>{t(props.run.status)}</span>
          <span>{[lasted(), props.run.phase].filter(Boolean).join(" · ")}</span>
        </p>
        <Show when={props.run.definition.meta.description}>
          <p class="muted" dir="auto">{props.run.definition.meta.description}</p>
        </Show>
      </header>
      <div class="workflow-actions">
        <Show when={props.run.status === "running"}>
          <button type="button" disabled={busy()} onClick={() => void act(() => props.onChange("pauseWorkflowRun"))}>
            <Icon name="pause" size="sm" />
            {t("Pause")}
          </button>
        </Show>
        <Show when={props.run.status === "paused" || props.run.status === "interrupted"}>
          <button
            type="button"
            disabled={busy()}
            title={t("Runs it again from the beginning, as it was written then")}
            onClick={() => void act(() => props.onChange("resumeWorkflowRun"))}
          >
            <Icon name="start" size="sm" />
            {t("Resume from the start")}
          </button>
        </Show>
        <Show when={open()}>
          <button type="button" disabled={busy()} onClick={() => void act(() => props.onChange("cancelWorkflowRun"))}>
            <Icon name="stop" size="sm" />
            {t("Cancel run")}
          </button>
        </Show>
        <Show when={!open()}>
          <button type="button" disabled={busy()} onClick={() => void act(props.onDelete)}>
            <Icon name="trash" size="sm" />
            {t("Delete")}
          </button>
        </Show>
        <Show when={props.run.definition.launchThreadId && props.run.definition.launchThreadId !== app.state.selected}>
          <button
            type="button"
            onClick={() => {
              const chat = props.run.definition.launchThreadId;
              if (chat) props.onOpen(chat);
            }}
          >
            <Icon name="chat" size="sm" />
            {t("Open the chat that started it")}
          </button>
        </Show>
      </div>
      <div class="workflow-body">
        <Show when={props.run.error}>
          <p class="workflow-error" role="alert" dir="auto">{props.run.error}</p>
        </Show>
        <Show when={picture()}>
          <button
            ref={graph}
            type="button"
            class="workflow-graph"
            aria-label={t("Steps of {name}, enlarge", { name: props.run.workflowName })}
            title={t("Enlarge")}
            onClick={() => {
              const drawing = shown();
              if (drawing) openFigure({ kind: "diagram", source: source(), drawing, opener: graph });
            }}
          >
            {picture()}
          </button>
        </Show>
        <Show when={props.run.agents?.length}>
          <h3>{t("Agents")}</h3>
          <ul class="workflow-agents">
            <For each={props.run.agents}>
              {(agent) => (
                <li>
                  <RunMark status={agent.status} />
                  <span class="workflow-agent-name" dir="auto">{agent.label || agent.agent || t("Agent")}</span>
                  <small class="muted">
                    {[agent.phase, agent.model, agentTime(agent)].filter(Boolean).join(" · ")}
                  </small>
                  <Show when={agent.threadId}>
                    {(chat) => <Button icon="external" size="sm" label={t("Open conversation")} onClick={() => props.onOpen(chat())} />}
                  </Show>
                  <Show when={agent.error}>
                    <p class="workflow-agent-error" dir="auto">{agent.error}</p>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <Show when={props.run.logs?.length}>
          <h3>{t("Log")}</h3>
          <ol class="workflow-log">
            <For each={props.run.logs}>
              {(entry) => (
                <li data-source={entry.source ?? undefined}>
                  <time datetime={entry.time}>{time(entry.time)}</time>
                  <span dir="auto">{entry.message}</span>
                </li>
              )}
            </For>
          </ol>
        </Show>
        <Show when={props.run.status === "completed" && props.run.result !== undefined && props.run.result !== null}>
          <h3>{t("Result")}</h3>
          <pre class="workflow-result" dir="auto">{stringify(props.run.result)}</pre>
        </Show>
      </div>
    </>
  );
}

function StartForm(props: {
  workflows: T.WorkflowDefinition[] | undefined;
  invalid: T.WorkflowListResponse["invalid"];
  first?: string;
  start: (definition: T.WorkflowDefinition, args: Record<string, unknown> | undefined) => Promise<unknown>;
}) {
  const [name, setName] = createSignal(props.first ?? "");
  const [values, setValues] = createSignal<Record<string, string | boolean>>({});
  const [busy, setBusy] = createSignal(false);
  const definition = createMemo(
    () => props.workflows?.find((item) => item.invocation === name()) ?? props.workflows?.[0],
  );
  // Each workflow's form opens on its own defaults.
  createEffect(
    on(definition, (item) =>
      setValues(
        Object.fromEntries(
          Object.entries(item?.meta.arguments ?? {}).map(([key, argument]) => [
            key,
            argument.type === "boolean"
              ? argument.default === true
              : argument.default === undefined || argument.default === null
                ? ""
                : String(argument.default),
          ]),
        ),
      ),
    ),
  );
  const write = (key: string, value: string | boolean) => setValues((now) => ({ ...now, [key]: value }));
  const wrong = () =>
    Object.entries(definition()?.meta.arguments ?? {}).some(
      ([key, argument]) => argument.type === "number" && !Number.isFinite(Number(values()[key] || 0)),
    );
  return (
    <form
      class="workflow-start"
      onSubmit={(event) => {
        event.preventDefault();
        const item = definition();
        if (!item || busy() || wrong()) return;
        setBusy(true);
        void props.start(item, startArguments(item, values())).finally(() => setBusy(false));
      }}
    >
      <header class="workflow-head">
        <h2>{t("Run workflow")}</h2>
      </header>
      <div class="workflow-body">
        <Show when={props.workflows} fallback={<p class="muted">{t("Loading…")}</p>}>
          <Show
            when={props.workflows?.length}
            fallback={
              <p class="muted">
                {t("No workflows in this project yet.")}{" "}
                {t("Workflows are scripts in .pengby/workflows that orchestrate several agents deterministically.")}
              </p>
            }
          >
            <div class="field">
              <span>{t("Workflow")}</span>
              <Select
                aria-label={t("Workflow")}
                value={definition()?.invocation}
                searchable={(props.workflows?.length ?? 0) > 8}
                options={(props.workflows ?? []).map((item) => ({ value: item.invocation, label: item.invocation }))}
                onChange={setName}
              />
            </div>
            <Show when={definition()?.meta.description || definition()?.meta.whenToUse}>
              {(words) => <p class="muted workflow-about" dir="auto">{words()}</p>}
            </Show>
            <Show when={definition()?.meta.phases?.length}>
              <ol class="workflow-phases">
                <For each={definition()?.meta.phases}>{(phase) => <li dir="auto">{phase.title}</li>}</For>
              </ol>
            </Show>
            <For
              each={Object.entries(definition()?.meta.arguments ?? {})}
              fallback={
                <label class="field">
                  <span>{t("What to work on (optional)")}</span>
                  <textarea
                    rows={3}
                    dir="auto"
                    value={String(values().input ?? "")}
                    onInput={(event) => write("input", event.currentTarget.value)}
                  />
                </label>
              }
            >
              {([key, argument]) => (
                <Show
                  when={argument.type === "boolean"}
                  fallback={
                    <label class="field">
                      <span dir="auto">{argument.description || key}</span>
                      <input
                        name={key}
                        type={argument.type === "number" ? "number" : "text"}
                        step="any"
                        dir="auto"
                        value={String(values()[key] ?? "")}
                        onInput={(event) => write(key, event.currentTarget.value)}
                      />
                    </label>
                  }
                >
                  <label class="field field-check">
                    <input
                      type="checkbox"
                      name={key}
                      checked={values()[key] === true}
                      onChange={(event) => write(key, event.currentTarget.checked)}
                    />
                    <span dir="auto">{argument.description || key}</span>
                  </label>
                </Show>
              )}
            </For>
            <button type="submit" class="primary" disabled={busy() || wrong()}>
              {busy() ? t("Starting…") : t("Start")}
            </button>
          </Show>
        </Show>
        <For each={props.invalid}>
          {(item) => (
            <p class="workflow-error" dir="auto">
              {t("{path} could not be read: {reason}", { path: item.path, reason: item.error })}
            </p>
          )}
        </For>
      </div>
    </form>
  );
}
