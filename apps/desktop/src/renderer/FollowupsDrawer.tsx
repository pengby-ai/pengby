import type { EventEnvelope, FollowUp } from "@haarness/sdk";
import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import { fillDraft } from "./draft-fill";
import { FOLLOW_UPS, followUpLists, followUpOpening, TITLE_LIMIT, withFollowUp } from "./follow-ups";
import { errorLine, formatNumber, t } from "./i18n";
import { useApp } from "./state";
import { Button, Icon } from "./ui";
import "./follow-ups.css";

/** Finished ones shown when their list is opened. */
const OVER = 50;

/** Asks for the list to be shown, from the message box's command. */
const [requested, setRequested] = createSignal(0);
export const followUpsRequested = requested;
export const showFollowUps = () => setRequested((value) => value + 1);

/** Notes one from anywhere in the window; the open chat is where it came up. */
export async function addFollowUp(app: ReturnType<typeof useApp>, title: string) {
  const item = await app.api<FollowUp>("createFollowup", {
    title,
    ...(app.state.selected ? { sourceThreadId: app.state.selected } : {}),
  });
  app.notify(t("{key} noted for later", { key: item.key }));
  return item;
}

/**
 * The project's follow-ups: what came up while something else was going on.
 * One line notes it, a tick ends it, and Start chat opens a new chat with it
 * in the message box.
 */
export function FollowupsDrawer() {
  const app = useApp();
  const { state } = app;
  const [items, setItems] = createSignal<FollowUp[]>();
  const [text, setText] = createSignal("");
  const [adding, setAdding] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const [showOver, setShowOver] = createSignal(false);
  const lists = createMemo(() => followUpLists(items() ?? []));
  let field!: HTMLInputElement;
  let read = 0;

  async function load() {
    const mine = ++read;
    try {
      const answer = await app.api<FollowUp[]>("listFollowups", {});
      if (mine === read) setItems(answer);
    } catch (error) {
      if (mine === read) setProblem(errorLine(error));
    }
  }
  createEffect(
    on(
      () => [state.connection?.id, state.connectionStatus] as const,
      ([id, status], before) => {
        if (id !== before?.[0]) {
          setItems(undefined);
          setProblem("");
        }
        if (status === "Connected" && state.connection?.info.capabilities.includes(FOLLOW_UPS)) void load();
      },
    ),
  );
  // Noted by an agent, the terminal or another window.
  onCleanup(
    window.haarness.onEvent((event) => {
      if (event.kind === "server" && event.connection === state.connection?.id && (event.data as EventEnvelope).type === "followups.updated")
        void load();
    }),
  );
  createEffect(on(requested, () => queueMicrotask(() => field?.focus({ preventScroll: true }))));

  async function add() {
    const title = text().trim();
    if (!title || adding()) return;
    setAdding(true);
    setProblem("");
    try {
      const item = await app.api<FollowUp>("createFollowup", {
        title,
        ...(state.selected ? { sourceThreadId: state.selected } : {}),
      });
      setItems((known) => withFollowUp(known ?? [], item));
      if (text().trim() === title) setText("");
    } catch (error) {
      setProblem(errorLine(error));
    } finally {
      setAdding(false);
      field.focus({ preventScroll: true });
    }
  }
  /** The row changes at once, and back when the server says no. */
  async function mark(item: FollowUp, status: FollowUp["status"]) {
    setProblem("");
    setItems((known) => withFollowUp(known ?? [], { ...item, status, updatedAt: new Date().toISOString() }));
    try {
      const saved = await app.api<FollowUp>("updateFollowup", item.id, { status });
      setItems((known) => withFollowUp(known ?? [], saved));
    } catch (error) {
      setItems((known) => withFollowUp(known ?? [], item));
      setProblem(errorLine(error));
    }
  }
  const start = (item: FollowUp) =>
    void app.run(async () => {
      if ((await app.startChat()) === false) return;
      await fillDraft(app, followUpOpening(item));
    });

  return (
    <section class="follow-ups" aria-label={t("Follow-ups")}>
      <form
        class="follow-up-add"
        onSubmit={(event) => {
          event.preventDefault();
          void add();
        }}
      >
        <Icon name="plus" size="sm" />
        <input
          ref={field}
          aria-label={t("Add a follow-up")}
          placeholder={t("Something to come back to…")}
          maxLength={TITLE_LIMIT}
          autocomplete="off"
          value={text()}
          onInput={(event) => {
            setText(event.currentTarget.value);
            setProblem("");
          }}
        />
        <Show when={text().trim()}>
          <kbd aria-hidden="true">↵</kbd>
        </Show>
      </form>
      <Show when={problem()}>
        <p class="error" role="alert">{problem()}</p>
      </Show>
      <Show when={items()} fallback={<Show when={!problem()}><span class="spinner" aria-label={t("Loading…")} /></Show>}>
        <Show
          when={lists().open.length}
          fallback={
            <div class="follow-ups-empty">
              <Icon name="todo" size="xl" />
              <p>{t("Nothing to come back to")}</p>
              <small>{t("Note what comes up along the way. Agents can add to this list as well.")}</small>
            </div>
          }
        >
          <ul>
            <For each={lists().open}>
              {(item) => (
                <li class="follow-up">
                  <input
                    type="checkbox"
                    aria-label={t("Mark {name} done", { name: item.title })}
                    checked={false}
                    onChange={() => void mark(item, "done")}
                  />
                  <div class="follow-up-words">
                    <span dir="auto">{item.title}</span>
                    <Show when={item.notes}><small dir="auto">{item.notes}</small></Show>
                  </div>
                  <span class="follow-up-key" dir="ltr">{item.key}</span>
                  <div class="follow-up-actions">
                    <button type="button" onClick={() => start(item)}>{t("Start chat")}</button>
                    <Button icon="close" size="sm" label={t("Dismiss {name}", { name: item.title })} onClick={() => void mark(item, "dismissed")} />
                  </div>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <Show when={lists().over.length}>
          <button type="button" class="follow-ups-over" aria-expanded={showOver()} onClick={() => setShowOver((value) => !value)}>
            <Icon name={showOver() ? "down" : "chevron"} size="xs" />
            {t("Done and dismissed")}
            <span>{formatNumber(lists().over.length)}</span>
          </button>
          <Show when={showOver()}>
            <ul>
              <For each={lists().over.slice(0, OVER)}>
                {(item) => (
                  <li class="follow-up over">
                    <input
                      type="checkbox"
                      aria-label={t("Reopen {name}", { name: item.title })}
                      checked={item.status === "done"}
                      onChange={() => void mark(item, "open")}
                    />
                    <div class="follow-up-words"><span dir="auto">{item.title}</span></div>
                    <span class="follow-up-key" dir="ltr">{item.key}</span>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </Show>
      </Show>
    </section>
  );
}
