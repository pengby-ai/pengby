import { For, Show, createEffect, createMemo, createSignal, createUniqueId, onCleanup, onMount, type JSX } from "solid-js";
import { Portal } from "solid-js/web";
import type * as T from "@haarness/sdk";
import { now } from "./clock";
import { FormDialog } from "./FormDialog";
import { language, t } from "./i18n";
import { Kept } from "./keyed-rows";
import { floatingBox, onNativeArea } from "./native-area";
import { ranFor } from "./shell-commands";
import { useApp } from "./state";
import { Icon, type IconName } from "./ui";
import { goalOpen, goalParts, goalProgress, goalText, goalTime, intervalText, loopRuns, loopWait, parseInterval, runOpen } from "./work-state";
import "./work-strip.css";

/*
 * What a chat is up to beyond the reply at hand, in one slim row above the
 * message box: the goal it works towards, a message it repeats, the workflows
 * it runs. Nothing shows without one. Each opens a card with the rest.
 */

/** Forms asked for from elsewhere: the command palette. */
const [asked, setAsked] = createSignal<"goal" | "loop">();
export const askForGoal = () => setAsked("goal");
export const askForLoop = () => setAsked("loop");

export function WorkStrip(props: {
  chat: T.Thread;
  /** The turn running now, if one is. */
  turn: T.Turn | undefined;
  items: readonly T.Item[];
  /** Sends a message as the person's own, after the turn running now. */
  submit: (text: string) => Promise<unknown>;
}) {
  const app = useApp();
  // Empty once the project is left, which has no work of its own.
  const connection = () => app.state.connection?.id ?? "";
  const goal = createMemo(() => {
    const value = app.work.goal(connection(), props.chat.id);
    return goalOpen(value) ? value : undefined;
  });
  const loop = () => app.work.loop(connection(), props.chat.id);
  const paused = () => app.work.pausedLoop(connection(), props.chat.id);
  const repeat = () => loop() ?? paused();
  const runs = createMemo(() => app.work.runs(props.chat.id).filter(runOpen));
  const [open, setOpen] = createSignal<"goal" | "loop">();
  const [form, setForm] = createSignal<"goal" | "loop">();
  createEffect(() => {
    const wanted = asked();
    if (!wanted) return;
    setAsked(undefined);
    setOpen(undefined);
    setForm(wanted);
  });
  createEffect(() => {
    if ((open() === "goal" && !goal()) || (open() === "loop" && !repeat())) setOpen(undefined);
  });
  const since = () => (props.turn ? Date.parse(props.turn.createdAt) : undefined);
  const spent = (goal: T.GoalState) => ranFor(goalTime(goal, since(), now()), language());
  const wait = () => {
    const ends = props.turn ? undefined : props.items.at(-1)?.createdAt;
    const running = loop();
    return running && ends ? loopWait(running, Date.parse(ends), now()) : undefined;
  };
  return (
    <>
      <Show when={goal() || repeat() || runs().length}>
        <div class="work-strip" role="group" aria-label={t("Ongoing work")}>
          <Kept when={goal()}>
            {(goal) => {
              const progress = () => goalProgress(goal());
              const trouble = () => goalTrouble(goal());
              return (
                <WorkPill
                  name="goal"
                  open={open() === "goal"}
                  onToggle={(value) => setOpen(value ? "goal" : undefined)}
                  title={goalParts(goal()).objective}
                  tone={trouble() ? "held" : props.turn ? "working" : undefined}
                  mark={
                    <Show when={progress().total} fallback={<Icon name="goal" size="sm" />}>
                      <Ring part={progress().met / progress().total} />
                    </Show>
                  }
                  card={(close) => (
                    <GoalCard
                      goal={goal()}
                      spent={spent(goal())}
                      onEdit={() => {
                        close();
                        setForm("goal");
                      }}
                      onAction={(action) => goalAction(action)}
                    />
                  )}
                  label={t("Goal")}
                >
                  <span class="work-name">{t("Goal")}</span>
                  <span class="work-facts">
                    {[
                      trouble(),
                      progress().total ? t("{met}/{total} criteria", progress()) : "",
                      spent(goal()),
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                  <span class="work-words" dir="auto">{goalParts(goal()).objective}</span>
                </WorkPill>
              );
            }}
          </Kept>
          <Kept when={repeat()}>
            {(repeat) => (
              <WorkPill
                name="loop"
                open={open() === "loop"}
                onToggle={(value) => setOpen(value ? "loop" : undefined)}
                title={repeat().prompt}
                tone={paused() ? "held" : undefined}
                mark={<Icon name="repeat" size="sm" />}
                card={(close) => (
                  <LoopCard
                    loop={repeat()}
                    until={loop()?.expiresAt}
                    wait={wait()}
                    onEdit={() => {
                      close();
                      setForm("loop");
                    }}
                    onPause={() => app.run(() => app.work.pauseLoop(connection(), props.chat.id))}
                    onResume={() => app.run(() => startLoop(repeat()))}
                    onStop={() => app.run(() => app.work.stopLoop(connection(), props.chat.id))}
                  />
                )}
                label={t("Repeating message")}
              >
                <span class="work-name">
                  {t("Every {interval}", { interval: intervalText(repeat().intervalSeconds, language()) })}
                </span>
                <span class="work-facts">
                  {paused() ? t("Paused") : timesSent(loopRuns(props.items, repeat()))}
                </span>
              </WorkPill>
            )}
          </Kept>
          <Show when={runs().length}>
            <button
              type="button"
              class="work-pill"
              data-work="workflow"
              data-tone={runs().some((run) => run.status === "running") ? "working" : "held"}
              aria-label={t("Open workflow runs")}
              title={t("Open workflow runs")}
              onClick={() => app.set("workflows", { run: runs()[0].id })}
            >
              <Icon name="workflow" size="sm" />
              <span class="work-name" dir="auto">
                {runs().length > 1 ? t("{count} workflows", { count: runs().length }) : runs()[0].workflowName}
              </span>
              <Show when={runs().length === 1}>
                <span class="work-facts" dir="auto">
                  {runs()[0].status === "paused" ? t("Paused") : runs()[0].phase}
                </span>
              </Show>
            </button>
          </Show>
        </div>
      </Show>
      <Show when={form() === "goal"}>
        <GoalForm goal={goal()} working={!!props.turn} save={saveGoal} close={() => setForm(undefined)} />
      </Show>
      <Show when={form() === "loop"}>
        <LoopForm loop={repeat()} save={startLoop} close={() => setForm(undefined)} />
      </Show>
    </>
  );

  async function goalAction(action: "pause" | "resume" | "clear") {
    await app.run(async () => {
      const [on, chat] = [connection(), props.chat.id];
      const answer = await app.api<T.GoalActionResponse>("setGoal", chat, { action });
      app.work.setGoal(on, chat, action === "clear" ? undefined : answer.state);
      // The server goes on with a goal at the end of a turn: with none
      // running, a message starts one.
      if (action === "resume" && !props.turn) await props.submit(t("Carry on with the goal."));
    });
  }
  async function saveGoal(objective: string, criteria: string[], tokenBudget: number | undefined) {
    const [on, chat] = [connection(), props.chat.id];
    const words = goalText(objective, criteria, t("Met when:"));
    const answer = await app.api<T.GoalActionResponse>("setGoal", chat, { action: "set", goal: words, tokenBudget });
    app.work.setGoal(on, chat, answer.state);
    await props.submit(words);
  }
  async function startLoop(next: { prompt: string; intervalSeconds: number }) {
    await app.work.startLoop(connection(), props.chat.id, {
      prompt: next.prompt,
      intervalSeconds: next.intervalSeconds,
    });
    // The first one goes now; the server sends the others once a turn ends.
    if (!props.turn) await props.submit(next.prompt);
  }
}

export const timesSent = (count: number) => (count === 1 ? t("Sent once") : t("Sent {count} times", { count }));

/** Why a goal does not go on, in a word or two; empty while it does. */
export function goalTrouble(goal: T.GoalState) {
  if (goal.status === "paused") return t("Paused");
  if (goal.status === "blocked") return t("Blocked");
  if (goal.status === "budget_limited") return t("Token budget used up");
  if (goal.status === "usage_limited") return t("Usage limit reached");
  return goal.awaitingUserInput ? t("Waiting for your answer") : "";
}

/** How much of a whole is done, as a small ring. */
function Ring(props: { part: number }) {
  const round = 2 * Math.PI * 5.25;
  return (
    <svg class="work-ring" width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
      <circle cx="7" cy="7" r="5.25" />
      <circle
        cx="7"
        cy="7"
        r="5.25"
        class="work-ring-done"
        stroke-dasharray={`${round * Math.min(1, props.part)} ${round}`}
        transform="rotate(-90 7 7)"
      />
    </svg>
  );
}

function WorkPill(props: {
  name: string;
  label: string;
  title: string;
  tone?: "working" | "held";
  open: boolean;
  onToggle: (open: boolean) => void;
  mark: JSX.Element;
  card: (close: () => void) => JSX.Element;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  let button!: HTMLButtonElement;
  return (
    <>
      <button
        ref={button}
        type="button"
        class="work-pill"
        data-work={props.name}
        data-tone={props.tone}
        title={props.title}
        aria-haspopup="dialog"
        aria-expanded={props.open}
        aria-controls={props.open ? id : undefined}
        onClick={() => props.onToggle(!props.open)}
      >
        {props.mark}
        {props.children}
        <Icon name="down" size="xs" class="work-more" />
      </button>
      <Show when={props.open}>
        <WorkCard id={id} label={props.label} anchor={button} close={() => props.onToggle(false)}>
          {props.card(() => props.onToggle(false))}
        </WorkCard>
      </Show>
    </>
  );
}

/** A card above its pill, closed by Escape or a press elsewhere. */
function WorkCard(props: { id: string; label: string; anchor: HTMLElement; close: () => void; children: JSX.Element }) {
  const [place, setPlace] = createSignal({ left: 0, bottom: 0, width: 380, room: 400 });
  let card!: HTMLDivElement;
  let giveBack = true;
  onMount(() => {
    const position = () => {
      const anchor = props.anchor.getBoundingClientRect();
      const box = floatingBox(anchor, 380, 260);
      setPlace({ left: box.left, width: box.width, bottom: window.innerHeight - anchor.top + 6, room: anchor.top - 60 });
    };
    const away = (event: Event) => {
      const target = event.target as Node;
      if (card.contains(target) || props.anchor.contains(target)) return;
      giveBack = false;
      props.close();
    };
    position();
    card.focus({ preventScroll: true });
    // The pill moves when the box below it grows by a line.
    const watch = new ResizeObserver(position);
    if (props.anchor.offsetParent) watch.observe(props.anchor.offsetParent);
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    window.addEventListener("resize", position);
    onCleanup(onNativeArea(position));
    onCleanup(() => {
      watch.disconnect();
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
      window.removeEventListener("resize", position);
      if (giveBack && props.anchor.isConnected) props.anchor.focus({ preventScroll: true });
    });
  });
  return (
    <Portal>
      <div
        ref={card}
        id={props.id}
        class="popover work-card"
        role="dialog"
        aria-label={props.label}
        tabIndex={-1}
        style={{
          left: place().left + "px",
          bottom: place().bottom + "px",
          width: place().width + "px",
          "max-height": Math.max(160, place().room) + "px",
        }}
        onKeyDown={(event) => {
          if (event.key !== "Escape") return;
          event.preventDefault();
          event.stopPropagation();
          props.close();
        }}
      >
        {props.children}
      </div>
    </Portal>
  );
}

function GoalCard(props: {
  goal: T.GoalState;
  spent: string;
  onEdit: () => void;
  onAction: (action: "pause" | "resume" | "clear") => Promise<unknown>;
}) {
  const [busy, setBusy] = createSignal(false);
  const act = async (action: "pause" | "resume" | "clear") => {
    if (busy()) return;
    setBusy(true);
    await props.onAction(action).finally(() => setBusy(false));
  };
  const short = (value: number) =>
    new Intl.NumberFormat(language(), { notation: "compact", maximumFractionDigits: 1 }).format(value);
  const reason = () =>
    props.goal.status === "blocked"
      ? props.goal.lastBlockerReason ?? props.goal.lastReason
      : props.goal.status === "paused"
        ? props.goal.pausedReason
        : undefined;
  const facts = () => [
    goalTrouble(props.goal) || t("In progress"),
    props.spent,
    props.goal.tokenBudget
      ? t("{used} of {budget} tokens", { used: short(props.goal.tokensUsed ?? 0), budget: short(props.goal.tokenBudget) })
      : t("{used} tokens", { used: short(props.goal.tokensUsed ?? 0) }),
  ];
  const running = () => props.goal.status === "active";
  return (
    <>
      <div class="work-card-body">
        <p class="work-objective" dir="auto">{goalParts(props.goal).objective}</p>
        <p class="work-card-facts">{facts().join(" · ")}</p>
        <Show when={reason()}>
          <p class="work-reason" dir="auto">{reason()}</p>
        </Show>
        <Show
          when={props.goal.criteria?.length}
          fallback={<p class="work-card-facts">{t("The agent first asks you to approve what must hold for the goal to be met.")}</p>}
        >
          <ul class="work-criteria" aria-label={t("Met when")}>
            <For each={props.goal.criteria}>
              {(item) => (
                <li data-met={item.satisfied ? "" : undefined}>
                  <Icon name={item.satisfied ? "todo-done" : "todo-open"} size="sm" />
                  <span>
                    <span class="sr-only">{item.satisfied ? t("Met:") : t("Not met yet:")} </span>
                    <span dir="auto">{item.text}</span>
                    <Show when={item.evidence}>
                      <small dir="auto">{item.evidence}</small>
                    </Show>
                  </span>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </div>
      <footer class="work-actions">
        <CardButton icon="edit" label={t("Edit goal")} disabled={busy()} onClick={props.onEdit} />
        <CardButton
          icon={running() ? "pause" : "start"}
          label={running() ? t("Pause") : t("Resume")}
          disabled={busy()}
          onClick={() => void act(running() ? "pause" : "resume")}
        />
        <CardButton icon="stop" label={t("Stop goal")} class="work-stop" disabled={busy()} onClick={() => void act("clear")} />
      </footer>
    </>
  );
}

function LoopCard(props: {
  loop: { prompt: string; intervalSeconds: number };
  until: string | undefined;
  wait: number | undefined;
  onEdit: () => void;
  onPause: () => Promise<unknown>;
  onResume: () => Promise<unknown>;
  onStop: () => Promise<unknown>;
}) {
  const [busy, setBusy] = createSignal(false);
  const act = async (action: () => Promise<unknown>) => {
    if (busy()) return;
    setBusy(true);
    await action().finally(() => setBusy(false));
  };
  const facts = () =>
    props.until
      ? [
          props.wait ? t("Sends again in {time}", { time: ranFor(props.wait, language()) }) : t("Next once this turn has ended"),
          t("Ends {date}", {
            date: new Intl.DateTimeFormat(language(), { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(new Date(props.until)),
          }),
        ]
      : [t("Paused")];
  return (
    <>
      <div class="work-card-body">
        <p class="work-objective" dir="auto">{props.loop.prompt}</p>
        <p class="work-card-facts">
          {[t("Every {interval}", { interval: intervalText(props.loop.intervalSeconds, language()) }), ...facts()].join(" · ")}
        </p>
      </div>
      <footer class="work-actions">
        <CardButton icon="edit" label={t("Edit")} disabled={busy()} onClick={props.onEdit} />
        <CardButton
          icon={props.until ? "pause" : "start"}
          label={props.until ? t("Pause") : t("Resume")}
          disabled={busy()}
          onClick={() => void act(props.until ? props.onPause : props.onResume)}
        />
        <CardButton icon="stop" label={t("Stop repeating")} class="work-stop" disabled={busy()} onClick={() => void act(props.onStop)} />
      </footer>
    </>
  );
}

const CardButton = (props: { icon: IconName; label: string; class?: string; disabled?: boolean; onClick: () => void }) => (
  <button type="button" class={props.class} disabled={props.disabled} onClick={() => props.onClick()}>
    <Icon name={props.icon} size="sm" />
    {props.label}
  </button>
);

function GoalForm(props: {
  goal: T.GoalState | undefined;
  working: boolean;
  save: (objective: string, criteria: string[], tokenBudget: number | undefined) => Promise<unknown>;
  close: () => void;
}) {
  const parts = props.goal ? goalParts(props.goal) : { objective: "", criteria: [] };
  const [objective, setObjective] = createSignal(parts.objective);
  const [criteria, setCriteria] = createSignal(parts.criteria.join("\n"));
  const [budget, setBudget] = createSignal(props.goal?.tokenBudget ? String(props.goal.tokenBudget) : "");
  return (
    <FormDialog
      title={props.goal ? t("Edit goal") : t("Set a goal")}
      description={
        props.goal
          ? t("Saving starts the goal over with these words: what was met is checked again.")
          : t("The agent keeps going, turn after turn, until it is met. First it asks you to approve what must hold.")
      }
      submit={props.goal ? t("Save and start over") : t("Start")}
      pendingLabel={t("Starting…")}
      submitDisabled={!objective().trim() || (!!budget().trim() && !(Number(budget()) > 0))}
      save={() =>
        props.save(objective(), criteria().split("\n"), budget().trim() ? Math.round(Number(budget())) : undefined)
      }
      close={props.close}
    >
      {() => (
        <>
          <label class="field">
            <span>{t("Objective")}</span>
            <textarea rows={3} dir="auto" value={objective()} onInput={(event) => setObjective(event.currentTarget.value)} />
          </label>
          <label class="field">
            <span>{t("Met when, one per line (optional)")}</span>
            <textarea rows={4} dir="auto" value={criteria()} onInput={(event) => setCriteria(event.currentTarget.value)} />
          </label>
          <label class="field">
            <span>{t("Token budget (optional)")}</span>
            <input type="number" min="1" step="1" value={budget()} onInput={(event) => setBudget(event.currentTarget.value)} />
          </label>
          <Show when={props.working}>
            <p class="muted work-form-note">{t("It starts once the reply being written is done.")}</p>
          </Show>
        </>
      )}
    </FormDialog>
  );
}

function LoopForm(props: {
  loop: { prompt: string; intervalSeconds: number } | undefined;
  save: (loop: { prompt: string; intervalSeconds: number }) => Promise<unknown>;
  close: () => void;
}) {
  const written = (seconds: number) =>
    seconds % 3600 === 0 ? `${seconds / 3600}h` : seconds % 60 === 0 ? `${seconds / 60}m` : `${seconds}s`;
  const [prompt, setPrompt] = createSignal(props.loop?.prompt ?? "");
  const [interval, setInterval] = createSignal(props.loop ? written(props.loop.intervalSeconds) : "5m");
  return (
    <FormDialog
      title={t("Repeat a message")}
      description={t("Sent now, then again each time the chat has been idle for this long. It ends by itself after 7 days.")}
      submit={t("Start")}
      pendingLabel={t("Starting…")}
      submitDisabled={!prompt().trim() || !parseInterval(interval())}
      save={async () => {
        const intervalSeconds = parseInterval(interval());
        if (intervalSeconds) await props.save({ prompt: prompt().trim(), intervalSeconds });
      }}
      close={props.close}
    >
      {() => (
        <>
          <label class="field">
            <span>{t("Message")}</span>
            <textarea rows={3} dir="auto" value={prompt()} onInput={(event) => setPrompt(event.currentTarget.value)} />
          </label>
          <label class="field">
            <span>{t("Every (30s to 24h)")}</span>
            <input value={interval()} dir="ltr" spellcheck={false} onInput={(event) => setInterval(event.currentTarget.value)} />
          </label>
        </>
      )}
    </FormDialog>
  );
}
