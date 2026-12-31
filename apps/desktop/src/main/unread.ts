import type { UnreadChat } from "../activity";

/** The next queued message starts a turn moments after the last one ends; a
 * chat has finished only once that has not happened. */
const FINISHED_AFTER_MS = 600;
/** Marks kept at most; the oldest go first. */
const KEPT = 500;

/**
 * The chats with something the person has not looked at: those that finished
 * while they were elsewhere, and those they marked themselves. Looking at a
 * chat takes its mark off. One keeper for every window, so a chat read in one
 * is read in all, and the marks outlive a restart.
 */
export function createUnread(options: {
  /** What was kept last time, as it was saved. */
  saved: unknown;
  save: (marks: UnreadChat[]) => void;
  changed: () => void;
  schedule?: (run: () => void, ms: number) => ReturnType<typeof setTimeout>;
  cancel?: (timer: ReturnType<typeof setTimeout>) => void;
}) {
  const schedule = options.schedule ?? setTimeout;
  const cancel = options.cancel ?? clearTimeout;
  const marks = new Map<string, UnreadChat["by"]>();
  if (Array.isArray(options.saved))
    for (const item of options.saved as Partial<UnreadChat>[])
      if (typeof item?.key === "string" && (item.by === "person" || item.by === "finish")) marks.set(item.key, item.by);
  /** The chat each window shows, and whether the person is in that window. */
  const views = new Map<number, { key?: string; focused: boolean }>();
  const finishing = new Map<string, ReturnType<typeof setTimeout>>();

  const list = (): UnreadChat[] => [...marks].map(([key, by]) => ({ key, by }));
  const settle = () => {
    while (marks.size > KEPT) marks.delete(marks.keys().next().value!);
    options.save(list());
    options.changed();
  };
  const drop = (key: string | undefined, only?: UnreadChat["by"]) => {
    if (!key || !marks.has(key) || (only && marks.get(key) !== only)) return;
    marks.delete(key);
    settle();
  };
  const stopWaiting = (key: string) => {
    const timer = finishing.get(key);
    if (timer !== undefined) cancel(timer);
    finishing.delete(key);
  };
  const seen = (key: string) => [...views.values()].some((view) => view.focused && view.key === key);

  return {
    list,
    /** The person asks to come back to it, also while it is open. */
    mark(key: string) {
      marks.delete(key);
      marks.set(key, "person");
      settle();
    },
    read(key: string) {
      stopWaiting(key);
      drop(key);
    },
    /** A window shows another chat (or none): opening one reads it. */
    show(window: number, key: string | undefined) {
      const view = views.get(window) ?? { focused: false };
      const moved = view.key !== key;
      views.set(window, { ...view, key });
      if (moved) drop(key);
    },
    /** The person came to a window or left it. What finished in its chat
     * while they were away is read now; what they marked there stays. */
    focus(window: number, focused: boolean) {
      const view = { ...(views.get(window) ?? {}), focused };
      views.set(window, view);
      if (focused) drop(view.key, "finish");
    },
    closed: (window: number) => void views.delete(window),
    /** The chat works again, so nothing in it is finished. */
    started(key: string) {
      stopWaiting(key);
      drop(key);
    },
    finished(key: string) {
      stopWaiting(key);
      const timer = schedule(() => {
        finishing.delete(key);
        if (seen(key) || marks.has(key)) return;
        marks.set(key, "finish");
        settle();
      }, FINISHED_AFTER_MS);
      (timer as { unref?: () => void }).unref?.();
      finishing.set(key, timer);
    },
    /** A project left Pengby: its chats have no row to carry a mark. */
    forget(belongs: (key: string) => boolean) {
      const gone = [...marks.keys()].filter(belongs);
      if (!gone.length) return;
      for (const key of gone) marks.delete(key);
      settle();
    },
  };
}
