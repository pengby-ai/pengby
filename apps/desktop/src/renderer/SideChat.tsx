import { For, Match, Show, Switch, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { createStore, produce, unwrap } from "solid-js/store";
import { t, errorLine } from "./i18n";
import { Icon } from "./icons";
import { watchOpenImages } from "./ImageViewer";
import { Markdown } from "./Markdown";
import { MenuButton } from "./MenuButton";
import { ScreenshotPicker } from "./ScreenshotPicker";
import { Shimmer } from "./Shimmer";
import { useApp } from "./state";
import { cancelled } from "./error-text";
import { createDictation, dictationSource, polishWords } from "./dictation";
import { DictationButton, DictationError } from "./DictationControls";
import { engineId } from "./engines";
import { createFileDrop, nothingDropped } from "./file-drop";
import { atEmptyItem, listNewline } from "./list-continue";
import { relabelAttachments, type Attachment } from "./media";
import {
  fitSideImages,
  holdSideImages,
  isImageFile,
  keepSideImages,
  loadSideImage,
  sideImage,
  sideImageFiles,
} from "./side-images";
import { composing } from "./text-entry";
import { registerCyclePanel, tabButton } from "./tab-cycle";
import { shortcutLabel } from "./search";
import {
  MAX_IMAGES,
  type SideChats,
  type SideImage,
  type SideTurn,
  btwQuestion,
  sideAdd,
  sideBusy,
  sideHistory,
  sideRemove,
  sideRequest,
  sideRestore,
  sideStored,
  sideTitle,
} from "./side-chat";
import "./side-chat.css";

export { btwQuestion };

/*
 * The store. Side chats outlive the panel: an answer keeps streaming while the
 * panel is put away or another chat is shown, and comes back with the chat.
 * An answer still being written is kept apart (`live`) until it finishes, so
 * its deltas do not write the stored threads on every token.
 */
const [store, setStore] = createStore<{ chats: Record<string, SideChats>; live: Record<string, string> }>({
  chats: {},
  live: {},
});
const loads = new Map<string, Promise<void>>();
/** Answers being written: the stream id the main process knows each by. */
const streams = new Map<string, { key: string; thread: string }>();
const running = new Map<string, string>();
const saves = new Map<string, ReturnType<typeof setTimeout>>();
/** Which thread's box takes the keyboard next, and when that was asked. */
const [want, setWant] = createSignal<{ id: string; at: number }>();
/** Bumped when something asks for the side chat to come on screen. */
const [shown, setShown] = createSignal(0);
/** Bumped when a chat's last side chat closed, which puts the panel away. */
const [emptied, setEmptied] = createSignal(0);
export const sideChatRequested = shown;
export const sideChatEmptied = emptied;

/** One chat's side chats: its project connection and the chat. */
export const sideChatKey = (connection: string, thread: string) => connection + ":" + thread;

let listening = false;
function listen() {
  if (listening) return;
  listening = true;
  window.haarness.onEvent((event) => {
    if (event.kind !== "btw" || !event.id) return;
    const owner = streams.get(event.id);
    if (!owner) return;
    const data = event.data as { type: "delta" | "text"; text: string };
    if (data.type === "delta") grow(owner.thread, (store.live[owner.thread] ?? "") + data.text);
    else if (data.type === "text") grow(owner.thread, data.text);
  });
}

function grow(thread: string, text: string) {
  if (store.live[thread] !== undefined) setStore("live", thread, text);
}

/** Ends thread `thread`'s answer as `turn` says, if it is still being written. */
function settle(key: string, thread: string, turn: Partial<SideTurn>) {
  const threads = store.chats[key]?.threads;
  const at = threads?.findIndex((item) => item.id === thread) ?? -1;
  const turns = threads?.[at]?.turns ?? [];
  const last = turns.length - 1;
  if (turns[last]?.state !== "pending") return;
  setStore("chats", key, "threads", at, "turns", last, { answer: store.live[thread] ?? "", ...turn });
  setStore("live", produce((live) => void delete live[thread]));
  running.delete(thread);
  save(key);
}

/** Stored 300 ms after the last change, and once more as the page goes away. */
function save(key: string) {
  clearTimeout(saves.get(key));
  saves.set(
    key,
    setTimeout(() => {
      saves.delete(key);
      write(key);
    }, 300),
  );
}
/** Saving counts as using the chat: the main process keeps the side chats of
 * the chats used most recently (see main/side-chat-storage.ts). */
function write(key: string) {
  const chat = store.chats[key];
  if (!chat) return;
  // The store's own objects: its proxies cannot cross to the main process.
  void window.haarness.sideChats(key, sideStored(unwrap(chat))).catch(() => {});
}
window.addEventListener("pagehide", () => {
  for (const [key, timer] of saves) {
    clearTimeout(timer);
    write(key);
  }
  saves.clear();
});

/** Reads chat `key`'s stored side chats, once. A write before then would lose them. */
function load(key: string) {
  let pending = loads.get(key);
  if (!pending) {
    pending = window.haarness
      .sideChats(key)
      .catch(() => null)
      .then((value) => {
        if (!store.chats[key]) setStore("chats", key, sideRestore(value));
      });
    loads.set(key, pending);
  }
  return pending;
}

const index = (key: string, id: string) => store.chats[key]?.threads.findIndex((item) => item.id === id) ?? -1;
const thread = (key: string, id: string) => store.chats[key]?.threads.find((item) => item.id === id);

function create(key: string) {
  const id = crypto.randomUUID();
  setStore("chats", key, (chat) => sideAdd(chat ?? { threads: [] }, { id, turns: [], draft: "", time: Date.now() }));
  save(key);
  return id;
}

/**
 * Brings chat `connection`/`chat`'s side chat on screen with its box focused:
 * the thread in front, else the newest, else a new one; `fresh` always starts
 * a new one. `question` is then asked there with `images`, or left in its box
 * with them while that thread is still answering.
 */
export async function openSideChat(input: {
  connection: string;
  chat: string;
  fresh?: boolean;
  question?: string;
  images?: Attachment[];
}) {
  const key = sideChatKey(input.connection, input.chat);
  const items = await fitSideImages(input.images ?? []);
  await load(key);
  const chat = store.chats[key];
  const id = input.fresh ? create(key) : (chat?.front ?? chat?.threads.at(-1)?.id ?? create(key));
  setStore("chats", key, "front", id);
  setShown((value) => value + 1);
  setWant({ id, at: Date.now() });
  const question = input.question?.trim() ?? "";
  // A bare /btw leaves its images in the box, for the question to be typed there.
  if (!question || sideBusy(thread(key, id))) {
    if (question) setDraft(key, id, question);
    addImages(key, id, items);
    return;
  }
  const images = holdSideImages(items);
  void ask(key, id, question, images);
  keepSideImages(key, images);
}

function setDraft(key: string, id: string, text: string) {
  const at = index(key, id);
  if (at < 0 || store.chats[key].threads[at].draft === text) return;
  setStore("chats", key, "threads", at, "draft", text);
  save(key);
}

function setImages(key: string, id: string, images: SideImage[]) {
  const at = index(key, id);
  if (at < 0) return;
  setStore("chats", key, "threads", at, "images", images.length ? images : undefined);
  save(key);
}

/** Puts `items` in thread `id`'s box, as many as one question takes; whether all of them fit. */
function addImages(key: string, id: string, items: Attachment[]) {
  const waiting = thread(key, id)?.images ?? [];
  const added = holdSideImages(items.slice(0, Math.max(0, MAX_IMAGES - waiting.length)));
  if (added.length) {
    // The thread names them first: a save removes the images no thread names.
    setImages(key, id, [...waiting, ...added]);
    keepSideImages(key, added);
  }
  return added.length === items.length;
}

/** Streams the answer to `question`, asked with `images`, into thread `id`. */
async function ask(key: string, id: string, question: string, images: SideImage[] = []) {
  const current = thread(key, id);
  if (!current || sideBusy(current)) return;
  listen();
  const history = sideHistory(current.turns);
  const at = index(key, id);
  setStore("chats", key, "threads", at, "turns", current.turns.length, {
    question,
    ...(images.length ? { images } : {}),
    answer: "",
    state: "pending",
  });
  setStore("live", id, "");
  save(key);
  const stream = crypto.randomUUID();
  streams.set(stream, { key, thread: id });
  running.set(id, stream);
  const [connection, chat] = [key.slice(0, key.lastIndexOf(":")), key.slice(key.lastIndexOf(":") + 1)];
  try {
    const data = new Map<string, string | undefined>();
    await Promise.all(
      [...images, ...history.flatMap((turn) => turn.images ?? [])].map(async (image) =>
        data.set(image.id, await loadSideImage(key, image.id)),
      ),
    );
    // Stopped while its images were read.
    if (running.get(id) !== stream) return;
    const body = sideRequest({ question, images }, history, (image) => data.get(image.id));
    const end = await window.haarness.btw(connection, chat, body, stream);
    if (end?.type === "done") settle(key, id, { answer: end.answer, state: "done" });
    else settle(key, id, { state: "error", error: end?.message ?? t("The answer was cut off.") });
  } catch (error) {
    // Cancelled without Stop (the project closed meanwhile): stopped, not failed.
    settle(key, id, cancelled(error) ? { state: "stopped" } : { state: "error", error: errorLine(error) });
  } finally {
    streams.delete(stream);
    if (running.get(id) === stream) running.delete(id);
  }
}

function stop(key: string, id: string) {
  const stream = running.get(id);
  settle(key, id, { state: "stopped" });
  if (stream) void window.haarness.cancel(stream).catch(() => {});
}

/** Asks the last question of thread `id` again, in place of an answer that failed or was stopped. */
function retry(key: string, id: string) {
  const current = thread(key, id);
  const last = current?.turns.at(-1);
  if (!current || !last || last.state === "pending" || last.state === "done") return;
  setStore("chats", key, "threads", index(key, id), "turns", (turns) => turns.slice(0, -1));
  void ask(key, id, last.question, unwrap(last).images);
}

/** Closes thread `id`'s tab, which discards it. With none left, the panel goes away. */
function close(key: string, id: string) {
  if (sideBusy(thread(key, id))) stop(key, id);
  setStore("chats", key, (chat) => sideRemove(chat, id));
  save(key);
  if (!store.chats[key].threads.length) setEmptied((value) => value + 1);
}

/** What a turn says so far: its answer, or the one still being written. */
const answer = (id: string, turn: SideTurn) => (turn.state === "pending" ? (store.live[id] ?? "") : turn.answer);

/** Within this many pixels of the bottom, a growing answer keeps the view pinned to it. */
const PIN = 32;

/** Closes the thread in front of chat `connection`/`chat`'s side chat (⌘W inside it). */
export function closeFrontSideThread(connection: string, chat: string) {
  const key = sideChatKey(connection, chat);
  const value = store.chats[key];
  const id = value?.threads.find((item) => item.id === value.front)?.id ?? value?.threads.at(-1)?.id;
  if (id) close(key, id);
}

/** The side chat: one tab per thread, the thread in front, and its box.
 * `onEscape` is Esc in an idle box. */
export function SideChatPanel(props: { onHide: () => void; onEscape: () => void }) {
  const app = useApp();
  const key = createMemo(() =>
    app.state.connection && app.state.selected ? sideChatKey(app.state.connection.id, app.state.selected) : undefined,
  );
  const chat = () => store.chats[key() ?? ""];
  const threads = () => chat()?.threads ?? [];
  const front = () => {
    const value = chat();
    return value?.threads.find((item) => item.id === value.front)?.id ?? value?.threads.at(-1)?.id;
  };
  // A panel showing a chat with no side chat yet (another chat picked, or a
  // reload after its last thread closed) starts one, leaving the keyboard
  // where it is. Closing the last tab puts the panel away instead.
  createEffect(
    on(key, (value) => {
      if (!value) return;
      void load(value).then(() => {
        if (key() === value && !store.chats[value]?.threads.length) create(value);
      });
    }),
  );
  onCleanup(
    registerCyclePanel({
      id: "side-chat",
      tabs: () => threads().map((item) => item.id),
      active: front,
      select: (id) => {
        const value = key();
        if (value) show(value, id);
      },
    }),
  );
  let strip: HTMLDivElement | undefined;
  createEffect(
    on(front, (id) => {
      if (id) requestAnimationFrame(() => tabButton(strip, id)?.scrollIntoView({ block: "nearest", inline: "nearest" }));
    }),
  );
  function show(value: string, id: string) {
    setStore("chats", value, "front", id);
    setWant({ id, at: Date.now() });
  }
  // One header row, like the session bar beside it: a tab per thread, + for
  // another, and at the far end the control that puts the side chat away.
  const Hide = () => {
    const keys = () => shortcutLabel(app.state.preferences.shortcuts.sideChat ?? "", app.state.platform);
    return (
      <button
        class="side-chat-hide"
        aria-label={t("Hide side chat")}
        title={keys() ? `${t("Hide side chat")} (${keys()})` : t("Hide side chat")}
        onClick={() => props.onHide()}
      >
        <Icon name="close" size="sm" />
      </button>
    );
  };
  return (
    <section
      class="side-chat-panel"
      data-cycle-panel="side-chat"
      aria-label={t("Side chat")}
      // The window's ⌘W closes the thread in front while the keyboard is here.
      onFocusIn={() => void window.haarness.sideChatFocus(true).catch(() => {})}
      onFocusOut={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null))
          void window.haarness.sideChatFocus(false).catch(() => {});
      }}
      onKeyDown={(event) => {
        const mod = app.state.platform === "darwin" ? event.metaKey : event.ctrlKey;
        const connection = app.state.connection?.id;
        const chat = app.state.selected;
        if (!mod || event.shiftKey || event.altKey || event.key.toLowerCase() !== "w" || !connection || !chat) return;
        event.preventDefault();
        closeFrontSideThread(connection, chat);
      }}
    >
      <Show
        when={key()}
        fallback={
          <>
            <header class="side-chat-header">
              <span class="side-chat-heading">{t("Side chat")}</span>
              <Hide />
            </header>
            <div class="side-chat-empty">
              <Icon name="side-chat" size="lg" />
              <p>{t("Send a first message, then ask side questions with /btw.")}</p>
            </div>
          </>
        }
      >
        {(value) => (
          <>
            <header class="side-chat-header">
              <div class="side-chat-tabs" role="tablist" aria-label={t("Side chats")} ref={strip}>
                <For each={threads()}>
                  {(item) => (
                    <div class="side-chat-tab" classList={{ active: item.id === front() }}>
                      <button
                        class="side-chat-tab-title"
                        role="tab"
                        data-cycle-tab={item.id}
                        aria-selected={item.id === front()}
                        title={item.turns[0]?.question}
                        onClick={() => show(value(), item.id)}
                        onAuxClick={(event) => event.button === 1 && close(value(), item.id)}
                      >
                        <span class="side-chat-tab-icon" aria-hidden="true">
                          <Show when={sideBusy(item)} fallback={<Icon name="side-chat" size="sm" />}>
                            <span class="side-chat-spinner" />
                          </Show>
                        </span>
                        <span class="side-chat-tab-label">{sideTitle(item) ?? t("Side chat")}</span>
                      </button>
                      <button
                        class="side-chat-tab-close"
                        aria-label={t("Close {name}", { name: sideTitle(item) ?? t("Side chat") })}
                        title={t("Close {name}", { name: sideTitle(item) ?? t("Side chat") })}
                        onClick={() => close(value(), item.id)}
                      >
                        <Icon name="close" size="sm" />
                      </button>
                    </div>
                  )}
                </For>
                <button
                  class="side-chat-new"
                  aria-label={t("New side chat")}
                  title={t("New side chat")}
                  onClick={() => {
                    const id = create(value());
                    show(value(), id);
                  }}
                >
                  <Icon name="plus" size="sm" />
                </button>
              </div>
              <Hide />
            </header>
            <Show when={front()} keyed>
              {(id) => <SideThreadView chat={value()} id={id} onEscape={props.onEscape} />}
            </Show>
          </>
        )}
      </Show>
    </section>
  );
}

