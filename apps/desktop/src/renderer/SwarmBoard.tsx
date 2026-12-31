import { For, Show, createEffect, createMemo, createSignal, createUniqueId, on, onCleanup, onMount, untrack } from "solid-js";
import type * as T from "@haarness/sdk";
import { now } from "./clock";
import { formatDateTime, formatNumber, language, t } from "./i18n";
import { Markdown } from "./Markdown";
import { relativeAge } from "./relative-age";
import { useApp } from "./state";
import {
  COORDINATOR,
  PERSON,
  markMentions,
  mentionAt,
  mentionChoices,
  memberWords,
  shortBranch,
  taskWords,
  tasksInOrder,
  teamCounts,
} from "./swarm-state";
import { composing } from "./text-entry";
import { Icon, ask, type IconName } from "./ui";
import "./swarm-board.css";

/*
 * A team of agents, as the person sees it: one slim row above the message box
 * that says how it stands, and beside the chat the board with who works, what
 * there is to do and what they tell each other. A chat without a team shows
 * neither.
 */

/** Asks the app to show the board, or (a press on the strip) to put it away when it shows. */
const [asked, setAsked] = createSignal({ toggle: false });
export const boardRequested = asked;
export const showBoard = () => setAsked({ toggle: false });
/** Whether the board is on screen, for the strip. */
const [boardShown, setBoardShown] = createSignal(false);

/** What the person was writing, by team: it outlives the panel. */
const drafts = new Map<string, string>();

const taskIcons: Record<T.TeamTaskStatus, IconName> = {
  open: "todo-open",
  in_progress: "running",
  review: "eye",
  done: "todo-done",
  blocked: "blocked",
};

const nameOf = (author: string) =>
  author === PERSON ? t("You") : author === COORDINATOR ? t("Coordinator") : author;

export function SwarmStrip(props: { team: T.TeamSnapshot }) {
  const counts = createMemo(() => teamCounts(props.team));
  const status = () => props.team.team.status;
  const facts = () => {
    const { working, waiting } = counts();
    const said: { tone: string; text: string }[] = [];
    if (status() === "stopped") return [{ tone: "stopped", text: t("Stopped") }];
    if (status() === "paused") said.push({ tone: "waiting", text: t("Paused") });
    if (working) said.push({ tone: "working", text: t("{count} working", { count: formatNumber(working) }) });
    if (waiting) said.push({ tone: "waiting", text: t("{count} waiting", { count: formatNumber(waiting) }) });
    if (!said.length && status() === "completed") said.push({ tone: "done", text: t("Done") });
    return said;
  };
  return (
    <button
      type="button"
      class="swarm-strip"
      data-status={status()}
      aria-label={[t("Team board"), props.team.team.title, ...facts().map((fact) => fact.text)].join(" · ")}
      aria-pressed={boardShown()}
      title={props.team.team.goal || props.team.team.title}
      onClick={() => setAsked({ toggle: true })}
    >
      <Icon name="agents" size="sm" />
      <span class="swarm-title" dir="auto">{props.team.team.title}</span>
      <span class="swarm-facts">
        <For each={facts()}>
          {(fact) => (
            <span class="swarm-fact" data-tone={fact.tone}>
              <span class="swarm-dot" data-status={fact.tone} aria-hidden="true" />
              {fact.text}
            </span>
          )}
        </For>
        <Show when={counts().tasks}>
          <span class="swarm-fact">
            {t("{done}/{total} tasks", { done: formatNumber(counts().done), total: formatNumber(counts().tasks) })}
          </span>
        </Show>
      </span>
      <Icon name="chevron" size="xs" class="swarm-go" />
    </button>
  );
}

