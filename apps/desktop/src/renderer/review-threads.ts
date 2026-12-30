import { createSignal } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { cancelled } from "./error-text";
import { errorLine, t } from "./i18n";
import { reviewHistory, type ReviewTarget, type ReviewTurn } from "./review-qa";

/**
 * Review's open question cards. They live outside the panel: a card scrolled
 * out of a long diff is taken off the page, and Review itself goes away with
 * its tab, while an answer goes on and the card is there again afterwards.
 * They last as long as the window; what is worth keeping goes to the chat.
 */
export interface ReviewThread {
  target: ReviewTarget;
  /** The chat the questions are asked in. */
  connection: string;
  chat: string;
  /** The line's text when it was asked about, to tell once it has changed. */
  code: string;
  turns: ReviewTurn[];
  collapsed: boolean;
}

const [store, setStore] = createStore<{
  /** By Review's view (project, chat and source), then by line. */
  views: Record<string, Record<string, ReviewThread>>;
  /** Answers being written, apart from the threads until they finish. */
  live: Record<string, string>;
}>({ views: {}, live: {} });

/** Answers being written: the stream the main process knows each by. */
const streams = new Map<string, string>();
const running = new Map<string, string>();
/** Which card's box takes the keyboard next. */
const [wanted, setWanted] = createSignal<{ id: string; at: number }>();
export const focusWanted = wanted;

const cardId = (view: string, key: string) => view + "\n" + key;
const asking = (thread: ReviewThread | undefined) => thread?.turns.at(-1)?.state === "pending";

let listening = false;
function listen() {
  if (listening) return;
  listening = true;
  window.haarness.onEvent((event) => {
    const id = event.kind === "btw" && event.id ? streams.get(event.id) : undefined;
    if (!id || store.live[id] === undefined) return;
    const data = event.data as { type: "delta" | "text"; text: string };
    if (data.type === "delta") setStore("live", id, (text) => text + data.text);
    else if (data.type === "text") setStore("live", id, data.text);
  });
}

export const reviewThreads = (view: string) => store.views[view] ?? {};
export const reviewThread = (view: string, key: string): ReviewThread | undefined => store.views[view]?.[key];
export const reviewAsking = (view: string, key: string) => asking(reviewThread(view, key));
/** What a turn says so far: its answer, or the one still being written. */
export const reviewAnswer = (view: string, key: string, turn: ReviewTurn) =>
  turn.state === "pending" ? (store.live[cardId(view, key)] ?? "") : turn.answer;

/** Put the keyboard in a card's box, opening the card if it was folded. */
export function focusReviewThread(view: string, key: string) {
  if (!reviewThread(view, key)) return;
  setStore("views", view, key, "collapsed", false);
  setWanted({ id: cardId(view, key), at: Date.now() });
}
/** Whether that card is the one to take the keyboard; only the first to ask is. */
export function takesFocus(view: string, key: string) {
  if (wanted()?.id !== cardId(view, key)) return false;
  setWanted(undefined);
  return true;
}
export function foldReviewThread(view: string, key: string, collapsed: boolean) {
  if (reviewThread(view, key)) setStore("views", view, key, "collapsed", collapsed);
}

/** Ends a card's answer as `turn` says, if it is still being written. */
function settle(view: string, key: string, turn: Partial<ReviewTurn>) {
  const id = cardId(view, key);
  const thread = reviewThread(view, key);
  if (thread && asking(thread))
    setStore("views", view, key, "turns", thread.turns.length - 1, { answer: store.live[id] ?? "", ...turn });
  setStore("live", produce((live) => void delete live[id]));
  running.delete(id);
}

/** Ask `question` in a card, a new one for a line that has none. `sent` is
 * what the model reads. The answer streams into the card. */
export async function askReview(
  view: string,
  key: string,
  about: Pick<ReviewThread, "target" | "connection" | "chat" | "code">,
  question: string,
  sent: string,
) {
  if (reviewAsking(view, key)) return;
  listen();
  const id = cardId(view, key);
  if (!store.views[view]) setStore("views", view, {});
  const history = reviewHistory(reviewThread(view, key)?.turns ?? []);
  const turn: ReviewTurn = { question, sent, answer: "", state: "pending" };
  if (reviewThread(view, key)) setStore("views", view, key, "turns", (turns) => [...turns, turn]);
  else setStore("views", view, key, { ...about, turns: [turn], collapsed: false });
  setStore("live", id, "");
  const stream = crypto.randomUUID();
  streams.set(stream, id);
  running.set(id, stream);
  const current = () => running.get(id) === stream;
  try {
    const end = await window.haarness.btw(
      about.connection,
      about.chat,
      { question: sent, ...(history.length ? { history } : {}) },
      stream,
    );
    if (!current()) return;
    if (end?.type === "done") settle(view, key, { answer: end.answer, state: "done" });
    else settle(view, key, { state: "error", error: end?.message ?? t("The answer was cut off.") });
  } catch (error) {
    if (!current()) return;
    // Cancelled without Stop (the project closed meanwhile): stopped, not failed.
    settle(view, key, cancelled(error) ? { state: "stopped" } : { state: "error", error: errorLine(error) });
  } finally {
    streams.delete(stream);
  }
}

export function stopReview(view: string, key: string) {
  const stream = running.get(cardId(view, key));
  settle(view, key, { state: "stopped" });
  if (stream) void window.haarness.cancel(stream).catch(() => {});
}

/** Ask a card's last question again, in place of an answer that failed or was stopped. */
export function retryReview(view: string, key: string) {
  const thread = reviewThread(view, key);
  const last = thread?.turns.at(-1);
  if (!thread || !last || last.state === "pending" || last.state === "done") return;
  const { question, sent } = last;
  setStore("views", view, key, "turns", (turns) => turns.slice(0, -1));
  void askReview(view, key, thread, question, sent);
}

/** Put a card away for good; an answer still being written stops. */
export function closeReviewThread(view: string, key: string) {
  if (reviewAsking(view, key)) stopReview(view, key);
  setStore("views", view, produce((threads) => void delete threads[key]));
}
