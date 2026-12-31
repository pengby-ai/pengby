import { createEffect, createMemo, createSignal, For, onCleanup, Show, type JSX } from "solid-js";
import type { FinishedChat, WaitingRequest, WorkingChat } from "../activity";
import { needsAttention } from "../now";
import { chatTitle } from "./chat-title";
import { errorLine, formatNumber, language, t } from "./i18n";
import { now } from "./clock";
import { nowFeed } from "./now-feed";
import { quickApproval } from "./quick-approval";
import { relativeAge } from "./relative-age";
import { RequestBody } from "./RequestBody";
import { elapsed, ranFor } from "./shell-commands";
import { useApp } from "./state";
import { Button, Icon } from "./ui";
import "./now-feed.css";

/** The sidebar's way to Now, with how many chats wait for the person. */
export function NowEntry() {
  const app = useApp();
  const count = () => needsAttention(nowFeed());
  return (
    <button
      class="nav-row now-entry"
      aria-label={t("Now")}
      aria-description={count() ? t(count() === 1 ? "1 chat needs you" : "{count} chats need you", { count: formatNumber(count()) }) : undefined}
      aria-current={app.state.panel === "now" ? "page" : undefined}
      onClick={() => app.set("panel", app.state.panel === "now" ? "chat" : "now")}
    >
      <Icon name="inbox" size="md" />
      {t("Now")}
      <Show when={count()}>
        <span class="now-count" aria-hidden="true">{count() > 99 ? "99+" : formatNumber(count())}</span>
      </Show>
    </button>
  );
}

/**
 * Now: every connected project's chats that wait for the person, work, or
 * finished while they were elsewhere, on this computer and on others. It
 * lists; the chat itself is one click away.
 */
export function NowFeed() {
  const app = useApp();
  const view = nowFeed;
  const [second, setSecond] = createSignal(Date.now());
  // The clock of running work, only while some runs.
  createEffect(() => {
    if (!view().working.length) return;
    setSecond(Date.now());
    const timer = setInterval(() => setSecond(Date.now()), 1000);
    onCleanup(() => clearInterval(timer));
  });
  const open = (connection: string, thread: string) => void app.run(() => app.openChat({ connection, thread }));
  const empty = () => !view().waiting.length && !view().working.length && !view().finished.length;
  return (
    <section class="now-feed" aria-label={t("Now")}>
      <div class="now-column">
        <header>
          <h1>{t("Now")}</h1>
        </header>
        <Show when={empty()}>
          <div class="now-empty" role="status">
            <Icon name="todo-done" size="xl" />
            <p>{t("All caught up")}</p>
            <small>{t("Chats that need you, work or finish show up here, from every open project.")}</small>
          </div>
        </Show>
        <Show when={view().waiting.length}>
          <Group title={t("Waiting on you")} count={view().waiting.length}>
            <Keyed items={view().waiting} by={(item) => item.connection + "\n" + item.id}>
              {(item) => <RequestCard item={item()} open={open} />}
            </Keyed>
          </Group>
        </Show>
        <Show when={view().working.length}>
          <Group title={t("Working now")} count={view().working.length}>
            <div class="now-rows">
              <Keyed items={view().working} by={(chat) => chat.connection + "\n" + (chat.thread || chat.title)}>
                {(chat) => <WorkingRow chat={chat()} time={second()} open={open} />}
              </Keyed>
            </div>
          </Group>
        </Show>
        <Show when={view().finished.length}>
          <Group
            title={t("Recently finished")}
            count={view().finished.length}
            action={
              <Show when={view().finished.length > 1}>
                <button
                  type="button"
                  class="now-quiet"
                  onClick={() => void app.run(async () => { for (const chat of view().finished) await app.markRead(chat.key); })}
                >
                  {t("Mark all read")}
                </button>
              </Show>
            }
          >
            <div class="now-rows">
              <Keyed items={view().finished} by={(chat) => chat.key}>
                {(chat) => <FinishedRow chat={chat()} open={open} />}
              </Keyed>
            </div>
          </Group>
        </Show>
      </div>
    </section>
  );
}

/** Rows by their key, so one keeps its place, the keyboard and what it says
 * while others come and go. */