export function SwarmBoard(props: { team: T.TeamSnapshot }) {
  const app = useApp();
  onMount(() => setBoardShown(true));
  onCleanup(() => setBoardShown(false));
  const team = () => props.team.team;
  const over = () => team().status === "stopped";
  const counts = createMemo(() => teamCounts(props.team));
  /** Members and tasks keep their row (its focus, a stop under way) as they change. */
  const [stopping, setStopping] = createSignal<string>();

  async function stop(member?: T.TeamMember) {
    if (stopping()) return;
    let cleanWorktrees = false;
    if (!member) {
      const answer = await ask(
        "Stop the whole team?",
        props.team.members.some((item) => item.worktreePath)
          ? [
              {
                name: "clean",
                label: "Also remove worktrees that are no longer needed",
                type: "checkbox",
                note: "One with uncommitted changes or unmerged commits always stays.",
              },
            ]
          : [],
        {
          description: "Everyone stops where they are, and the team cannot be taken up again. Its board and branches stay.",
          submit: "Stop team",
          danger: true,
        },
      );
      if (!answer) return;
      cleanWorktrees = answer.clean === "on";
    }
    setStopping(member?.name ?? COORDINATOR);
    try {
      await app.run(async () => {
        const answer = await app.api<T.TeamStopResponse>("stopTeam", team().id, {
          member: member?.name ?? null,
          cleanWorktrees,
        });
        app.swarm.note("team.updated", { team: answer.team.team });
        for (const item of answer.team.members) app.swarm.note("team.member_updated", { member: item });
        const kept = answer.worktrees?.filter((item) => !item.removed).length ?? 0;
        if (cleanWorktrees && kept) app.notify(t("Worktrees kept because they hold work: {count}", { count: formatNumber(kept) }));
      });
    } finally {
      setStopping(undefined);
    }
  }

  return (
    <section class="swarm-board" aria-label={t("Team board")} data-over={over() || undefined}>
      <header class="swarm-head">
        <div>
          <h2 dir="auto">{team().title}</h2>
          <Show when={team().goal && team().goal !== team().title}>
            <Clamped class="swarm-goal" lines={2} text={team().goal} />
          </Show>
        </div>
        <Show when={!over()} fallback={<span class="swarm-over">{t("Stopped")}</span>}>
          <button type="button" class="ghost swarm-stop-all" disabled={!!stopping()} onClick={() => void stop()}>
            <Icon name="stop" size="xs" filled />
            {t("Stop team")}
          </button>
        </Show>
      </header>
      <div class="swarm-work">
        <h3>
          {t("Members")}
          <span>{formatNumber(props.team.members.length)}</span>
        </h3>
        <ul class="swarm-roster">
          <For each={props.team.members}>
            {(member) => (
              <MemberRow
                member={member}
                here={app.state.selected === member.threadId}
                stopping={stopping() === member.name}
                open={() => app.run(() => app.choose(member.threadId))}
                stop={() => void stop(member)}
              />
            )}
          </For>
        </ul>
        <Show when={props.team.tasks.length}>
          <h3>
            {t("Tasks")}
            <span>{formatNumber(counts().done)}/{formatNumber(counts().tasks)}</span>
          </h3>
          <TaskList tasks={props.team.tasks} />
        </Show>
      </div>
      <Feed team={props.team} />
      <Show when={!over()}>
        <PostBox team={props.team} />
      </Show>
    </section>
  );
}

function MemberRow(props: {
  member: T.TeamMember;
  here: boolean;
  stopping: boolean;
  open: () => void;
  stop: () => void;
}) {
  const leads = () => props.member.name === COORDINATOR;
  const busy = () => props.member.status === "working" || props.member.status === "waiting";
  const word = () => t(memberWords[props.member.status]);
  let row!: HTMLButtonElement;
  return (
    <li class="swarm-member" data-status={props.member.status} data-here={props.here || undefined}>
      <button
        ref={row}
        type="button"
        class="swarm-open"
        aria-current={props.here ? "true" : undefined}
        aria-label={t("Open {name}", { name: nameOf(props.member.name) })}
        aria-description={[word(), leads() ? "" : props.member.role, props.member.branch].filter(Boolean).join(" · ")}
        title={[props.member.agent, props.member.model, props.member.worktreePath].filter(Boolean).join(" · ")}
        onClick={props.open}
      >
        <span class="swarm-dot" data-status={props.member.status} aria-hidden="true" />
        <span class="swarm-name">{nameOf(props.member.name)}</span>
        <span class="swarm-role" dir="auto">{leads() ? "" : props.member.role}</span>
        <Show when={props.member.branch}>
          {(branch) => (
            <span class="swarm-branch" title={branch()}>
              <Icon name="branch" size="xs" />
              <bdi>{shortBranch(branch())}</bdi>
            </span>
          )}
        </Show>
        <span class="swarm-state">{word()}</span>
      </button>
      {/* The coordinator is stopped with its team, or from its own chat. */}
      <Show when={!leads() && busy()}>
        <button
          type="button"
          class="icon-button swarm-stop"
          aria-label={t("Stop {name}", { name: props.member.name })}
          title={t("Stop {name}", { name: props.member.name })}
          disabled={props.stopping}
          onClick={() => {
            // The control goes with the turn it stops; the focus stays in the row.
            row.focus({ preventScroll: true });
            props.stop();
          }}
        >
          <Icon name="stop" size="xs" filled />
        </button>
      </Show>
    </li>
  );
}

