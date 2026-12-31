import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import type { TrayBridge, TrayView, WaitingRequest } from "../activity";
import { applyAppearance } from "./appearance";
import { ApprovalText } from "./ApprovalText";
import { chatTitle } from "./chat-title";
import { applyLanguage, errorLine, language, t } from "./i18n";
import { Icon } from "./icons";
import { quickApproval } from "./quick-approval";
import { relativeAge } from "./relative-age";
import { SpelledOut } from "./SpelledOut";
import { changeRows } from "./transcript";
import { turnsDirection } from "./display-text";

declare global {
  interface Window {
    tray: TrayBridge;
  }
}

/**
 * The menu bar's panel: what waits for the person, each with its answer, and
 * the chats at work. An approval is allowed here only when the panel shows
 * everything there is to weigh; one with more to it is opened in its chat.
 */
export function TrayPanel() {
  const bridge = window.tray;
  const systemTheme = matchMedia("(prefers-color-scheme: dark)");
  const [view, setView] = createSignal<TrayView>();
  const [time, setTime] = createSignal(Date.now());
  let panel!: HTMLElement;

  const draw = () => {
    const look = view()?.look;
    if (!look) return;
    applyAppearance(look, systemTheme.matches);
    applyLanguage(look.language);
  };
  systemTheme.addEventListener("change", draw);
  onCleanup(() => systemTheme.removeEventListener("change", draw));
  onCleanup(
    bridge.onEvent((event) => {
      setTime(Date.now());
      setView(event.view);
      draw();
      document.documentElement.dataset.platform = event.view.platform;
      document.documentElement.style.setProperty("--room", event.view.room + "px");
    }),
  );
  onMount(() => {
    const size = new ResizeObserver(() => void bridge.resize(panel.getBoundingClientRect().height));
    size.observe(panel);
    const tick = setInterval(() => setTime(Date.now()), 20_000);
    const keys = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      void bridge.dismiss();
    };
    document.addEventListener("keydown", keys);
    onCleanup(() => {
      size.disconnect();
      clearInterval(tick);
      document.removeEventListener("keydown", keys);
    });
    void bridge.loaded();
  });

  const waiting = () => view()?.waiting ?? [];
  const working = () => view()?.working ?? [];
  /** Requests by their id, so a card keeps its place and its error while
   * others come and go. */
  const byId = createMemo(() => new Map(waiting().map((item) => [item.connection + "\n" + item.id, item])));
  const keys = createMemo(() => [...byId().keys()], [] as string[], {
    equals: (a, b) => a.length === b.length && a.every((key, index) => key === b[index]),
  });
  // The panel itself takes the keyboard, as it opens and when an answered
  // request's card goes: Tab leads on from there, and a stray Enter does nothing.
  createEffect(
    on(keys, () => {
      queueMicrotask(() => {
        if (document.activeElement && document.activeElement !== document.body) return;
        panel.focus({ preventScroll: true });
      });
    }),
  );

  return (
    <main class="tray-panel" ref={panel} tabIndex={-1} aria-label="Pengby">
      <header>
        <h1>{waiting().length ? t("Waiting for you") : t("Nothing is waiting")}</h1>
        <Show when={waiting().length > 1}>
          <span class="tray-count">{waiting().length}</span>
        </Show>
        <button type="button" class="tray-quiet" onClick={() => void bridge.openMain()}>
          {t("Open Pengby")}
        </button>
      </header>
      <Show when={waiting().length || working().length}>
        <div class="tray-list">
          <For each={keys()}>
            {(key) => <Show when={byId().get(key)}>{(item) => <Request item={item()} time={time()} />}</Show>}
          </For>
          <Show when={working().length}>
            <section class="tray-working" aria-label={t("Working now")}>
              <h2>{t("Working now")}</h2>
              <For each={working()}>
                {(chat) => (
                  <button
                    type="button"
                    disabled={!chat.thread}
                    onClick={() => void bridge.open({ connection: chat.connection, thread: chat.thread })}
                  >
                    <span class="session-status running" aria-hidden="true" />
                    <span class="tray-title">{chatTitle(chat.title)}</span>
                    <small>{chat.project}</small>
                  </button>
                )}
              </For>
            </section>
          </Show>
        </div>
      </Show>
    </main>
  );
}

function Request(props: { item: WaitingRequest; time: number }) {
  const bridge = window.tray;
  const [sent, setSent] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const approval = createMemo(() => props.item.permission && quickApproval(props.item.permission));
  const chat = () => chatTitle(props.item.title);
  async function answer(allow: boolean) {
    if (sent()) return;
    setSent(true);
    setProblem("");
    try {
      await bridge.answer(props.item.connection, props.item.id, allow);
    } catch (error) {
      setSent(false);
      setProblem(errorLine(error));
    }
  }
  const open = () => void bridge.open({ connection: props.item.connection, thread: props.item.thread });
  return (
    <article class="tray-request" aria-label={chat()}>
      <p class="tray-where">
        <span class="tray-title">{chat()}</span>
        <small>{props.item.project}</small>
        <time>{relativeAge(props.item.createdAt, props.time, language(), t("now"))}</time>
      </p>
      <Show
        when={approval()}
        fallback={
          <>
            <h2>{t("Needs an answer")}</h2>
            <p class="tray-words" dir="auto">{props.item.prompt}</p>
          </>
        }
      >
        {(request) => (
          <>
            <h2>{t(request().title, { engine: request().engine })}</h2>
            <Show when={request().subject}>
              <pre class="tray-subject">
                <ApprovalText text={request().subject} cut />
              </pre>
            </Show>
            <Show when={request().whole}>
              <For each={request().changes}>
                {(change) => (
                  <div class="tray-change">
                    <For each={changeRows(change)}>
                      {(row) => (
                        <div class={"diff-line " + row.kind}>
                          <span class="diff-sign">{row.kind === "add" ? "+" : row.kind === "remove" ? "−" : " "}</span>
                          <code>
                            <SpelledOut text={row.text || " "} shows={turnsDirection} />
                          </code>
                        </div>
                      )}
                    </For>
                  </div>
                )}
              </For>
            </Show>
            <Show when={request().reason}>
              <p class="tray-words">
                <ApprovalText text={request().reason!} />
              </p>
            </Show>
            <Show when={!request().whole}>
              <p class="tray-note">{t("There is more to this request. Open the chat to see it before you allow it.")}</p>
            </Show>
          </>
        )}
      </Show>
      <Show when={problem()}>
        <p class="error" role="alert">{problem()}</p>
      </Show>
      <footer>
        <button type="button" class="tray-quiet" onClick={open}>
          <Icon name="chat" size="sm" />
          {t("Open chat")}
        </button>
        <Show when={approval()}>
          {(request) => (
            <>
              <button type="button" disabled={sent()} onClick={() => void answer(false)}>
                {t("Deny")}
              </button>
              <Show when={request().whole}>
                <button type="button" class="primary" disabled={sent()} onClick={() => void answer(true)}>
                  {t("Allow once")}
                </button>
              </Show>
            </>
          )}
        </Show>
      </footer>
    </article>
  );
}
