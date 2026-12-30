import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import {
  quickEntryScale,
  type QuickEntryBridge,
  type QuickEntryLook,
  type QuickEntryProject,
  type QuickEntryView,
} from "../quick-entry";
import { applyAppearance } from "./appearance";
import { applyLanguage, t } from "./i18n";
import { Icon } from "./icons";
import { matchesShortcut, shortcutLabel, shortcutText } from "./search";

declare global {
  interface Window {
    quickEntry: QuickEntryBridge;
  }
}

const LIST = "quick-entry-projects";

/**
 * The whole page of Quick Entry's window: a message box, the project its chat
 * starts in, and Send. The keyboard never leaves the message box for the
 * mouse: the project list is worked from there, and anything typed is always
 * part of the message. Put away, it keeps an unsent message.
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
  let box!: HTMLFormElement;
  let input!: HTMLTextAreaElement;

  const projects = () => view().projects;
  const chosen = () => projects().find((item) => item.id === project()) ?? projects()[0];
  const name = (item?: QuickEntryProject) => item?.label || t("No folder");
  const optionId = (index: number) => LIST + "-" + index;
  const ready = () => !!text().trim() && !sending();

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
      const kept = text().trim() ? project() : undefined;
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
  async function send() {
    if (!ready()) return;
    setSending(true);
    try {
      await bridge.submit({ id: crypto.randomUUID(), text: text().trim(), project: chosen()?.id ?? "" });
      setText("");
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
      ref={box}
      class="quick-entry"
      aria-label={t("New chat")}
      onSubmit={(event) => {
        event.preventDefault();
        void send();
      }}
      onKeyDown={keys}
      onMouseDown={(event) => {
        if (event.target !== input) keepKeyboard(event);
      }}
    >
      <textarea
        ref={input}
        rows={1}
        autocorrect="off"
        aria-label={t("Message")}
        aria-controls={picking() ? LIST : undefined}
        aria-activedescendant={picking() ? optionId(cursor()) : undefined}
        placeholder={t("Ask Pengby anything…")}
        value={text()}
        onInput={(event) => {
          setText(event.currentTarget.value);
          setPicking(false);
        }}
      />
      <footer>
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