/** From this many on, what is done folds away while something is left to do. */
const FOLD_DONE = 4;

function TaskList(props: { tasks: readonly T.TeamTask[] }) {
  const ordered = createMemo(() => tasksInOrder(props.tasks));
  const done = createMemo(() => ordered().filter((task) => task.status === "done").length);
  const folds = () => done() >= FOLD_DONE && done() < ordered().length;
  const [unfolded, setUnfolded] = createSignal(false);
  const shown = createMemo(() =>
    folds() && !unfolded() ? ordered().filter((task) => task.status !== "done") : ordered(),
  );
  return (
    <>
      <ul class="swarm-tasks">
        <For each={shown()}>{(task) => <TaskRow task={task} />}</For>
      </ul>
      <Show when={folds()}>
        <button type="button" class="ghost swarm-fold" aria-expanded={unfolded()} onClick={() => setUnfolded((value) => !value)}>
          {unfolded() ? t("Show less") : t("{count} done", { count: formatNumber(done()) })}
        </button>
      </Show>
    </>
  );
}

function TaskRow(props: { task: T.TeamTask }) {
  const line = () => (
    <>
      <Icon name={taskIcons[props.task.status]} size="sm" />
      <span class="swarm-task-title" dir="auto">{props.task.title}</span>
      <Show when={props.task.owner}>
        {(owner) => <span class="swarm-owner">{nameOf(owner())}</span>}
      </Show>
      <span class="swarm-pill" data-status={props.task.status}>{t(taskWords[props.task.status])}</span>
    </>
  );
  const after = () => props.task.dependsOn?.join(", ") ?? "";
  return (
    <li class="swarm-task" data-status={props.task.status}>
      <Show
        when={props.task.description || after()}
        fallback={<div class="swarm-task-line">{line()}</div>}
      >
        <details>
          <summary class="swarm-task-line">{line()}</summary>
          <Show when={props.task.description}>
            <p dir="auto">{props.task.description}</p>
          </Show>
          <Show when={after()}>
            <p class="swarm-after">{t("After {tasks}", { tasks: after() })}</p>
          </Show>
        </details>
      </Show>
    </li>
  );
}

/** Text cut to a few lines, with the rest a press away. */
function Clamped(props: { class: string; lines: number; text: string }) {
  const [open, setOpen] = createSignal(false);
  const [cut, setCut] = createSignal(false);
  let text!: HTMLParagraphElement;
  onMount(() => {
    const watch = new ResizeObserver(() => {
      if (!open()) setCut(text.scrollHeight > text.clientHeight + 1);
    });
    watch.observe(text);
    onCleanup(() => watch.disconnect());
  });
  return (
    <>
      <p ref={text} class={props.class} dir="auto" style={open() ? undefined : { "-webkit-line-clamp": props.lines }} data-clamped={open() ? undefined : ""}>
        {props.text}
      </p>
      <Show when={cut() || open()}>
        <button type="button" class="swarm-more" aria-expanded={open()} onClick={() => setOpen((value) => !value)}>
          {open() ? t("Show less") : t("Show more")}
        </button>
      </Show>
    </>
  );
}

/** Messages of one author this close together share a heading. */
const TOGETHER_MS = 2 * 60_000;

