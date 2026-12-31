import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { checkAttachments, type Attachment } from "../attachments";
import {
  QUICK_ENTRY_TEXTS,
  quickEntryScale,
  type QuickEntryBridge,
  type QuickEntryLook,
  type QuickEntryProject,
  type QuickEntryView,
} from "../quick-entry";
import { applyAppearance } from "./appearance";
import { createDictation } from "./dictation";
import { chooseDictation, nativeDictation } from "./dictation-source";
import { DictationButton, DictationError } from "./DictationControls";
import { createFileDrop, droppedPath, notAttached, nothingDropped, pathText, sortFiles } from "./file-drop";
import { applyLanguage, errorLine, t } from "./i18n";
import { Icon } from "./icons";
import { fileAttachments, relabelAttachments } from "./media";
import { matchesShortcut, shortcutLabel, shortcutText } from "./search";

declare global {
  interface Window {
    quickEntry: QuickEntryBridge;
  }
}

const LIST = "quick-entry-projects";

/**
 * The whole page of Quick Entry's window: a message box with its files and
 * microphone, the project its chat starts in, and Send. The keyboard never
 * leaves the message box for the mouse: the project list is worked from there,
 * and anything typed is always part of the message. Put away, it keeps an
 * unsent message.
 */
export function QuickEntry() {
  const bridge = window.quickEntry;
  const systemTheme = matchMedia("(prefers-color-scheme: dark)");
  const [view, setView] = createSignal<QuickEntryView>({
    look: { theme: "system", palette: "haarness", fontSize: 14, language: "en", sendKey: "enter" },
    platform: "",
    projects: [],
    current: "",
    room: 600,
  });
  const [text, setText] = createSignal("");
  const [project, setProject] = createSignal("");
  const [picking, setPicking] = createSignal(false);
  const [cursor, setCursor] = createSignal(0);
  const [sending, setSending] = createSignal(false);
  const [attachments, setAttachments] = createSignal<Attachment[]>([]);
  const [texts, setTexts] = createSignal<{ name: string; text: string }[]>([]);
  /** Files still being picked or read; Send waits for them. */
  const [reading, setReading] = createSignal(0);
  /** Which files were not taken, until the next ones or the next words. */
  const [notice, setNotice] = createSignal("");
  /** What went wrong, for as long. */
  const [problem, setProblem] = createSignal("");
  let box!: HTMLFormElement;
  let input!: HTMLTextAreaElement;

  const projects = () => view().projects;
  const chosen = () => projects().find((item) => item.id === project()) ?? projects()[0];
  const name = (item?: QuickEntryProject) => item?.label || t("No folder");
  const optionId = (index: number) => LIST + "-" + index;
  const holds = () => !!text().trim() || !!attachments().length || !!texts().length;
  const ready = () => holds() && !sending() && !reading();

  let composingText = false;
  const native = nativeDictation({
    voice: (action, id, locale) => bridge.voice(action, id, locale),
    listen: (receive) =>
      bridge.onEvent((event) => {
        if (event.kind === "voice") receive(event.id, event.data);
      }),
  });
  const voice = createDictation({
    owner: () => "quick-entry",
    visible: () => true,
    source: () => chooseDictation(view().platform, native),
    textarea: () => input,
    read: text,
    write: setText,
    // This page reaches no server; the words go as they were heard.
    polish: async () => undefined,
    composing: () => composingText,
  });

  function draw(look: QuickEntryLook) {
    applyAppearance(look, systemTheme.matches);
    applyLanguage(look.language);
    document.documentElement.style.setProperty("--scale", String(quickEntryScale(look.fontSize)));
  }
  const redraw = () => draw(view().look);
  systemTheme.addEventListener("change", redraw);
  onCleanup(() => systemTheme.removeEventListener("change", redraw));

  onCleanup(
    bridge.onEvent((event) => {
      if (event.kind === "look") {
        setView((value) => ({ ...value, look: event.look }));
        draw(event.look);
        return;
      }
      if (event.kind === "hidden") return voice.cancel();
      if (event.kind === "voice") return;
      const kept = holds() ? project() : undefined;
      setView(event.view);
      draw(event.view.look);
      document.documentElement.dataset.platform = event.view.platform;
      document.documentElement.style.setProperty("--room", event.view.room + "px");
      // An unsent message keeps the project picked for it.
      setProject(
        kept !== undefined && event.view.projects.some((item) => item.id === kept)
          ? kept
          : event.view.current,
      );
      setPicking(false);
      input.focus();
      void bridge.ready(box.getBoundingClientRect().height);
    }),
  );
  onMount(() => {
    const size = new ResizeObserver(() => void bridge.resize(box.getBoundingClientRect().height));
    size.observe(box);
    const focus = () => input.focus();
    window.addEventListener("focus", focus);
    onCleanup(() => {
      size.disconnect();
      window.removeEventListener("focus", focus);
    });
    void bridge.loaded();
  });

  function pick(open = true) {
    if (open) {
      setCursor(Math.max(0, projects().findIndex((item) => item.id === chosen()?.id)));
      reveal();
    }
    setPicking(open);
    input.focus();
  }
  function choose(index: number) {
    const item = projects()[index];
    if (item) setProject(item.id);
    pick(false);
  }
  const reveal = () =>
    queueMicrotask(() => document.getElementById(optionId(cursor()))?.scrollIntoView({ block: "nearest" }));
  function move(step: number) {
    setCursor((index) => (index + step + projects().length) % projects().length);
    reveal();
  }
  const attach = (added: Attachment[]) => setAttachments((items) => checkAttachments([...items, ...added]));
  /** Holds Send back while `work` brings files, and says why it could not. */
  async function bring(work: () => Promise<void>) {
    setNotice("");
    setProblem("");
    setReading((count) => count + 1);
    try {
      await work();
    } catch (error) {
      setProblem(errorLine(error));
    } finally {
      setReading((count) => count - 1);
      input.focus();
    }
  }
  /** Dropped or pasted files, sorted as the chat's own message box sorts
   * them. One of this computer goes in by its whole path: the chat may yet
   * start in another folder than the one shown. */
  async function receive(files: File[], uris: string) {
    if (!files.length) return void setNotice(nothingDropped());
    await bring(async () => {
      const sorted = await sortFiles(files, (file) =>
        chosen()?.remote ? "" : droppedPath(file, uris, bridge.pathForFile(file)),
      );
      if (sorted.paths.length) insert(sorted.paths);
      const room = QUICK_ENTRY_TEXTS - texts().length;
      setTexts((items) => [...items, ...sorted.texts.slice(0, room)]);
      const refused = [...sorted.refused, ...sorted.texts.slice(room).map((item) => item.name)];
      if (refused.length) setNotice(notAttached(refused));
      if (sorted.media.length) attach(await fileAttachments(sorted.media));
    });
  }
  /** Puts paths at the caret, where Undo takes them out again. */
  function insert(paths: string[]) {
    input.focus();
    const words = pathText(paths, "", input.value.slice(0, input.selectionStart), input.value.slice(input.selectionEnd));
    if (document.execCommand("insertText", false, words)) return;
    input.setRangeText(words, input.selectionStart, input.selectionEnd, "end");
    setText(input.value);
    voice.edited(input.value);
  }
  const drop = createFileDrop((files, transfer) => void receive(files, transfer.getData("text/uri-list")));
  async function send() {
    if (!ready()) return;
    voice.cancel();
    setSending(true);
    setProblem("");
    try {
      await bridge.submit({
        id: crypto.randomUUID(),
        text: text().trim(),
        project: chosen()?.id ?? "",
        ...(attachments().length ? { attachments: attachments() } : {}),
        ...(texts().length ? { texts: texts() } : {}),
      });
      setText("");
      setAttachments([]);
      setTexts([]);
      setNotice("");
    } catch (error) {
      setProblem(errorLine(error));
    } finally {
      setSending(false);
    }
  }
  function keys(event: KeyboardEvent) {
    if (event.isComposing) return;
    const plain = !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
    if (matchesShortcut(event, "Mod+O", view().platform)) {
      event.preventDefault();
      if (!event.repeat) void bridge.openMain();
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      if (picking()) pick(false);
      else if (!event.repeat) void bridge.dismiss();
      return;
    }
    if (event.target !== input) return;
    if (picking() && plain) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        move(event.key === "ArrowDown" ? 1 : -1);
        return;
      }
      if (event.key === "Enter" || event.key === "Tab") {
        event.preventDefault();
        choose(cursor());
        return;
      }
    }
    // ⌘Enter sends whichever key was chosen for it, as Enter does by default.
    const mod = (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey;
    if (event.key === "Enter" && (mod || (plain && view().look.sendKey === "enter"))) {
      event.preventDefault();
      if (!event.repeat) void send();
    }
  }
  /** A press on a button is not the end of writing. */
  const keepKeyboard = (event: MouseEvent) => event.preventDefault();

  return (
    <form
      ref={(element) => {
        box = element;
        drop.ref(element);
      }}
      class="quick-entry"
      classList={{ dropping: drop.dragging() }}
      aria-label={t("New chat")}
      onSubmit={(event) => {
        event.preventDefault();
        void send();
      }}
      onKeyDown={keys}
      onPaste={(event) => {
        const pasted = event.clipboardData;
        const files = Array.from(pasted?.files ?? []);
        if (!pasted || !files.length) return;
        event.preventDefault();
        void receive(files, pasted.getData("text/uri-list"));
      }}
      onMouseDown={(event) => {
        if (event.target !== input) keepKeyboard(event);
      }}
    >
      <Show when={attachments().length || texts().length}>
        <div class="quick-entry-files">
          <For each={attachments()}>
            {(item) => (
              <QuickFile
                name={item.name}
                image={item.data.startsWith("data:image/") ? item.data : undefined}
                remove={() => {
                  setAttachments((items) => items.filter((other) => other !== item));
                  input.focus();
                }}
              />
            )}
          </For>
          <For each={texts()}>
            {(item) => (
              <QuickFile
                name={item.name}
                remove={() => {
                  setTexts((items) => items.filter((other) => other !== item));
                  input.focus();
                }}
              />
            )}
          </For>
        </div>
      </Show>
      <textarea
        ref={input}
        rows={1}
        autocorrect="off"
        aria-label={t("Message")}
        aria-controls={picking() ? LIST : undefined}
        aria-activedescendant={picking() ? optionId(cursor()) : undefined}
        placeholder={drop.dragging() ? t("Drop files to attach") : t("Ask Pengby anything…")}
        value={text()}
        onInput={(event) => {
          setText(event.currentTarget.value);
          voice.edited(event.currentTarget.value);
          setPicking(false);
          setNotice("");
          setProblem("");
        }}
        onCompositionStart={() => (composingText = true)}
        onCompositionEnd={() => (composingText = false)}
      />
      <Show when={notice()}>
        <p class="quick-entry-notice" role="status">{notice()}</p>
      </Show>
      <Show when={problem()}>
        <p class="quick-entry-problem" role="alert">{problem()}</p>
      </Show>
      <DictationError voice={voice} />
      <footer>
        <button
          type="button"
          class="quick-entry-attach"
          aria-label={t("Attach files")}
          title={t("Attach files")}
          disabled={!!reading()}
          onClick={() => void bring(async () => void attach(relabelAttachments(await bridge.attach())))}
        >
          <Icon name="attach" size="sm" />
        </button>
        <button
          type="button"
          class="quick-entry-project"
          aria-label={t("Folder for new chat: {name}", { name: name(chosen()) })}
          aria-haspopup="listbox"
          aria-expanded={picking()}
          aria-controls={picking() ? LIST : undefined}
          onClick={() => pick(!picking())}
          onKeyDown={(event) => {
            if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
            event.preventDefault();
            pick();
          }}
        >
          <Icon name={chosen()?.id ? "folder" : "chat"} size="sm" />
          <span>{name(chosen())}</span>
          <Icon name="down" size="xs" />
        </button>
        <button
          type="button"
          class="quick-entry-main"
          title={`${t("Open Pengby")} (${shortcutText("Mod+O", view().platform)})`}
          onClick={() => void bridge.openMain()}
        >
          {t("Open Pengby")}
          <kbd dir="ltr">{shortcutLabel("Mod+O", view().platform)}</kbd>
        </button>
        <DictationButton voice={voice} platform={view().platform} disabled={sending()} />
        <button
          type="submit"
          class="quick-entry-send"
          aria-label={t("Send message")}
          title={`${t("Send message")} (${shortcutText(view().look.sendKey === "enter" ? "Enter" : "Mod+Enter", view().platform)})`}
          disabled={!ready()}
        >
          <Icon name="send" size="sm" />
        </button>
      </footer>
      <Show when={picking()}>
        <div id={LIST} class="quick-entry-projects" role="listbox" aria-label={t("Choose a folder")}>
          <For each={projects()}>
            {(item, index) => (
              <div
                id={optionId(index())}
                role="option"
                aria-selected={cursor() === index()}
                onPointerMove={() => setCursor(index())}
                onClick={() => choose(index())}
              >
                <Icon name={item.id ? "folder" : "chat"} size="sm" />
                <span class="quick-entry-name">{name(item)}</span>
                <Show when={item.detail}>
                  <span class="quick-entry-detail">{item.detail}</span>
                </Show>
                <Show when={item.id === chosen()?.id}>
                  <Icon name="check" size="sm" class="quick-entry-tick" />
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </form>
  );
}

/** A file that goes with the message, and the button that takes it out. */
function QuickFile(props: { name: string; image?: string; remove: () => void }) {
  return (
    <span class="quick-entry-file">
      <Show when={props.image} fallback={<Icon name="file" size="sm" />}>
        <img src={props.image} alt="" />
      </Show>
      <span class="quick-entry-name">{props.name}</span>
      <button
        type="button"
        aria-label={t("Remove {name}", { name: props.name })}
        title={t("Remove {name}", { name: props.name })}
        onClick={props.remove}
      >
        <Icon name="close" size="xs" />
      </button>
    </span>
  );
}
