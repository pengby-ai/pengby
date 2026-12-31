import type { ReviewDraft } from "../review-drafts";
import { t, errorLine } from "./i18n";
import { Select } from "./Select";
import {
  For,
  Show,
  createSignal,
  createEffect,
  createMemo,
  createResource,
  untrack,
  on,
  onMount,
  onCleanup,
} from "solid-js";
import type { FileDiff, ReviewFile } from "@haarness/sdk";
import { diffWordsWithSpace } from "diff";
import { useApp } from "./state";
import { Button, Icon, Empty } from "./ui";
import { cancelled } from "./error-text";
import { ReviewRows } from "./ReviewRows";
import { InlineComment } from "./InlineComment";
import { ReviewCache } from "./review-cache";
import { reviewProblem } from "./review-problem";
import { ReviewThreadCard } from "./ReviewThread";
import {
  answerNote,
  anchorKey,
  lineOn,
  rangeTo,
  readAnchor,
  reviewQuestion,
  targetName,
  type ReviewSide,
  type ReviewTarget,
  type ReviewTurn,
} from "./review-qa";
import {
  askReview,
  closeReviewThread,
  focusReviewThread,
  reviewThread,
  reviewThreads,
} from "./review-threads";
import { shortcutText } from "./search";
import { sessionKey } from "../projects";
import { lines, split, patchText, type DiffLine } from "./diff";
/** A file a step's Show in Review asked for, which the panel selects once
 * its changes are read. */
const [reviewRequest, setReviewRequest] = createSignal<{ connection: string; path: string }>();
export function requestReview(connection: string, path: string) {
  setReviewRequest({ connection, path });
}
/** The changed file (relative to the repository) a step named as it wrote
 * it, relative to the project or absolute: the same path, else the one it
 * ends (a project inside a larger repository). */