function Feed(props: { team: T.TeamSnapshot }) {
  const names = createMemo(() => props.team.members.map((member) => member.name), undefined, {
    equals: (a, b) => a.length === b.length && a.every((name, index) => name === b[index]),
  });
  /** The side a message's words start from is its heading's too, whatever the interface's. */
  const direction = () => (language() === "ar" ? "rtl" : "ltr");
  let list!: HTMLDivElement;
  const [following, setFollowing] = createSignal(true);
  /** The sizes the list was last put at its end with: a scroll that comes with others is the layout's, not the person's. */
  let measured = "";
  const measure = () => `${list.scrollHeight}:${list.clientHeight}`;
  const toEnd = () => {
    measured = measure();
    list.scrollTo({ top: list.scrollHeight });
  };
  onMount(() => {
    // Markdown takes its height a moment after it mounts, and the panel is
    // dragged: the newest message stays in view through both.
    const watch = new ResizeObserver(() => (following() ? toEnd() : (measured = measure())));
    watch.observe(list);
    for (const child of list.children) watch.observe(child);
    onCleanup(() => watch.disconnect());
  });
  createEffect(
    on(
      () => props.team.team.id,
      () => setFollowing(true),
    ),
  );
  const continues = (index: number) => {
    const [before, message] = [props.team.messages[index - 1], props.team.messages[index]];
    return (
      !!before &&
      !!message &&
      before.author === message.author &&
      Date.parse(message.createdAt) - Date.parse(before.createdAt) < TOGETHER_MS
    );
  };
  return (
    <div class="swarm-feed-area">
      <h3>{t("Board")}</h3>
      <div
        class="swarm-feed"
        ref={list}
        role="log"
        aria-label={t("Board")}
        tabIndex={0}
        onScroll={() => {
          if (measured === measure()) setFollowing(list.scrollHeight - list.scrollTop - list.clientHeight < 24);
        }}
      >
        <div>
          <Show when={props.team.earlierMessages}>
            <p class="swarm-quiet">{t("Earlier messages are not shown.")}</p>
          </Show>
          <For each={props.team.messages} fallback={<p class="swarm-quiet">{t("Nothing on the board yet")}</p>}>
            {(message, index) => (
              <article class="swarm-message" dir="auto" data-author={message.author} data-continues={continues(index()) || undefined}>
                <Show when={!continues(index())}>
                  <header>
                    <bdi>{nameOf(message.author)}</bdi>
                    <time dir={direction()} dateTime={message.createdAt} title={formatDateTime(message.createdAt)}>
                      {relativeAge(message.createdAt, now(), language(), t("now"))}
                    </time>
                  </header>
                </Show>
                <LongText text={markMentions(message.body, names())} />
              </article>
            )}
          </For>
        </div>
      </div>
      <Show when={!following()}>
        <button
          type="button"
          class="swarm-latest"
          aria-label={t("Jump to latest")}
          title={t("Jump to latest")}
          onClick={() => {
            setFollowing(true);
            toEnd();
          }}
        >
          <Icon name="jump" size="sm" />
        </button>
      </Show>
    </div>
  );
}

/** The height a message takes before the rest of it folds away. */
const LONG = 220;

function LongText(props: { text: string }) {
  const [open, setOpen] = createSignal(false);
  const [long, setLong] = createSignal(false);
  let body!: HTMLDivElement;
  onMount(() => {
    const watch = new ResizeObserver(() => setLong(body.scrollHeight > LONG + 40));
    watch.observe(body.firstElementChild ?? body);
    onCleanup(() => watch.disconnect());
  });
  return (
    <>
      <div ref={body} class="swarm-text" data-folded={long() && !open() ? "" : undefined} style={long() && !open() ? { "max-height": LONG + "px" } : undefined}>
        <div>
          <Markdown text={props.text} />
        </div>
      </div>
      <Show when={long()}>
        <button type="button" class="swarm-more" aria-expanded={open()} onClick={() => setOpen((value) => !value)}>
          {open() ? t("Show less") : t("Show more")}
        </button>
      </Show>
    </>
  );
}