function SideThreadView(props: { chat: string; id: string; onEscape: () => void }) {
  const app = useApp();
  // A server from before side chats answers each question without the ones before it.
  const alone = () => !app.state.connection?.info.capabilities.includes("btw.stream.v1");
  const current = () => thread(props.chat, props.id);
  const turns = () => current()?.turns ?? [];
  const busy = () => sideBusy(current());
  const images = () => current()?.images ?? [];
  /** The same as plain values, to keep beyond this moment. */
  const held = () => [...(unwrap(current())?.images ?? [])];
  const takesImages = () => !!app.state.connection?.info.capabilities.includes("btw.images.v1");
  /** Images being read and fitted; a question sent meanwhile waits for them. */
  const [adding, setAdding] = createSignal(0);
  let sendAfter = false;
  const [screenshots, setScreenshots] = createSignal<Promise<string | null>>();
  let screenshotMenu: Promise<string | null> | undefined;
  let picker!: HTMLInputElement;
  /** Adds what `read` gives to the box, or says quietly why it cannot. */
  const attach = (read: () => Promise<Attachment[]>) => {
    if (!takesImages())
      return app.notify(t("This server’s side chat does not take images yet. Update Pengby there."), "blocked");
    setAdding((count) => count + 1);
    void app.run(async () => {
      try {
        if (!addImages(props.chat, props.id, await read()))
          app.notify(t("A side question takes up to {count} images.", { count: MAX_IMAGES }), "blocked");
      } catch (error) {
        sendAfter = false;
        throw error;
      } finally {
        setAdding((count) => count - 1);
        if (sendAfter && !adding()) send();
      }
    });
  };
  const receive = (files: File[]) =>
    attach(async () => {
      const kept: File[] = [];
      for (const file of files) if (await isImageFile(file)) kept.push(file);
      if (kept.length < files.length) app.notify(t("A side chat takes only images."), "blocked");
      return sideImageFiles(kept);
    });
  const drop = createFileDrop((files) =>
    files.length ? receive(files) : app.notify(nothingDropped(), "blocked"),
  );
  const [text, setText] = createSignal(current()?.draft ?? "");
  let input!: HTMLTextAreaElement;
  let scroller!: HTMLDivElement;
  let content!: HTMLDivElement;
  let pinned = true;
  // The draft is stored a moment after typing stops, not on every key.
  let saving: ReturnType<typeof setTimeout> | undefined;
  const keep = (value: string) => {
    clearTimeout(saving);
    saving = setTimeout(() => {
      saving = undefined;
      setDraft(props.chat, props.id, value);
    }, 300);
  };
  onCleanup(() => {
    if (saving === undefined) return;
    clearTimeout(saving);
    setDraft(props.chat, props.id, text());
  });
  // Fits the box to what is typed, up to a few lines; an empty box is one line.
  const resize = () => {
    input.style.height = "auto";
    if (input.value) input.style.height = `${Math.min(input.scrollHeight, 180)}px`;
  };
  const bottom = () => (scroller.scrollTop = scroller.scrollHeight);
  const focus = () => {
    input.focus({ preventScroll: true });
    input.setSelectionRange(input.value.length, input.value.length);
  };
  /** An input method is composing in the box; dictated words wait for it. */
  let composingText = false;
  /** Changes the box as typing does. */
  const write = (value: string) => {
    setText(value);
    keep(value);
    resize();
  };
  const voice = createDictation({
    owner: () => props.id,
    // Settings open over the panel, which stays: nobody is heard behind them.
    visible: () => !app.state.settings,
    source: () => dictationSource(app.state.platform),
    // With the keyboard elsewhere, it is for the chat's own message box.
    shortcut: () => sideChatFocused(),
    textarea: () => input,
    read: text,
    write,
    polish: (words) => {
      const chat = app.state.threads.find((item) => item.id === app.state.selected);
      // Another engine's model is not one of the server's providers.
      return polishWords(app.state.connection, words, chat && !engineId(chat) ? chat : undefined);
    },
    composing: () => composingText,
  });
  const ready = () => !!text().trim() || !!images().length;
  const send = () => {
    if (busy()) return;
    sendAfter = adding() > 0;
    if (sendAfter || !ready()) return;
    voice.cancel();
    const question = text().trim();
    const asking = held();
    setText("");
    clearTimeout(saving);
    saving = undefined;
    setDraft(props.chat, props.id, "");
    queueMicrotask(resize);
    pinned = true;
    // Asked before the box lets go of them, so some thread always names them.
    void ask(props.chat, props.id, question, asking);
    setImages(props.chat, props.id, []);
    requestAnimationFrame(bottom);
  };
  onMount(() => {
    resize();
    bottom();
    // Only a request just made: coming back to this chat later leaves the keyboard alone.
    const asked = want();
    if (asked?.id === props.id && Date.now() - asked.at < 2000) focus();
    // A growing answer, a new question or a resized panel keeps the bottom in
    // view while it was in view.
    const observer = new ResizeObserver(() => pinned && bottom());
    observer.observe(content);
    let width = 0;
    const box = new ResizeObserver((entries) => {
      const next = entries[0]?.contentRect.width ?? 0;
      if (next === width) return;
      width = next;
      resize();
    });
    box.observe(input);
    onCleanup(() => {
      observer.disconnect();
      box.disconnect();
    });
  });
  createEffect(on(want, (value) => value?.id === props.id && focus(), { defer: true }));
  // A draft written elsewhere (a /btw that came while this thread answered) shows here.
  createEffect(
    on(
      () => current()?.draft,
      (draft) => {
        if (draft === undefined || draft === text() || saving !== undefined) return;
        setText(draft);
        voice.edited(draft);
        queueMicrotask(resize);
      },
      { defer: true },
    ),
  );
  return (
    <div class="side-chat-thread" ref={drop.ref}>
      <div
        class="side-chat-scroll"
        ref={scroller}
        onScroll={() => (pinned = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < PIN)}
      >
        <div class="side-chat-measure" ref={content}>
          <Show
            when={turns().length}
            fallback={
              <div class="side-chat-welcome">
                <Icon name="side-chat" size="lg" />
                <h2>{t("Ask a side question")}</h2>
                <p>
                  {t(
                    "Reads this chat without adding to it or interrupting it, and can't run tools. Follow-ups keep the thread going.",
                  )}
                </p>
              </div>
            }
          >
            <Show when={alone()}>
              <p class="side-chat-note">{t("This server answers each question on its own")}</p>
            </Show>
            <For each={turns()}>
              {(turn, at) => (
                <SideTurnView
                  chat={props.chat}
                  turn={turn}
                  answer={answer(props.id, turn)}
                  last={at() === turns().length - 1}
                  onRetry={() => {
                    pinned = true;
                    retry(props.chat, props.id);
                  }}
                />
              )}
            </For>
          </Show>
        </div>
      </div>
      <DictationError voice={voice} />
      <form
        class="side-chat-composer"
        classList={{ running: busy(), dropping: drop.dragging() }}
        onPaste={(event) => {
          const files = Array.from(event.clipboardData?.files ?? []);
          if (!files.length) return;
          event.preventDefault();
          receive(files);
        }}
        onSubmit={(event) => {
          event.preventDefault();
          if (busy()) return stop(props.chat, props.id);
          send();
        }}
        onMouseDown={(event) => {
          if (event.target instanceof HTMLElement && event.target.closest("button")) return;
          if (event.target !== input) event.preventDefault();
          focus();
        }}
      >
        <Show when={images().length || adding()}>
          <div class="composer-attachments side-chat-images">
            <For each={images()}>
              {(image) => (
                <span class="attachment-chip">
                  <SideImageView chat={props.chat} image={image} />
                  <span class="attachment-name">{image.name}</span>
                  <button
                    type="button"
                    aria-label={t("Remove {name}", { name: image.name })}
                    title={t("Remove {name}", { name: image.name })}
                    // Focus stays in the box, so the next paste still reaches it.
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => {
                      setImages(props.chat, props.id, held().filter((item) => item.id !== image.id));
                      focus();
                    }}
                  >
                    <Icon name="close" size="xs" />
                  </button>
                </span>
              )}
            </For>
            <Show when={adding()}>
              <span class="attachment-chip" role="status" aria-label={t("Adding images…")}>
                <span class="side-chat-spinner" />
              </span>
            </Show>
          </div>
        </Show>
        <textarea
          ref={input}
          rows={1}
          value={text()}
          data-side-chat-input=""
          // No smart dashes or curly quotes (see the message box).
          autocorrect="off"
          aria-label={t("Ask a side question")}
          placeholder={
            drop.dragging() ? t("Drop images to attach") : t(turns().length ? "Ask a follow-up" : "Ask a side question")
          }
          onInput={(event) => {
            write(event.currentTarget.value);
            voice.edited(event.currentTarget.value);
          }}
          onCompositionStart={() => (composingText = true)}
          onCompositionEnd={() => (composingText = false)}
          onBlur={() => (composingText = false)}
          onKeyDown={(event) => {
            if (composing(event)) return;
            if (event.key === "Escape") {
              // Esc ends dictation, else stops an answer being written, and
              // otherwise goes back to the chat.
              event.preventDefault();
              event.stopPropagation();
              if (voice.active()) voice.cancel();
              else if (busy()) stop(props.chat, props.id);
              else props.onEscape();
              return;
            }
            if (event.key !== "Enter" || event.altKey) return;
            // In a Markdown list a new line starts the next item, and Enter
            // on one with nothing in it ends the list (as in the message box).
            if (
              !event.metaKey &&
              !event.ctrlKey &&
              (event.shiftKey || atEmptyItem(input.value, input.selectionStart, input.selectionEnd)) &&
              listNewline(input)
            )
              return event.preventDefault();
            if (event.shiftKey) return;
            event.preventDefault();
            send();
          }}
        />
        <Show when={takesImages()}>
          <MenuButton
            label={t("Attach images")}
            title={t("Attach images")}
            icon="image"
            class="side-chat-attach"
            // Main lists screenshots for a choice in this menu only.
            onOpen={() => (screenshotMenu = window.haarness.screenshotMenu().catch(() => null))}
            items={[
              { label: t("Choose images"), icon: "attach", run: () => picker.click() },
              {
                label: t("Attach screenshots"),
                icon: "image",
                run: () => setScreenshots(screenshotMenu ?? Promise.resolve(null)),
              },
            ]}
          />
          <input
            ref={picker}
            type="file"
            accept="image/*,.heic,.heif"
            multiple
            hidden
            data-side-chat-files=""
            onChange={(event) => {
              const files = Array.from(event.currentTarget.files ?? []);
              // The same file can be chosen again after its chip is removed.
              event.currentTarget.value = "";
              if (files.length) receive(files);
              focus();
            }}
          />
          <Show when={screenshots()}>
            {(token) => (
              <Portal>
                <ScreenshotPicker
                  token={token()}
                  close={(values) => {
                    setScreenshots(undefined);
                    if (values?.length) attach(() => fitSideImages(relabelAttachments(values)));
                    if (input.isConnected) focus();
                  }}
                />
              </Portal>
            )}
          </Show>
        </Show>
        <DictationButton voice={voice} platform={app.state.platform} class="side-chat-dictation" />
        <button
          type="submit"
          class="icon-button side-chat-send"
          classList={{ stop: busy() }}
          disabled={!busy() && !ready()}
          aria-label={busy() ? t("Stop") : t("Send")}
          title={busy() ? t("Stop") : t("Send")}
        >
          <Icon name={busy() ? "stop" : "send"} size="sm" filled={busy()} />
        </button>
      </form>
    </div>
  );
}