function requestedFile(files: FileDiff[], path: string, workspace: string) {
  const root = workspace.replace(/\/+$/, "") + "/";
  const relative = path.startsWith(root) ? path.slice(root.length) : path.replace(/^\.\//, "");
  return (
    files.find((file) => file.file === relative) ??
    files.find((file) => file.file.endsWith("/" + relative))
  );
}
const toTop = (element: HTMLElement | undefined) => {
  if (element) element.scrollTop = 0;
};
export function Review(props: { compact?: boolean } = {}) {
  const app = useApp();
  let root!: HTMLElement;
  const [scroll, setScroll] = createSignal<HTMLElement>();
  const [tree, setTree] = createSignal<HTMLElement>();
  const [filter, setFilter] = createSignal("");
  const [revealFile, setRevealFile] = createSignal<number>();
  const [loading, setLoading] = createSignal(false);
  const [cache, setCache] = createSignal<ReviewCache>();
  const [active, setActive] = createSignal("");
  const [drafts, setDrafts] = createSignal<Record<string, ReviewDraft>>({});
  const [draftsReady, setDraftsReady] = createSignal(false);
  const viewOf = (connection: string | undefined, chat: string) => JSON.stringify([connection, chat, mode()]);
  const scope = () => viewOf(app.state.connection?.id, app.state.selected);
  let draftGeneration = 0;
  let disposed = false;
  onCleanup(() => { disposed = true; draftGeneration++; });
  async function saveDraft(key: string, text: string, from = drafts()[key]?.from) {
    const draft = { id: crypto.randomUUID(), text, ...(from === undefined ? {} : { from }) };
    setDrafts(values => ({ ...values, [key]: draft }));
    await window.haarness.review({ action: "save", scope: scope(), anchor: key, draft });
  }
  const [showFiles, setShowFiles] = createSignal(!props.compact);
  const [mode, setMode] = createSignal("working"),
    [context, setContext] = createSignal(4),
    [files, setFiles] = createSignal<ReviewFile[]>([]),
    [selected, setSelected] = createSignal(""),
    [reviewed, setReviewed] = createSignal<string[]>([]),
    [problem, setProblem] = createSignal(""),
    [all, setAll] = createSignal(false);
  createEffect(
    on(
      scope,
      (owner) => {
        const generation = ++draftGeneration;
        setActive("");
        setDrafts({});
        setDraftsReady(false);
        setReviewed([]);
        void app.run(async () => {
          const saved = await window.haarness.review({ action: "load", scope: owner });
          if (disposed || generation !== draftGeneration) return;
          setDrafts(saved.drafts);
          setDraftsReady(true);
        });
      },
    ),
  );
  let generation = 0;
  onCleanup(() => {
    generation++;
    cache()?.dispose();
  });
  async function refresh() {
    const id = ++generation;
    const source = mode(),
      connection = app.state.connection?.id,
      thread = app.state.selected,
      contextLines = context();
    if (!connection) return;
    cache()?.dispose();
    setCache(undefined);
    setLoading(true);
    setProblem("");
    setFiles([]);
    const read = (summary: boolean, path?: string) =>
      source === "last"
        ? window.haarness.api<ReviewFile[]>(connection, "lastTurnReview", [
            thread,
            { summary, path },
          ])
        : window.haarness.api<ReviewFile[]>(connection, "vcsDiff", [
            { mode: source, context: contextLines, summary, path },
          ]);
    try {
      const data = await read(true);
      if (id !== generation) return;
      const next = new ReviewCache(async (path) =>
        (await read(false, path)).find((file) => file.file === path),
      );
      setCache(next);
      setFiles(data);
      setReviewed((values) =>
        values.filter((path) => data.some((file) => file.file === path)),
      );
      if (!data.some((file) => file.file === selected()))
        setSelected(data[0]?.file ?? "");
      const request = reviewRequest();
      if (request && request.connection === connection) {
        const found = requestedFile(data, request.path, app.state.connection?.workspace ?? "");
        // Not among these changes: the working tree has them.
        if (!found && source !== "working") return void setMode("working");
        setReviewRequest(undefined);
        if (found) chooseFile(found.file);
      }
      toTop(scroll());
    } catch (error) {
      if (id !== generation || cancelled(error)) return;
      setProblem(errorLine(error));
    } finally {
      if (id === generation) setLoading(false);
    }
  }
  const known = () => reviewProblem(problem());
  app.registerSearch("review", () => [
    {
      key: "review-refresh",
      group: "Review actions",
      name: t("Refresh changes"),
      icon: "refresh",
      action: refresh,
    },
    {
      key: "review-layout",
      group: "Review actions",
      name:
        app.state.preferences.diffLayout === "split"
          ? t("Use unified diff")
          : t("Use split diff"),
      keywords: "review layout side by side",
      icon: "diff",
      action: () =>
        app.settings({
          diffLayout:
            app.state.preferences.diffLayout === "split" ? "unified" : "split",
        }),
    },
    ...["working", "branch", "last"].map((value) => ({
      key: "review-source:" + value,
      group: "Review actions",
      name:
        value === "last"
          ? t("Review last turn")
          : value === "branch"
            ? t("Review current branch")
            : t("Review working changes"),
      icon: "diff" as const,
      disabled: value === "last" && !app.state.selected,
      action: () => setMode(value),
    })),
  ]);
  createEffect(() => {
    app.state.connection?.id;
    if (mode() === "last") app.state.selected;
    mode();
    context();
    untrack(() => void refresh());
  });
  // Asked again while open: the step has just written, so read again.
  createEffect(
    on(reviewRequest, (request) => {
      if (request) void refresh();
    }, { defer: true }),
  );
  const filtered = createMemo(() =>
    files().filter((file) =>
      file.file.toLowerCase().includes(filter().toLowerCase()),
    ),
  );
  const shown = createMemo(() =>
    all() ? filtered() : files().filter((file) => file.file === selected()),
  );
  createEffect(
    on([selected, all, filter], () => {
      toTop(scroll());
    }),
  );
  createEffect(
    on(filter, () => {
      toTop(tree());
      setRevealFile(undefined);
    }),
  );
  function chooseFile(path: string) {
    setSelected(path);
    if (all()) setRevealFile(shown().findIndex((file) => file.file === path));
  }
  const anchor = (file: FileDiff, row: DiffLine, side: ReviewSide) =>
    anchorKey({ file: file.file, side, line: lineOn(row, side) ?? 0 });
  /** What the card under `key` is about: its line, or the range ending there. */
  function targetOf(key: string): ReviewTarget | undefined {
    const at = readAnchor(key);
    if (!at) return undefined;
    const asked = reviewThread(scope(), key)?.target;
    return { ...at, from: asked?.from ?? Math.min(drafts()[key]?.from ?? at.line, at.line) };
  }
  /** What a card is about, in its title: the new lines unless it says otherwise. */
  const titleOf = (target: ReviewTarget) =>
    target.side === "updated"
      ? targetName(target)
      : t("{target}, before the change", { target: targetName(target) });
  /** Open the card under `key`; with Shift, over the lines from the open card's to it. */
  function start(key: string, extend?: DiffLine[]) {
    if (!draftsReady()) return;
    const open = active();
    const at = readAnchor(key);
    if (extend && open && at && !reviewThread(scope(), open)) {
      const range = rangeTo(extend, targetOf(open), at);
      const next = anchorKey(range);
      if (range.from < range.line && !reviewThread(scope(), next)) {
        const text = drafts()[open]?.text || drafts()[next]?.text || "";
        // What was typed comes along to the line the range ends at.
        if (next !== open) close(open);
        setActive(next);
        void app.run(() => saveDraft(next, text, range.from));
        root.querySelector<HTMLTextAreaElement>("form.diff-comment textarea")?.focus();
        return;
      }
    }
    if (reviewThread(scope(), key)) return focusReviewThread(scope(), key);
    setActive(key);
    root.querySelector<HTMLTextAreaElement>("form.diff-comment textarea")?.focus();
  }
  /** Side questions need the server's side of `/btw`, and a chat it can ask. */
  const canAsk = () => app.composerCapabilities().btw;
  /** Ask under a line of the diff. The question goes to the chat with the
   * lines and their hunk, and its answer streams into the card. */
  async function ask(rows: DiffLine[], key: string, question: string) {
    const owner = scope();
    const target = targetOf(key);
    const connection = app.state.connection;
    if (!connection || !target) throw new Error("Open project first");
    const row = rows.find((item) => lineOn(item, target.side) === target.line);
    const source = mode();
    const saved = drafts()[key];
    const chat = app.state.selected || (await app.create()).id;
    // A chat made for the question has a view of its own.
    const view = JSON.stringify([connection.id, chat, source]);
    const follows = !!reviewThread(view, key);
    // A server that answers each question on its own needs the lines every time.
    const alone = !connection.info.capabilities.includes("btw.stream.v1");
    const sent = follows && !alone ? question : reviewQuestion(target, rows, question);
    void askReview(view, key, { target, connection: connection.id, chat, code: row?.text ?? "" }, question, sent);
    // The question is in the card now; what was typed meanwhile stays.
    close(key, saved?.id, owner);
    if (!disposed && scope() === view) focusReviewThread(view, key);
  }
  /** Put a question and its answer in the chat's message, and stay here. */
  async function addAnswer(key: string, turn: ReviewTurn) {
    const thread = reviewThread(scope(), key);
    if (!thread) return;
    const draft = sessionKey(thread.connection, thread.chat);
    const text = [app.state.drafts[draft], answerNote(thread.target, turn)].filter(Boolean).join("\n\n");
    app.set("drafts", draft, text);
    await window.haarness.storage("draft:" + thread.connection + ":" + thread.chat, text);
    app.notify(t("Answer added to your message"));
  }
  /** Put a card's questions away, with what is in its box. */
  function dismiss(key: string) {
    closeReviewThread(scope(), key);
    close(key);
    focusLine(key);
  }
  /** Whether the card under `key` is open on the page. */
  const opened = (key: string) => {
    const thread = reviewThread(scope(), key);
    return thread ? !thread.collapsed : active() === key;
  };
  const focusLine = (key: string) =>
    root
      .querySelector<HTMLButtonElement>(`[data-comment-anchor="${CSS.escape(key)}"]`)
      ?.focus({ preventScroll: true });
  function close(key: string, id = drafts()[key]?.id, owner = scope()) {
    if (id) void app.run(() => window.haarness.review({ action: "remove", scope: owner, anchor: key, id }));
    if (disposed || scope() !== owner || (drafts()[key] && drafts()[key].id !== id)) return;
    const current = active() === key;
    if (current) setActive("");
    setDrafts((values) => {
      const next = { ...values };
      delete next[key];
      return next;
    });
    if (current) focusLine(key);
  }
  async function comment(
    file: FileDiff,
    row: DiffLine,
    side: ReviewSide,
    value: string,
  ) {
    const owner = scope();
    const revision = draftGeneration;
    const anchorKey = anchor(file, row, side);
    const about = targetOf(anchorKey);
    const saved = drafts()[anchorKey];
    if (!about || !saved || saved.text.trim() !== value) throw new Error("Review comment changed; try again");
    const connection = app.state.connection?.id;
    if (!connection) throw new Error("Open project first");
    const target = saved.target ?? { connection, thread: app.state.selected || (await app.create()).id };
    const pending = { ...saved, target };
    // Pin retries to the first destination, even after navigation or restart.
    await window.haarness.review({ action: "pin", scope: owner, anchor: anchorKey, draft: pending });
    if (!disposed && scope() === owner && drafts()[anchorKey]?.id === saved.id)
      setDrafts(values => ({ ...values, [anchorKey]: pending }));
    const key = sessionKey(target.connection, target.thread);
    const current = app.state.drafts[key] ?? "";
    const note = `Review comment on ${targetName(about)} (${side}):\n${value}`;
    const result = await window.haarness.review({ action: "deliver", scope: owner, anchor: anchorKey, draft: pending, note, current });
    const latest = app.state.drafts[key] ?? "";
    if (latest === current) app.set("drafts", key, result.text ?? current);
    else {
      // Typing while storage completes must survive the acknowledgement.
      const merged = [latest, note].filter(Boolean).join("\n\n");
      app.set("drafts", key, merged);
      await window.haarness.storage("draft:" + target.connection + ":" + target.thread, merged);
    }
    close(anchorKey, saved.id, owner);
    if (!disposed && (revision === draftGeneration || app.state.selected === target.thread)
      && app.state.connection?.id === target.connection && app.state.selected === target.thread) {
      app.set("panel", "chat");
      app.notify(t("Review comment added to your message"));
    }
  }
  function Comment(props: {
    file: FileDiff;
    row?: DiffLine;
    side: ReviewSide;
    split?: boolean;
    /** The file's rows, whose lines a question is sent with. */
    rows: DiffLine[];
  }) {
    const key = () =>
      props.row ? anchor(props.file, props.row, props.side) : "";
    const thread = () => (props.row ? reviewThread(scope(), key()) : undefined);
    const label = () => {
      const target = targetOf(key());
      return target ? titleOf(target) : "";
    };
    const say = async (value: string) => {
      const { file, row, side } = props;
      if (row) await comment(file, row, side, value);
    };
    const keys = (shortcut: string) => shortcutText(shortcut, app.state.platform);
    return (
      <Show when={props.row && (thread() || active() === key())}>
        <div class="diff-comment-row" classList={{ split: props.split }}>
          <Show
            when={thread()}
            fallback={
              <InlineComment
                label={label()}
                side={props.side}
                value={drafts()[key()]?.text ?? ""}
                placeholder={canAsk() ? t("Ask about this line, or leave a comment…") : undefined}
                onInput={(value) => void app.run(() => saveDraft(key(), value))}
                onCancel={() => close(key())}
                onSubmit={async (value) => {
                  await app.run(() => say(value));
                }}
                ask={
                  canAsk()
                    ? {
                        run: async (value) => {
                          await app.run(() => ask(props.rows, key(), value));
                        },
                        askKeys: keys("Mod+Shift+Enter"),
                        addKeys: keys("Mod+Enter"),
                      }
                    : undefined
                }
              />
            }
          >
            <Thread anchor={key()} rows={props.rows} text={props.row?.text} onComment={say} />
          </Show>
        </div>
      </Show>
    );
  }
  /** The card of the questions asked under `anchor`, whose line reads `text` now. */
  function Thread(props: {
    anchor: string;
    rows: DiffLine[];
    text?: string;
    onComment?: (value: string) => Promise<void>;
  }) {
    return (
      <Show when={reviewThread(scope(), props.anchor)}>
        {(thread) => (
          <ReviewThreadCard
            view={scope()}
            anchor={props.anchor}
            thread={thread()}
            label={titleOf(thread().target)}
            changed={thread().code !== props.text}
            draft={drafts()[props.anchor]?.text ?? ""}
            onDraft={(value) => void app.run(() => saveDraft(props.anchor, value))}
            onAsk={(question) => void app.run(() => ask(props.rows, props.anchor, question))}
            onAddComment={
              props.onComment && (async (value) => void (await app.run(async () => props.onComment?.(value))))
            }
            onAddAnswer={(turn) => addAnswer(props.anchor, turn)}
            onClose={() => dismiss(props.anchor)}
          />
        )}
      </Show>
    );
  }
  function File(props: {
    metadata: FileDiff;
    start: number;
    size: number;
    cache: ReviewCache;
  }) {
    const [data, { refetch }] = createResource(
      () => props.metadata.file,
      (path) => props.cache.load(path),
    );
    const parsed = createMemo(() => {
      const patch = data.error ? undefined : data();
      return patch ? lines(patch) : [];
    });
    const paired = createMemo(() => split(parsed()));
    const shows = (at: ReviewTarget | undefined) => at?.file === props.metadata.file;
    /** The ranges of lines this file's open cards are about. */
    const asked = createMemo(() => {
      const threads = Object.values(reviewThreads(scope())).filter((thread) => !thread.collapsed);
      return [...threads.map((thread) => thread.target), targetOf(active())].filter(
        (at): at is ReviewTarget => !!at && shows(at) && at.from < at.line,
      );
    });
    const isAsked = (row: DiffLine | undefined, side: ReviewSide) => {
      const line = lineOn(row, side);
      return line !== undefined && asked().some((at) => at.side === side && line >= at.from && line <= at.line);
    };
    /** Questions about lines this diff no longer has: above it, not lost. */
    const adrift = createMemo(() =>
      data.error || !data()
        ? []
        : Object.entries(reviewThreads(scope()))
            .filter(
              ([, { target }]) =>
                shows(target) && !parsed().some((row) => lineOn(row, target.side) === target.line),
            )
            .map(([key]) => key),
    );
    const press = (event: MouseEvent, key: string) => start(key, event.shiftKey ? parsed() : undefined);
    // A file added or deleted has one side only: it reads in one column,
    // whatever the layout, instead of beside an empty half.
    const splitLayout = () =>
      app.state.preferences.diffLayout === "split" &&
      !["added", "deleted"].includes(data()?.status ?? props.metadata.status);
    const reveal = createMemo(() => {
      if (!active()) return undefined;
      const [path, side, line] = JSON.parse(active()) as [
        string,
        string,
        number,
      ];
      if (path !== props.metadata.file) return undefined;
      return splitLayout()
        ? paired().findIndex((row) =>
            side === "original"
              ? row.left?.old === line
              : row.right?.line === line,
          )
        : parsed().findIndex((row) =>
            side === "original" ? row.old === line : row.line === line,
          );
    });
    const [offset, setOffset] = createSignal(42);
    let article: HTMLElement | undefined, body: HTMLElement | undefined;
    onMount(() => {
      const update = () => {
        if (article && body)
          setOffset(
            body.getBoundingClientRect().top -
              article.getBoundingClientRect().top,
          );
      };
      const observer = new ResizeObserver(update);
      // Loading resolves after mount; observing the stable wrapper also catches
      // header wrapping and split/unified geometry changes.
      observer.observe(wrapper);
      onCleanup(() => observer.disconnect());
      queueMicrotask(update);
    });
    let wrapper!: HTMLDivElement;
    return (
      <div
        ref={wrapper}
        style={{
          height: data.loading ? `${props.size}px` : undefined,
          overflow: data.loading ? "hidden" : undefined,
        }}
      >
        <Show
          when={!data.error && data()}
          keyed
          fallback={
            <article class="diff-file" data-file={props.metadata.file}>
              <header>
                <strong>{props.metadata.file}</strong>
              </header>
              <p class="notice-inline" role="status">
                {data.loading
                  ? t("Loading changes…")
                  : data.error
                    ? String(data.error)
                    : t("This file no longer has changes. Refresh the review.")}
              </p>
              <Show when={data.error}>
                <button onClick={() => void refetch()}>{t("Retry")}</button>
              </Show>
            </article>
          }
        >
          {(file) => (
            <article
              class="diff-file"
              data-file={file.file}
              ref={(element) => {
                article = element;
              }}
            >
              <header>
                <strong>{file.file}</strong>
                {/* The server's status word (added, deleted, modified, renamed), translated here. */}
                <span class="muted">{t(file.status)}</span>
                <div class="grow" />
                <label>
                  <input
                    type="checkbox"
                    checked={reviewed().includes(file.file)}
                    onChange={(event) =>
                      setReviewed((values) =>
                        event.currentTarget.checked
                          ? [...values, file.file]
                          : values.filter((path) => path !== file.file),
                      )
                    }
                  />
                  {t("Reviewed")}
                </label>
                <Button
                  icon="copy"
                  label={t("Copy patch")}
                  disabled={
                    file.binary ||
                    (!file.patch && file.before == null && file.after == null)
                  }
                  onClick={() => navigator.clipboard.writeText(patchText(file))}
                />
              </header>
              <Show when={file.truncated}>
                <p class="notice-inline">
                  {t("This diff was truncated by the server.")}
                </p>
              </Show>
              <For each={adrift()}>
                {(key) => (
                  <div class="diff-comment-row">
                    <Thread anchor={key} rows={parsed()} />
                  </div>
                )}
              </For>
              <div
                ref={(element) => {
                  body = element;
                }}
              >
                <Show
                  when={!file.binary}
                  fallback={<p class="notice-inline">{t("Binary file changed.")}</p>}
                >
                  <Show
                    when={splitLayout()}
                    fallback={
                      <div class="diff-lines">
                        <ReviewRows
                          items={parsed()}
                          scroll={scroll()}
                          offset={props.start + offset()}
                          estimate={23}
                          reveal={reveal()}
                        >
                          {(row) => (
                            <Show
                              when={row.kind !== "hunk"}
                              fallback={<div class="diff-hunk">{row.text}</div>}
                            >
                              <>
                                <div
                                  class={"diff-line " + row.kind}
                                  classList={{
                                    asked: isAsked(row, row.kind === "remove" ? "original" : "updated"),
                                  }}
                                  onDblClick={() =>
                                    start(
                                      anchor(
                                        file,
                                        row,
                                        row.kind === "remove"
                                          ? "original"
                                          : "updated",
                                      ),
                                    )
                                  }
                                >
                                  <button
                                    aria-label={t("Comment on {file} line {line}", { file: file.file, line: row.line ?? row.old ?? 0 })}
                                    data-comment-anchor={anchor(
                                      file,
                                      row,
                                      row.kind === "remove"
                                        ? "original"
                                        : "updated",
                                    )}
                                    aria-expanded={opened(
                                      anchor(
                                        file,
                                        row,
                                        row.kind === "remove"
                                          ? "original"
                                          : "updated",
                                      ),
                                    )}
                                    title={t("Shift+click another line to include the lines between")}
                                    onMouseDown={keepSelection}
                                    onClick={(event) =>
                                      press(
                                        event,
                                        anchor(
                                          file,
                                          row,
                                          row.kind === "remove"
                                            ? "original"
                                            : "updated",
                                        ),
                                      )
                                    }
                                  >
                                    +
                                  </button>
                                  <span class="line-number">
                                    {row.old ?? ""}
                                  </span>
                                  <span class="line-number">
                                    {row.line ?? ""}
                                  </span>
                                  <code>
                                    {row.kind === "add"
                                      ? "+"
                                      : row.kind === "remove"
                                        ? "−"
                                        : " "}
                                    {row.text || " "}
                                  </code>
                                </div>
                                <Comment
                                  file={file}
                                  rows={parsed()}
                                  row={row}
                                  side={
                                    row.kind === "remove"
                                      ? "original"
                                      : "updated"
                                  }
                                />
                                <Show when={row.kind === "context"}>
                                  <Comment
                                    file={file}
                                    rows={parsed()}
                                    row={row}
                                    side="original"
                                  />
                                </Show>
                              </>
                            </Show>
                          )}
                        </ReviewRows>
                      </div>
                    }
                  >
                    <div class="diff-split">
                      <ReviewRows
                        items={paired()}
                        scroll={scroll()}
                        offset={props.start + offset()}
                        estimate={23}
                        reveal={reveal()}
                      >
                        {(row) => (
                          <Show
                            when={!row.hunk}
                            fallback={<div class="diff-hunk">{row.hunk}</div>}
                          >
                            <>
                              <div class="split-row">
                                <DiffCell
                                  row={row.left}
                                  other={row.right}
                                  side="left"
                                  anchor={
                                    row.left &&
                                    anchor(file, row.left, "original")
                                  }
                                  active={
                                    !!row.left &&
                                    opened(anchor(file, row.left, "original"))
                                  }
                                  asked={isAsked(row.left, "original")}
                                  comment={(item, event) =>
                                    press(event, anchor(file, item, "original"))
                                  }
                                />
                                <DiffCell
                                  row={row.right}
                                  other={row.left}
                                  side="right"
                                  anchor={
                                    row.right &&
                                    anchor(file, row.right, "updated")
                                  }
                                  active={
                                    !!row.right &&
                                    opened(anchor(file, row.right, "updated"))
                                  }
                                  asked={isAsked(row.right, "updated")}
                                  comment={(item, event) =>
                                    press(event, anchor(file, item, "updated"))
                                  }
                                />
                              </div>
                              <Comment
                                file={file}
                                rows={parsed()}
                                row={row.left}
                                side="original"
                                split
                              />
                              <Comment
                                file={file}
                                rows={parsed()}
                                row={row.right}
                                side="updated"
                                split
                              />
                            </>
                          </Show>
                        )}
                      </ReviewRows>
                    </div>
                  </Show>
                </Show>
              </div>
            </article>
          )}
        </Show>
      </div>
    );
  }
  return (
    <section ref={root} class="review">
      {/* Keep refresh/source controls available after a transient read failure. */}
      <Show when={known() !== "repository"}>
        <div class="panel-toolbar">
          <Button
            icon="filter"
            label={t("Toggle changed files")}
            active={showFiles()}
            onClick={() => setShowFiles((value) => !value)}
          />
          <span class="diff-totals">
            <span class="added">
              +{files().reduce((n, file) => n + file.additions, 0)}
            </span>
            <span class="removed">
              −{files().reduce((n, file) => n + file.deletions, 0)}
            </span>
            <span class="muted">
              {t(files().length === 1 ? "{count} file" : "{count} files", { count: files().length })}
            </span>
            {/* The sums leave out files too large to count: a quiet mark
                says how many, so the controls beside it keep their row. */}
            <Show when={files().filter((file) => file.uncounted).length}>
              {(count) => {
                const label = () => t("{count} not counted", { count: count() });
                return (
                  <span class="uncounted-mark" role="img" aria-label={label()} title={label()}>
                    <Icon name="info" size="xs" />
                  </span>
                );
              }}
            </Show>
          </span>
          {/* The view controls move to a second row together when the panel is
              too narrow, so refresh never wraps onto a row of its own. */}
          <div class="review-view">
            <Select
              class="pill-select"
              aria-label={t("Diff source")}
              value={mode()}
              onChange={(value) => setMode(value)}
              options={[
                { value: "working", label: t("Working tree") },
                { value: "branch", label: t("Current branch") },
                {
                  value: "last",
                  label: t("Last turn"),
                  disabled: !app.state.selected,
                },
              ]}
            />
            <Select
              class="pill-select"
              aria-label={t("Diff layout")}
              value={app.state.preferences.diffLayout}
              onChange={(value) =>
                app.run(() =>
                  app.settings({ diffLayout: value as "split" | "unified" }),
                )
              }
              options={[
                { value: "split", label: t("Split") },
                { value: "unified", label: t("Unified") },
              ]}
            />
            <Select
              class="pill-select"
              aria-label={t("Context lines")}
              value={context()}
              onChange={(value) => setContext(Number(value))}
              options={[
                { value: 4, label: t("{count} lines", { count: 4 }) },
                { value: 12, label: t("{count} lines", { count: 12 }) },
                { value: 50, label: t("{count} lines", { count: 50 }) },
                { value: 10000, label: t("Full file") },
              ]}
            />
            <Button
              icon="refresh"
              label={t("Refresh changes")}
              onClick={() => void refresh()}
            />
          </div>
        </div>
      </Show>
      <div class="file-workspace">
        <aside
          class="file-tree review-tree"
          style={{ display: showFiles() ? "flex" : "none" }}
        >
          <label class="check-label diff-all">
            <input
              type="checkbox"
              checked={all()}
              onChange={(event) => {
                setRevealFile(undefined);
                setAll(event.currentTarget.checked);
              }}
            />
            {t("Show every file at once")}
          </label>
          <input
            type="search"
            class="review-filter"
            aria-label={t("Filter changed files")}
            placeholder={t("Filter changed files")}
            value={filter()}
            onInput={(event) => setFilter(event.currentTarget.value)}
          />
          <Show when={showFiles()}>
            <div
              class="review-file-list"
              ref={(element) => queueMicrotask(() => setTree(element))}
            >
              <ReviewRows
                items={filtered()}
                scroll={tree()}
                estimate={28}
                itemKey={(file) => file.file}
              >
                {(file) => (
                  <button
                    class="file-entry"
                    classList={{ selected: selected() === file.file }}
                    onClick={() => chooseFile(file.file)}
                  >
                    <Icon
                      name={reviewed().includes(file.file) ? "check" : "file"}
                      size="sm"
                    />
                    <span title={file.file}>{file.file}</span>
                    <Show
                      when={!file.uncounted}
                      fallback={<span class="uncounted">{t("too large to count")}</span>}
                    >
                      <span class="added">+{file.additions}</span>
                      <span class="removed">−{file.deletions}</span>
                    </Show>
                  </button>
                )}
              </ReviewRows>
            </div>
          </Show>
        </aside>
        <div
          class="diff-content"
          ref={(element) => queueMicrotask(() => setScroll(element))}
        >
          <Show
            when={files().length}
            fallback={
              <Show
                when={!loading()}
                fallback={
                  <p class="notice-inline" role="status">
                    {t("Loading changed files…")}
                  </p>
                }
              >
                <Show
                  when={problem()}
                  fallback={
                    <Empty
                      title={t("A clean slate.")}
                      detail={t("No changes in this view. Changes made by you or Pengby will appear here.")}
                    />
                  }
                >
                  <Show
                    when={known()}
                    fallback={
                      <Empty
                        title={t("Changes are unavailable.")}
                        detail={problem()}
                      />
                    }
                  >
                    <Empty
                      title={
                        known() === "download"
                          ? t("Review needs files this clone hasn’t downloaded yet.")
                          : t("This folder isn’t a Git repository.")
                      }
                      detail={
                        known() === "download"
                          ? t("Project configuration isn’t trusted, so Review doesn’t download them. Run git backfill (Git 2.49 or later), then check again.")
                          : t("Review compares your working tree against version control. Initialise a repository to see changes here.")
                      }
                    >
                      <button onClick={() => void refresh()}>
                        {t("Check again")}
                      </button>
                    </Empty>
                  </Show>
                </Show>
              </Show>
            }
          >
            <Show when={cache()} keyed>
              {(current) => (
                <ReviewRows
                  items={shown()}
                  scroll={scroll()}
                  estimate={180}
                  itemKey={(file) => file.file}
                  reveal={revealFile()}
                >
                  {(file, start, size) => (
                    <File
                      metadata={file}
                      start={start()}
                      size={size()}
                      cache={current}
                    />
                  )}
                </ReviewRows>
              )}
            </Show>
          </Show>
        </div>
      </div>
    </section>
  );
}
/** Shift+click on a + picks lines; it must not also select the page's text. */
const keepSelection = (event: MouseEvent) => {
  if (event.shiftKey) event.preventDefault();
};
function DiffCell(props: {
  row?: DiffLine;
  other?: DiffLine;
  side: string;
  anchor?: string;
  active: boolean;
  /** One of the lines an open card is about. */
  asked: boolean;
  comment: (row: DiffLine, event: MouseEvent) => void;
}) {
  const words = createMemo(() => {
    if (
      !props.row ||
      !props.other ||
      props.row.kind === "context" ||
      props.row.text.length + props.other.text.length > 4096
    )
      return null;
    return diffWordsWithSpace(
      props.side === "left" ? props.row.text : props.other.text,
      props.side === "left" ? props.other.text : props.row.text,
    ).filter((part) => (props.side === "left" ? !part.added : !part.removed));
  });
  return (
    <div
      class={"diff-cell " + (props.row?.kind ?? "blank")}
      classList={{ asked: props.asked }}
      onDblClick={(event) => props.row && props.comment(props.row, event)}
    >
      <button
        aria-label={t(props.side === "left" ? "Comment on original line {line}" : "Comment on updated line {line}", {
          line: (props.side === "left" ? props.row?.old : props.row?.line) ?? "",
        })}
        data-comment-anchor={props.anchor}
        aria-expanded={props.active}
        disabled={!props.row}
        title={props.row && t("Shift+click another line to include the lines between")}
        onMouseDown={keepSelection}
        onClick={(event) => props.row && props.comment(props.row, event)}
      >
        +
      </button>
      <span class="line-number">
        {props.side === "left" ? props.row?.old : props.row?.line}
      </span>
      <code>
        <Show when={words()} fallback={props.row?.text ?? " "}>
          <For each={words()}>
            {(word) => (
              <span classList={{ "word-change": word.added || word.removed }}>
                {word.value}
              </span>
            )}
          </For>
        </Show>
      </code>
    </div>
  );
}