/** One line to the board; `@` offers the members. */
function PostBox(props: { team: T.TeamSnapshot }) {
  const app = useApp();
  const id = createUniqueId();
  const team = () => props.team.team.id;
  const [text, setText] = createSignal(untrack(() => drafts.get(team()) ?? ""));
  const [caret, setCaret] = createSignal(0);
  const [sending, setSending] = createSignal(false);
  const [away, setAway] = createSignal(true);
  const [picked, setPicked] = createSignal(0);
  let box!: HTMLInputElement;
  createEffect(on(team, (id) => setText(drafts.get(id) ?? ""), { defer: true }));
  const write = (value: string) => {
    setText(value);
    drafts.set(team(), value);
  };
  const mention = createMemo(() => (away() ? undefined : mentionAt(text(), caret())));
  const choices = createMemo(() => {
    const at = mention();
    return at ? mentionChoices(props.team, at.typed) : [];
  });
  createEffect(on(() => mention()?.typed, () => setPicked(0)));
  const read = () => setCaret(box.selectionStart ?? box.value.length);
  function take(name: string) {
    const mentioned = mention();
    if (!mentioned) return;
    const { start, typed } = mentioned;
    const end = start + typed.length + 1;
    const rest = text().slice(end);
    const next = `${text().slice(0, start)}@${name}${rest.startsWith(" ") ? "" : " "}${rest}`;
    write(next);
    box.value = next;
    const at = start + name.length + 2;
    box.setSelectionRange(at, at);
    setCaret(at);
    box.focus();
  }
  async function post() {
    const body = text().trim();
    if (!body || sending()) return;
    const to = team();
    setSending(true);
    try {
      await app.run(async () => {
        const message = await app.api<T.TeamMessage>("postTeamMessage", to, { body });
        app.swarm.note("team.message_posted", { message });
        if (drafts.get(to)?.trim() === body) drafts.delete(to);
        if (team() === to && text().trim() === body) setText("");
      });
    } finally {
      setSending(false);
    }
  }
  return (
    <form
      class="swarm-post"
      onSubmit={(event) => {
        event.preventDefault();
        void post();
      }}
    >
      <Show when={choices().length}>
        <ul class="popover swarm-mentions" id={id} role="listbox" aria-label={t("Members")}>
          <For each={choices()}>
            {(member, index) => (
              <li
                id={`${id}-${index()}`}
                role="option"
                aria-selected={picked() === index()}
                onPointerDown={(event) => {
                  event.preventDefault();
                  take(member.name);
                }}
                onPointerMove={() => setPicked(index())}
              >
                <span class="swarm-dot" data-status={member.status} aria-hidden="true" />
                <span class="swarm-name">@{member.name}</span>
                <span class="swarm-role" dir="auto">{member.name === COORDINATOR ? "" : member.role}</span>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <input
        ref={box}
        type="text"
        dir={text() ? "auto" : undefined}
        value={text()}
        aria-label={t("Post to the board, or @mention a teammate…")}
        placeholder={t("Post to the board, or @mention a teammate…")}
        autocomplete="off"
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={!!choices().length}
        aria-controls={choices().length ? id : undefined}
        aria-activedescendant={choices().length ? `${id}-${picked()}` : undefined}
        onInput={(event) => {
          write(event.currentTarget.value);
          setAway(false);
          read();
        }}
        onClick={read}
        onKeyUp={(event) => ["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key) && read()}
        onBlur={() => setAway(true)}
        onKeyDown={(event) => {
          if (composing(event) || !choices().length) return;
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            const step = event.key === "ArrowDown" ? 1 : choices().length - 1;
            setPicked((index) => (index + step) % choices().length);
          } else if (event.key === "Enter" || event.key === "Tab") take(choices()[picked()].name);
          else if (event.key === "Escape") setAway(true);
          else return;
          event.preventDefault();
          event.stopPropagation();
        }}
      />
      <button type="submit" class="icon-button" aria-label={t("Send")} title={t("Send")} disabled={!text().trim() || sending()}>
        <Icon name="send" size="sm" />
      </button>
    </form>
  );
}
