import { t, errorLine } from "./i18n";
import { For, Show, batch, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import type { DeferSteeredInputResponse, EventEnvelope, InputQueue as Queue, InputQueueAction, Item, PendingInput } from "@haarness/sdk";
import { useApp } from "./state";
import { Button, Icon } from "./ui";
import { cancelled } from "./error-text";
import { attachmentName, type Attachment } from "./media";
import { carriedResource, sentParts, type PromptContext } from "./prompt-context";
import { pasteLabel } from "./PromptContext";
import "./input-queue.css";

/** Servers advertising this let steering the agent has not read be edited,
 * moved to the queue and removed. */
const STEER_EDIT = "steer-edit.v1";
/** What the server answers once the agent has the message. */
const ALREADY_READ = "This message was already read by the agent";
/** And once it was removed or moved to the queue, here or elsewhere. */
const ALREADY_GONE = "This message was already removed";

/** What the composer held before it started editing a waiting message. */
type Draft = { text: string; attachments: Attachment[]; context: PromptContext[] };
/** The words and files of a waiting message. */
type Words = { text: string; attachments: string[] };
/** `steer`: steering the agent has not read, rather than a queued message. */
type Edit = { id: string; stash: Draft; original: Words; steer: boolean };

const same = (a: Words, b: Words) =>
  a.text === b.text && JSON.stringify(a.attachments) === JSON.stringify(b.attachments);
const queuedWords = (item: PendingInput): Words => ({ text: item.text, attachments: item.attachments ?? [] });
function steeredWords(item: Item): Words {
  const data = item.data;
  return data.type === "user_message"
    ? { text: data.text, attachments: data.attachments ?? [] }
    : { text: "", attachments: [] };
}

/**
 * Messages waiting above the composer: steering the agent has not read yet,
 * and prompts queued behind the current work. Their trays and the composer
 * share this: editing loads a waiting message into the composer, and sending
 * there saves it back in place.
 */
export function createInputQueue(composer: {
  owner: () => string;
  working: () => boolean;
  read: () => Draft;
  write: (draft: Draft) => void;
  /** Steering the agent has not read yet, oldest first. */
  steers: () => Item[];
}) {
  const app = useApp();
  const [queue, setQueue] = createSignal<Queue>({ revision: 0, items: [] });
  const [edits, setEdits] = createSignal<Record<string, Edit>>({});
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  /** Why steering could not be saved, for the line of its tray. */
  const [steerError, setSteerError] = createSignal("");
  const supported = () => app.state.connection?.info.capabilities.includes("input-queue.v1");
  const owner = () => `${app.state.connection?.id}:${app.state.selected}`;
  // A reload drops the editor; the draft set aside for it comes back.
  const stashKey = (key: string) => "queue-edit:" + key;
  let generation = 0;
  const accept = (value: Queue) => {
    if (value.revision >= queue().revision) setQueue(value);
  };
  async function refresh() {
    if (!supported() || !app.state.selected) return;
    const origin = owner(), epoch = generation;
    const value = await app.api<Queue>("inputQueue", app.state.selected);
    if (origin === owner() && epoch === generation) accept(value);
  }
  createEffect(on(owner, () => {
    generation++;
    setQueue({ revision: 0, items: [] }); setError(""); setSteerError(""); setBusy(false);
    const epoch = generation, key = composer.owner();
    void refresh().catch((reason) => {
      if (epoch === generation && !cancelled(reason)) setError(errorLine(reason));
    });
    if (edits()[key]) return;
    void window.haarness.storage(stashKey(key)).then((saved) => {
      if (!saved || epoch !== generation || edits()[key]) return;
      composer.write(saved as Draft);
      void window.haarness.storage(stashKey(key), null);
    });
  }));
  createEffect(() => {
    app.state.connectionStatus;
    void refresh().catch(() => {});
  });
  const off = window.haarness.onEvent((event) => {
    if (event.connection !== app.state.connection?.id || event.kind !== "server") return;
    const data = event.data as EventEnvelope;
    if (data.type === "input.queue.updated" && data.threadId === app.state.selected)
      accept(data.payload as Queue);
  });
  onCleanup(off);
  const editing = () => edits()[composer.owner()];
  const finish = (key: string) => {
    setEdits(({ [key]: _, ...rest }) => rest);
    void window.haarness.storage(stashKey(key), null);
  };
  async function mutate(action: InputQueueAction) {
    const origin = owner(), epoch = generation;
    setBusy(true); setError("");
    try {
      const value = await app.api<Queue>("changeInputQueue", app.state.selected, action);
      if (origin === owner() && epoch === generation) accept(value);
    } catch (reason) {
      if (origin === owner() && epoch === generation && !cancelled(reason)) {
        setError(errorLine(reason));
        await refresh().catch(() => {});
      }
      throw reason;
    } finally {
      if (origin === owner() && epoch === generation) setBusy(false);
    }
  }
  const run = (action: InputQueueAction) => void mutate(action).catch(() => {});
  /** Load a waiting message into the composer, setting the draft aside. */
  function open(id: string, original: Words, steer: boolean) {
    if (busy()) return;
    const key = composer.owner();
    const stash = editing()?.stash ?? composer.read();
    setEdits((value) => ({ ...value, [key]: { id, stash, original, steer } }));
    void window.haarness.storage(stashKey(key), stash);
    setError(""); setSteerError("");
    // A waiting message carries text and attachments, so the composer's
    // context chips are set aside with the rest of the draft; a paste the
    // message holds comes back as its chip, and a resource the server read as
    // a chip holding what was read, and both go back in place when saved.
    const parts = sentParts(original.text);
    const chips = parts.flatMap((part): PromptContext[] =>
      part.kind === "paste"
        ? [{ kind: "paste" as const, id: crypto.randomUUID(), text: part.text }]
        : part.kind === "resource"
          ? [carriedResource(part)]
          : [],
    );
    const typed = parts.flatMap((part) => (part.kind === "text" ? [part.text] : [])).join("");
    composer.write({
      text: chips.length ? typed.trimEnd() : typed,
      attachments: original.attachments.map((data) => ({ data, name: attachmentName(data) })),
      context: chips,
    });
  }
  /** Leave the edit and give the composer back its earlier draft. */
  function cancel() {
    const key = composer.owner(), current = editing();
    if (!current) return;
    finish(key);
    setError(""); setSteerError("");
    composer.write(current.stash);
  }
  /** Save the composer's text in place of the message being edited. */
  async function save(draft: Omit<Draft, "context">) {
    const key = composer.owner(), current = editing();
    if (!current) return;
    if (current.steer) return saveSteer(key, current, draft);
    // Other queued messages may run or move meanwhile. Only a change to this
    // one, made somewhere else, stops the save: it never overwrites that.
    const now = queue().items.find((item) => item.id === current.id);
    if (!now)
      return void setError(t("This message was already sent or removed. Copy your edit, then cancel to get your draft back."));
    if (!same(queuedWords(now), current.original))
      return void setError(t("This message was changed somewhere else. Copy your edit, then cancel to see the new version."));
    try {
      await mutate({
        action: "edit",
        revision: queue().revision,
        id: current.id,
        text: draft.text,
        attachments: draft.attachments.map((item) => item.data),
      });
    } catch {
      return; // The tray already shows why, and the edit stays in the composer.
    }
    if (composer.owner() !== key) return;
    finish(key);
    composer.write(current.stash);
  }
  /** Whether steering can be taken back here: not on a server that keeps it
   * as sent, nor in a chat whose engine is handed each message as it comes. */
  const changeable = () =>
    !!app.state.connection?.info.capabilities.includes(STEER_EDIT) &&
    !app.engineForThread(app.state.threads.find((item) => item.id === app.state.selected));
  /** Why the steering being edited can no longer be saved, as soon as that
   * is so. */
  const steerRefusal = () => {
    const current = editing();
    // A save under way, or a chat still loading, says nothing yet.
    if (!current?.steer || busy() || app.state.loadingChat) return "";
    const now = composer.steers().find((item) => item.id === current.id);
    if (now)
      return same(steeredWords(now), current.original)
        ? ""
        : t("This message was changed somewhere else. Copy your edit, then cancel to see the new version.");
    return app.state.items.some((item) => item.data.type === "queue_consumed" && item.data.item_id === current.id)
      ? t("This message was already read by the agent. Copy your edit, then cancel to get your draft back.")
      : t("This message was already sent or removed. Copy your edit, then cancel to get your draft back.");
  };
  async function saveSteer(key: string, current: Edit, draft: Omit<Draft, "context">) {
    if (steerRefusal()) return; // The tray says why.
    const origin = owner(), epoch = generation;
    const here = () => origin === owner() && epoch === generation;
    setBusy(true); setSteerError("");
    try {
      const item = await app.api<Item>("editSteeredInput", app.state.selected, current.id, {
        text: draft.text,
        attachments: draft.attachments.map((item) => item.data),
      });
      if (here()) app.replaceItem(item);
    } catch (reason) {
      // The edit stays in the composer, and the tray says why.
      if (here() && !cancelled(reason))
        setSteerError(
          String(reason).includes(ALREADY_READ)
            ? t("This message was already read by the agent. Copy your edit, then cancel to get your draft back.")
            : String(reason).includes(ALREADY_GONE)
              ? t("This message was already sent or removed. Copy your edit, then cancel to get your draft back.")
              : errorLine(reason),
        );
      return;
    } finally {
      if (here()) setBusy(false);
    }
    if (composer.owner() !== key) return;
    finish(key);
    composer.write(current.stash);
  }
  /** Takes unread steering out of the work under way: for good, or into the
   * queue. Too late for that, the work has it, which is said. */
  async function withdraw(item: Item, later: boolean) {
    if (busy()) return;
    if (editing()?.id === item.id) cancel();
    const origin = owner(), epoch = generation;
    const here = () => origin === owner() && epoch === generation;
    setBusy(true);
    try {
      if (later) {
        const moved = await app.api<DeferSteeredInputResponse>("deferSteeredInput", app.state.selected, item.id);
        if (here()) accept(moved.queue);
      } else await app.api("removeSteeredInput", app.state.selected, item.id);
      if (here()) app.dropItem(item.id);
    } catch (reason) {
      if (!here() || cancelled(reason)) return;
      if (String(reason).includes(ALREADY_READ)) app.notify(t(ALREADY_READ));
      else app.showError(reason);
    } finally {
      if (here()) setBusy(false);
    }
  }
  return {
    queue,
    busy,
    error,
    supported,
    /** The waiting message open in the composer, of either kind. */
    editing,
    /** The one of the queue. */
    editingQueued: () => (editing()?.steer ? undefined : editing()),
    edit: (item: PendingInput) => open(item.id, queuedWords(item), false),
    cancel,
    save,
    steers: composer.steers,
    steerRefusal,
    /** That, or why the last save failed. */
    steerNotice: () => steerRefusal() || steerError(),
    changeable,
    /** The steering open in the composer. */
    editingSteer: () => (editing()?.steer ? editing() : undefined),
    editSteer: (item: Item) => open(item.id, steeredWords(item), true),
    removeSteer: (item: Item) => void withdraw(item, false),
    deferSteer: (item: Item) => void withdraw(item, true),
    send: (item: PendingInput) => run({ action: "steer", revision: queue().revision, id: item.id }),
    remove(item: PendingInput) {
      if (editing()?.id === item.id) cancel();
      run({ action: "remove", revision: queue().revision, id: item.id });
    },
    move(index: number, delta: number) {
      const ids = queue().items.map((item) => item.id);
      [ids[index], ids[index + delta]] = [ids[index + delta], ids[index]];
      run({ action: "reorder", revision: queue().revision, ids });
    },
  };
}

export type InputQueueState = ReturnType<typeof createInputQueue>;

/** A waiting message as its row reads: what was typed, then each paste and
 * each resource read into it by its label rather than its text. */
function queuedLabel(text: string) {
  const parts = sentParts(text);
  const typed = parts.flatMap((part) => (part.kind === "text" ? [part.text] : [])).join("").trim();
  return [
    typed,
    ...parts.flatMap((part) =>
      part.kind === "paste" ? [pasteLabel(part.text)] : part.kind === "resource" ? ["@" + part.name] : [],
    ),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** What a waiting message says, on one line, and how many files it carries. */
function WaitingText(props: { words: Words }) {
  const attached = () => props.words.attachments.length;
  const files = () => t("{count} attachment(s)", { count: attached() });
  return <>
    <span class="input-queue-text" title={queuedLabel(props.words.text)}>
      {queuedLabel(props.words.text) || files()}
    </span>
    <Show when={attached() && props.words.text.trim()}>
      <span class="input-queue-attached" title={files()}>
        <Icon name="attach" size="sm" />{attached()}
      </span>
    </Show>
  </>;
}

/**
 * Taking a message out of its tray from the keyboard hands it to the row that
 * takes its place, or to the message box when none does, rather than dropping
 * it with the button.
 */
function createRowFocus(rows: {
  list: () => HTMLOListElement | undefined;
  ids: () => string[];
  busy: () => boolean;
  /** The message stays after all. */
  failed: () => boolean;
}) {
  /** The message taken out, the one whose row takes the keyboard, and the
   * button there. */
  const [refocus, setRefocus] = createSignal<{ removed: string; next?: string; button: string }>();
  createEffect(() => {
    const target = refocus();
    if (!target || rows.busy()) return;
    const ids = rows.ids();
    // Still there: the removal is on its way, or failed and says so.
    if (ids.includes(target.removed) && !rows.failed()) return;
    setRefocus(undefined);
    queueMicrotask(() => {
      const active = document.activeElement;
      if (active && active !== document.body && !rows.list()?.contains(active)) return;
      const keep = ids.includes(target.removed) ? target.removed : target.next;
      const row = keep && ids.includes(keep)
        ? rows.list()?.querySelector<HTMLButtonElement>(`[data-input-id="${CSS.escape(keep)}"] ${target.button}`)
        : undefined;
      (row ?? document.querySelector<HTMLTextAreaElement>("[data-composer-input]"))?.focus({ preventScroll: true });
    });
  });
  /** To be called as `button` of the message `id` is pressed. */
  return (id: string, button: string) => {
    if (!document.activeElement?.closest(button)) return;
    const ids = rows.ids();
    setRefocus({ removed: id, next: ids[ids.indexOf(id) + 1], button });
  };
}

/** Above the queue: steering the agent reads at its next step, until it has. */
export function SteeringTray(props: {
  queue: InputQueueState;
  /** Messages wait for the work under way in this chat, as in any chat of the
   * person's own; an agent's has no queue. */
  queues: boolean;
}) {
  const q = props.queue;
  let list: HTMLOListElement | undefined;
  const leaving = createRowFocus({
    list: () => list,
    ids: () => q.steers().map((item) => item.id),
    busy: q.busy,
    // What is still here once the server answered was not taken back.
    failed: () => true,
  });
  return <Show when={q.steers().length || q.editingSteer()}>
    <section
      class="input-queue steering"
      aria-label={t("Steering messages")}
      data-state={q.editingSteer() ? "editing" : "steering"}
    >
      <header>
        <span class="input-queue-title">
          {!q.editingSteer()
            ? t("Steering · joins at the next step")
            : q.steerRefusal()
              ? t("Steering")
              : t("Editing · send to save your changes")}
        </span>
        <Show when={!q.editingSteer()}>
          <span class="input-queue-count">{q.steers().length}</span>
        </Show>
        <Show when={q.editingSteer()}>
          <Button icon="close" size="sm" class="input-queue-cancel" label={t("Cancel editing")} onClick={() => q.cancel()} />
        </Show>
      </header>
      <Show when={q.steerNotice()}><p class="input-queue-error" role="alert">{q.steerNotice()}</p></Show>
      <ol ref={list}>
        <For each={q.steers()}>{(item, index) => {
          const active = () => q.editingSteer()?.id === item.id;
          return <li class="input-queue-row" data-input-id={item.id} data-editing={active() ? "" : undefined}>
            <span class="input-queue-index" aria-hidden="true">{index() + 1}</span>
            <WaitingText words={steeredWords(item)} />
            <Show
              when={q.changeable()}
              fallback={
                <span class="input-queue-fixed" role="img" aria-label={t("Already sent, so it can't be changed here")} title={t("Already sent, so it can't be changed here")}>
                  <Icon name="check" size="sm" />
                </span>
              }
            >
              <div class="input-queue-actions">
                <Show when={!active()}>
                  <Button icon="edit" size="sm" label={t("Edit steering message")} disabled={q.busy()} onClick={() => q.editSteer(item)} />
                  <Show when={props.queues && q.supported()}>
                    <Button
                      icon="clock"
                      size="sm"
                      class="input-queue-later"
                      label={t("Move to the queue")}
                      hint={t("Wait until current work finishes")}
                      disabled={q.busy()}
                      onClick={() => batch(() => {
                        leaving(item.id, ".input-queue-later");
                        q.deferSteer(item);
                      })}
                    />
                  </Show>
                </Show>
                <Button
                  icon="trash"
                  size="sm"
                  class="input-queue-remove"
                  label={t("Remove steering message")}
                  disabled={q.busy()}
                  onClick={() => batch(() => {
                    leaving(item.id, ".input-queue-remove");
                    q.removeSteer(item);
                  })}
                />
              </div>
            </Show>
          </li>;
        }}</For>
      </ol>
    </section>
  </Show>;
}

/** The queue's tray above the composer, shown only while messages wait. */
export function InputQueue(props: {
  queue: InputQueueState;
  working: boolean;
  /** The work under way can take a message in. */
  steer: boolean;
}) {
  const q = props.queue;
  // Each queued prompt starts the moment the previous turn closes, so a
  // queue only reads as paused once the conversation has stayed idle.
  const [idle, setIdle] = createSignal(!props.working);
  createEffect(on(() => props.working, (working) => {
    if (working) return setIdle(false);
    const timer = setTimeout(() => setIdle(true), 600);
    onCleanup(() => clearTimeout(timer));
  }));
  // A message unchanged by an update keeps its row (and the keyboard on
  // it): each update brings every message as a new object.
  const items = createMemo<PendingInput[]>((previous = []) =>
    q.queue().items.map((item) => {
      const kept = previous.find((value) => value.id === item.id);
      return kept && JSON.stringify(kept) === JSON.stringify(item) ? kept : item;
    }),
  );
  let list: HTMLOListElement | undefined;
  const leaving = createRowFocus({
    list: () => list,
    ids: () => items().map((item) => item.id),
    busy: q.busy,
    failed: () => !!q.error(),
  });
  const header = () =>
    q.editingQueued()
      ? t("Editing · send to save your changes")
      : idle()
        ? t("Queue on hold · send when you're ready")
        : t("Queued");
  return <Show when={q.supported() && (items().length || q.editingQueued() || q.error())}>
    <section
      class="input-queue"
      aria-label={t("Queued messages")}
      data-state={q.editingQueued() ? "editing" : idle() ? "paused" : "queued"}
    >
      <header>
        <span class="input-queue-title">{header()}</span>
        <Show when={!q.editingQueued() && items().length}>
          <span class="input-queue-count">{items().length}</span>
        </Show>
        <Show when={q.editingQueued()}>
          <Button icon="close" size="sm" class="input-queue-cancel" label={t("Cancel editing")} onClick={() => q.cancel()} />
        </Show>
      </header>
      <Show when={q.error()}><p class="input-queue-error" role="alert">{q.error()}</p></Show>
      <ol ref={list}>
        <For each={items()}>{(item, index) => {
          const active = () => q.editingQueued()?.id === item.id;
          return <li class="input-queue-row" data-input-id={item.id} data-editing={active() ? "" : undefined}>
            <span class="input-queue-index" aria-hidden="true">{index() + 1}</span>
            <WaitingText words={queuedWords(item)} />
            <div class="input-queue-actions">
              <Show when={!active()}>
                <Show when={items().length > 1}>
                  <Button icon="move-up" size="sm" class="input-queue-reorder" label={t("Move queued message up")} disabled={q.busy() || index() === 0} onClick={() => q.move(index(), -1)} />
                  <Button icon="move-down" size="sm" class="input-queue-reorder" label={t("Move queued message down")} disabled={q.busy() || index() === items().length - 1} onClick={() => q.move(index(), 1)} />
                </Show>
                <Button icon="edit" size="sm" label={t("Edit queued message")} disabled={q.busy()} onClick={() => q.edit(item)} />
                {/* Steering goes into the work under way, which Send's arrow
                    (and the reorder chevrons) would not say. */}
                <Show when={!props.working || props.steer}>
                  <Button icon={props.working ? "steer" : "send"} size="sm" label={props.working ? t("Steer now") : t("Send now")} disabled={q.busy()} onClick={() => q.send(item)} />
                </Show>
              </Show>
              <Button
                icon="trash"
                size="sm"
                class="input-queue-remove"
                label={t("Remove queued message")}
                disabled={q.busy()}
                onClick={() => {
                  leaving(item.id, ".input-queue-remove");
                  q.remove(item);
                }}
              />
            </div>
          </li>;
        }}</For>
      </ol>
    </section>
  </Show>;
}
