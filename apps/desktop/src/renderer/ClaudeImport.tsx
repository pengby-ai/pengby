import { For, Show, createEffect, createMemo, createResource, createSignal, on, onMount } from "solid-js";
import type { ClaudeChat, Connection } from "../shared";
import { errorText, errorTextLine } from "./error-text";
import { t } from "./i18n";
import { matchingChats } from "./claude-chats";
import { Segmented } from "./Segmented";
import { useApp } from "./state";
import { shortPath } from "./transcript";
import { Button, Icon, ago, dismissOnBackdrop } from "./ui";
import "./claude-import.css";

const PAGE = 60;
type Place = "here" | "other";

/** The chats Claude Code keeps on this computer, to go on with one of them in Pengby. */
export function ClaudeImport(props: { connection: Connection; close: () => void }) {
  const app = useApp();
  const connection = props.connection;
  let dialog!: HTMLDialogElement;
  let list!: HTMLDivElement;
  const [chats] = createResource(() => window.haarness.claudeChats(connection.id));
  const [picked, setPicked] = createSignal<Place>();
  const [query, setQuery] = createSignal("");
  const [shown, setShown] = createSignal(PAGE);
  const [bringing, setBringing] = createSignal("");
  const [failure, setFailure] = createSignal("");
  const found = createMemo(() => (chats.error ? [] : (chats.latest ?? [])));
  // This project's chats, or everything else when it has none.
  const place = (): Place => picked() ?? (chats.loading || found().some((chat) => chat.here) ? "here" : "other");
  const matches = createMemo(() => matchingChats(found().filter((chat) => chat.here === (place() === "here")), query()));
  const elsewhere = createMemo(() =>
    query().trim() ? matchingChats(found().filter((chat) => chat.here !== (place() === "here")), query()).length : 0,
  );
  const brought = (chat: ClaudeChat) => app.state.threads.some((thread) => thread.id === chat.thread);
  onMount(() => {
    dialog.showModal();
    dialog.querySelector("input")?.focus();
  });
  createEffect(on([place, query], () => setShown(PAGE), { defer: true }));
  createEffect(on(() => app.state.connection?.id, (id) => id !== connection.id && close(), { defer: true }));
  const close = () => {
    if (dialog.open) dialog.close();
    props.close();
  };
  async function bring(chat: ClaudeChat) {
    if (bringing()) return;
    setBringing(chat.id);
    setFailure("");
    try {
      const { thread, change } = await window.haarness.importClaudeChat(connection.id, chat.id);
      if (app.state.connection?.id !== connection.id) return;
      await app.refresh();
      close();
      await app.choose(thread);
      app.notify(
        change === "new"
          ? t("Imported from Claude Code")
          : change === "more"
            ? t("Brought in what was new")
            : t("Already imported, so it was opened"),
      );
    } catch (error) {
      setFailure(errorTextLine(errorText(error)));
    } finally {
      setBringing("");
    }
  }
  const move = (event: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (!step) return;
    const rows = [...list.querySelectorAll<HTMLElement>("button")];
    const next = rows.indexOf(document.activeElement as HTMLElement) + step;
    event.preventDefault();
    if (next < 0) dialog.querySelector("input")?.focus();
    else rows[Math.min(next, rows.length - 1)]?.focus();
  };
  return (
    <dialog
      ref={dialog}
      class="dialog claude-import"
      aria-label={t("Import from Claude Code")}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
      {...dismissOnBackdrop(close)}
    >
      <header>
        <div>
          <h2>{t("Import from Claude Code")}</h2>
          <p class="muted">
            {t("Pick a chat to go on with it in {project}. Claude Code’s own copy is only read, never changed.", {
              project: connection.project?.name ?? connection.label,
            })}
          </p>
        </div>
        <Button icon="close" label={t("Close")} onClick={close} />
      </header>
      <div class="claude-import-tools">
        <label class="claude-import-search">
          <Icon name="search" size="sm" />
          <input
            type="search"
            aria-label={t("Search Claude Code chats")}
            placeholder={t("Search by title, project or branch")}
            value={query()}
            onInput={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.isComposing && matches().length) void bring(matches()[0]);
              else move(event);
            }}
          />
        </label>
        <Segmented
          label={t("Project")}
          options={[
            { value: "here", label: t("This project") },
            { value: "other", label: t("Other projects") },
          ]}
          value={place()}
          onChange={setPicked}
        />
      </div>
      <Show when={failure()}>
        <p class="claude-import-failure" role="alert">{failure()}</p>
      </Show>
      <div ref={list} class="claude-import-list" role="group" aria-label={t("Claude Code chats")} aria-busy={chats.loading} onKeyDown={move}>
        <For
          each={matches().slice(0, shown())}
          fallback={
            <p class="muted claude-import-none" role="status">
              {chats.loading
                ? t("Looking for chats…")
                : chats.error
                  ? errorTextLine(errorText(chats.error))
                  : !found().length
                    ? t("Claude Code has no chats on this computer.")
                    : query().trim()
                      ? t("No chat matches.")
                      : t("Claude Code has no chats for this project.")}
              <Show when={!chats.loading && elsewhere() > 0}>
                {" "}
                <button type="button" class="settings-link" onClick={() => setPicked(place() === "here" ? "other" : "here")}>
                  {place() === "here" ? t("Look in other projects") : t("Look in this project")}
                </button>
              </Show>
            </p>
          }
        >
          {(chat) => (
            <button
              type="button"
              class="claude-import-row"
              disabled={!!bringing() && bringing() !== chat.id}
              aria-busy={bringing() === chat.id}
              title={chat.folder}
              onClick={() => void bring(chat)}
            >
              <span class="claude-import-title" dir="auto">{chat.title}</span>
              <small>
                <span dir="auto">{place() === "here" ? shortPath(chat.folder, 1) : chat.project}</span>
                <Show when={chat.branch && chat.branch !== "HEAD"}>
                  <span class="claude-import-branch" dir="auto">
                    <Icon name="branch" size="xs" />
                    {chat.branch}
                  </span>
                </Show>
                <Show when={brought(chat)}>
                  <span class="claude-import-done">{t("Already here")}</span>
                </Show>
              </small>
              <time dateTime={chat.updatedAt}>{bringing() === chat.id ? t("Bringing it over…") : ago(chat.updatedAt)}</time>
            </button>
          )}
        </For>
        <Show when={matches().length > shown()}>
          <button type="button" class="claude-import-more" onClick={() => setShown((count) => count + PAGE)}>
            {t("Show more")}
          </button>
        </Show>
      </div>
    </dialog>
  );
}
