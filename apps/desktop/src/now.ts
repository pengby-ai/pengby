import type { FinishedChat, NowView, UnreadChat, WaitingRequest, WorkingChat } from "./activity";
import { atWork } from "./tray-panel";

/** Finished chats listed at most; the rest stay marked in the sidebar. */
const FINISHED = 50;

/** The chat a `sessionKey` names, or nothing for one that is not a key. */
export function chatOf(key: string) {
  try {
    const value = JSON.parse(key) as unknown;
    if (!Array.isArray(value) || value.length !== 2 || value.some((part) => typeof part !== "string" || !part)) return;
    return { connection: value[0] as string, thread: value[1] as string };
  } catch {
    return;
  }
}

/**
 * The Now page: who waits for the person (the longest first), who works (the
 * one that began last first) and who finished unseen (the latest first). A
 * chat is in one list only: what it waits for goes before what it does, and
 * one that works again has not finished.
 */
export function nowView(waiting: WaitingRequest[], working: WorkingChat[], unread: UnreadChat[]): NowView {
  const place = (item: { connection: string; thread: string }) => item.connection + "\n" + item.thread;
  const busy = new Set([...waiting, ...working].map(place));
  const finished = unread
    .flatMap((mark): FinishedChat[] => {
      const chat = mark.by === "finish" && mark.finish ? chatOf(mark.key) : undefined;
      return chat && !busy.has(place(chat)) ? [{ key: mark.key, ...chat, ...mark.finish! }] : [];
    })
    .sort((a, b) => b.at.localeCompare(a.at) || a.key.localeCompare(b.key))
    .slice(0, FINISHED);
  return {
    waiting,
    working: atWork(working, waiting).sort(
      (a, b) => (b.startedAt ?? "").localeCompare(a.startedAt ?? "") || a.thread.localeCompare(b.thread),
    ),
    finished,
  };
}

/** How many chats need the person: the number beside Now. */
export const needsAttention = (view: Pick<NowView, "waiting">) =>
  new Set(view.waiting.map((item) => item.connection + "\n" + item.thread)).size;