function Keyed<T>(props: { items: T[]; by: (item: T) => string; children: (item: () => T) => JSX.Element }) {
  const found = createMemo(() => new Map(props.items.map((item) => [props.by(item), item])));
  const keys = createMemo(() => [...found().keys()], [] as string[], {
    equals: (a, b) => a.length === b.length && a.every((key, index) => key === b[index]),
  });
  return <For each={keys()}>{(key) => <Show when={found().get(key)}>{(item) => props.children(item as () => T)}</Show>}</For>;
}

function Group(props: { title: string; count: number; action?: JSX.Element; children: JSX.Element }) {
  return (
    <section class="now-group" aria-label={props.title}>
      <div class="now-heading">
        <h2>{props.title}</h2>
        <span aria-hidden="true">{formatNumber(props.count)}</span>
        {props.action}
      </div>
      {props.children}
    </section>
  );
}

type Open = (connection: string, thread: string) => void;

function RequestCard(props: { item: WaitingRequest; open: Open }) {
  const [sent, setSent] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const approval = createMemo(() => (props.item.permission ? quickApproval(props.item.permission) : undefined));
  async function answer(allow: boolean) {
    if (sent()) return;
    setSent(true);
    setProblem("");
    try {
      await window.haarness.nowAnswer(props.item.connection, props.item.id, allow);
    } catch (error) {
      setSent(false);
      setProblem(errorLine(error));
    }
  }
  const open = () => props.open(props.item.connection, props.item.thread);
  return (
    <article class="now-card" aria-label={chatTitle(props.item.title)}>
      <p class="now-where">
        <button type="button" class="now-title" onClick={open}>{chatTitle(props.item.title)}</button>
        <small>{props.item.project}</small>
        <time>{relativeAge(props.item.createdAt, now(), language(), t("now"))}</time>
      </p>
      <RequestBody item={props.item} approval={approval()} />
      <Show when={problem()}>
        <p class="error" role="alert">{problem()}</p>
      </Show>
      <footer>
        <Show
          when={approval()}
          fallback={
            <button type="button" class="primary" onClick={open}>
              {props.item.kind === "plan" ? t("Look at the plan") : t("Reply")}
            </button>
          }
        >
          {(request) => (
            <>
              <button type="button" class="now-quiet" onClick={open}>{t("Open chat")}</button>
              <button type="button" disabled={sent()} onClick={() => void answer(false)}>{t("Deny")}</button>
              <Show when={request().whole}>
                <button type="button" class="primary" disabled={sent()} onClick={() => void answer(true)}>{t("Allow once")}</button>
              </Show>
            </>
          )}
        </Show>
      </footer>
    </article>
  );
}

function WorkingRow(props: { chat: WorkingChat; time: number; open: Open }) {
  const ran = () => {
    const ms = elapsed(props.chat.startedAt, props.time);
    return ms === undefined ? "" : ranFor(ms, language());
  };
  return (
    <button
      type="button"
      class="now-row"
      disabled={!props.chat.thread}
      onClick={() => props.open(props.chat.connection, props.chat.thread)}
    >
      <span class="spinner now-mark" aria-hidden="true" />
      <span class="now-title">{chatTitle(props.chat.title)}</span>
      <small>{props.chat.project}</small>
      <time>{ran()}</time>
    </button>
  );
}

function FinishedRow(props: { chat: FinishedChat; open: Open }) {
  const app = useApp();
  const title = () => chatTitle(props.chat.title ?? "");
  return (
    <div class="now-row-shell">
      <button
        type="button"
        class="now-row"
        aria-description={props.chat.failed ? t("Failed") : t("Completed")}
        onClick={() => props.open(props.chat.connection, props.chat.thread)}
      >
        <Icon name={props.chat.failed ? "error" : "todo-done"} size="sm" class={"now-mark " + (props.chat.failed ? "failed" : "done")} />
        <span class="now-title">{title()}</span>
        <small>{props.chat.project}</small>
        <time>{relativeAge(props.chat.at, now(), language(), t("now"))}</time>
      </button>
      <Button icon="check" size="sm" label={t("Mark {title} as read", { title: title() })} onClick={() => void app.run(() => app.markRead(props.chat.key))} />
    </div>
  );
}
