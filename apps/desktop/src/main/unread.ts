import type { FinishedTurn, UnreadChat } from "../activity";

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
  const marks = new Map<string, Omit<UnreadChat, "key">>();
  if (Array.isArray(options.saved))
    for (const item of options.saved as Partial<UnreadChat>[])
      if (typeof item?.key === "string" && (item.by === "person" || item.by === "finish")) 
        marks.set(item.key, { by: item.by, ...(finishedTurn(item.finish) ? { finish: item.finish } : {}) });
  /** The chat each window shows, and whether the person is in that window. */
  const views = new Map<number, { key?: string; focused: boolean }>();
  const finishing = new Map<string, { timer: ReturnType<typeof setTimeout>; finish?: FinishedTurn }>();

  const list = (): UnreadChat[] => [...marks].map(([key, mark]) => ({ key, ...mark }));
  const settle = () => {
    while (marks.size > KEPT) marks.delete(marks.keys().next().value!);
    options.save(list());
    options.changed();
  };
  const drop = (key: string | undefined, only?: UnreadChat["by"]) => {
    if (!key || !marks.has(key) || (only && marks.get(key)!.by !== only)) return;
    marks.delete(key);
    settle();
  };
  const stopWaiting = (key: string) => {
    const held = finishing.get(key);
    if (held) cancel(held.timer);
    finishing.delete(key);
  };
  const seen = (key: string) => [...views.values()].some((view) => view.focused && view.key === key);

  return {
    list,
    /** The person asks to come back to it, also while it is open. */
    mark(key: string) {
      marks.delete(key);
      marks.set(key, { by: "person" });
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
    /** `finish` says how it ended, for the lists that name it. */
    finished(key: string, finish?: FinishedTurn) {
      stopWaiting(key);
      const held: { timer?: ReturnType<typeof setTimeout>; finish?: FinishedTurn } = { finish };
      const timer = schedule(() => {
        finishing.delete(key);
        if (seen(key) || marks.has(key)) return;
        marks.set(key, { by: "finish", ...(held.finish ? { finish: held.finish } : {}) });
        settle();
      }, FINISHED_AFTER_MS);
      (timer as { unref?: () => void }).unref?.();
      held.timer = timer;
      finishing.set(key, held as { timer: typeof timer; finish?: FinishedTurn });
    },
    /** A finished chat's name, which takes a moment to read. */
    describe(key: string, words: Pick<FinishedTurn, "title" | "project">) {
      const held = finishing.get(key);
      if (held?.finish) held.finish = { ...held.finish, ...words };
      const mark = marks.get(key);
      if (!mark?.finish) return;
      mark.finish = { ...mark.finish, ...words };
      settle();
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

/** Whether a saved mark says how its chat finished. */
const finishedTurn = (value: unknown): value is FinishedTurn => {
  const finish = value as Partial<FinishedTurn> | undefined;
  return typeof finish?.at === "string" && typeof finish.failed === "boolean";
};