/** An image's thumbnail, or a plain picture mark while its data is on the way or gone. */
function SideImageView(props: { chat: string; image: SideImage; alt?: string }) {
  const [broken, setBroken] = createSignal(false);
  createEffect(() => void loadSideImage(props.chat, props.image.id));
  return (
    <Show when={!broken() && sideImage(props.image.id)} fallback={<Icon name="image" size="sm" />}>
      {(data) => <img src={data()} alt={props.alt ?? props.image.name} onError={() => setBroken(true)} />}
    </Show>
  );
}

/** The images a question was asked with, under it. One shown smaller than it is opens full size. */
function SideTurnImages(props: { chat: string; images: SideImage[] }) {
  return (
    <div
      class="side-chat-turn-images"
      ref={(element) => {
        const opening = watchOpenImages(element, () => t("Attached image"));
        onCleanup(opening.dispose);
      }}
    >
      <For each={props.images}>
        {(image) => (
          <span class="attachment-chip attachment-image" title={image.name}>
            <SideImageView chat={props.chat} image={image} />
            <Show when={!sideImage(image.id)}>
              <span class="attachment-name">{image.name}</span>
            </Show>
          </span>
        )}
      </For>
    </div>
  );
}

function SideTurnView(props: { chat: string; turn: SideTurn; answer: string; last: boolean; onRetry: () => void }) {
  const app = useApp();
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  const copy = async () => {
    await navigator.clipboard.writeText(props.answer);
    setCopied(true);
    clearTimeout(timer);
    timer = setTimeout(() => setCopied(false), 1600);
  };
  return (
    <div class="side-chat-turn">
      <article class="message user">
        <div class="bubble">
          <Show when={props.turn.question}>
            <Markdown text={props.turn.question} />
          </Show>
          <Show when={props.turn.images?.length}>
            <SideTurnImages chat={props.chat} images={props.turn.images ?? []} />
          </Show>
        </div>
      </article>
      <article class="message assistant side-chat-answer">
        <Show when={props.answer}>
          <Markdown text={props.answer} live={props.turn.state === "pending"} />
        </Show>
        <Switch>
          <Match when={props.turn.state === "pending" && !props.answer}>
            <p class="side-chat-status">
              <Shimmer>{t("Thinking…")}</Shimmer>
            </p>
          </Match>
          <Match when={props.turn.state === "error"}>
            <div class="side-chat-error" role="alert">
              <p>{props.turn.error}</p>
              <Show when={props.last}>
                <button type="button" class="side-chat-retry" onClick={props.onRetry}>
                  <Icon name="refresh" size="sm" />
                  {t("Retry")}
                </button>
              </Show>
            </div>
          </Match>
          <Match when={props.turn.state === "stopped"}>
            <p class="side-chat-status">
              {t("Stopped")}
              <Show when={props.last}>
                <button type="button" class="side-chat-link" onClick={props.onRetry}>
                  {t("Retry")}
                </button>
              </Show>
            </p>
          </Match>
        </Switch>
        <Show when={props.turn.state === "done" && props.answer}>
          <div class="message-footer">
            <div class="message-tools">
              <button
                class="icon-button"
                aria-label={copied() ? t("Copied") : t("Copy message")}
                title={copied() ? t("Copied") : t("Copy message")}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => void app.run(copy)}
              >
                <Icon name={copied() ? "check" : "copy"} size="sm" />
              </button>
            </div>
          </div>
        </Show>
      </article>
    </div>
  );
}

/** Whether the side chat panel has the keyboard. */
export const sideChatFocused = () => !!document.activeElement?.closest(".side-chat-panel");
