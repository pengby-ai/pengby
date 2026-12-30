import type { DiffLine } from "./diff";
import { sideHistory, type SideTurn } from "./side-chat";

/**
 * Questions asked under a line of a diff in Review. Each goes to the chat as
 * a side question (`/btw`), so nothing is added to the conversation; the
 * answer stays in a card under the line. Pure rules only, so they can be
 * tested; the store is review-threads.ts and the card ReviewThread.tsx.
 */

export type ReviewSide = "original" | "updated";
/** What a card hangs under: a line of one side of a changed file. */
export interface ReviewAnchor {
  file: string;
  side: ReviewSide;
  line: number;
}
/** The lines a card is about: up to and including its anchor's. */
export interface ReviewTarget extends ReviewAnchor {
  /** The first of several lines; the anchor's own line when there is one. */
  from: number;
}

export const anchorKey = (anchor: ReviewAnchor) => JSON.stringify([anchor.file, anchor.side, anchor.line]);
/** The anchor a key names, or nothing for any other text. */
export function readAnchor(key: string): ReviewAnchor | undefined {
  if (!key) return undefined;
  const [file, side, line] = JSON.parse(key) as [string, ReviewSide, number];
  return { file, side, line };
}

/** The line a diff row has on `side`, if it is there at all. */
export const lineOn = (row: DiffLine | undefined, side: ReviewSide) =>
  row && row.kind !== "hunk" ? (side === "original" ? row.old : row.line) : undefined;

/** `src/app.ts:12` or `src/app.ts:12-18`, as a comment names it. */
export const targetName = (target: ReviewTarget) =>
  `${target.file}:${target.from < target.line ? `${target.from}-${target.line}` : target.line}`;

/** The rows of the hunk that has `line` on `side`, its header first. */
export function hunkAround(rows: readonly DiffLine[], side: ReviewSide, line: number): DiffLine[] {
  const at = rows.findIndex((row) => lineOn(row, side) === line);
  if (at < 0) return [];
  let start = at;
  while (start > 0 && rows[start].kind !== "hunk") start--;
  let end = at + 1;
  while (end < rows.length && rows[end].kind !== "hunk") end++;
  return rows.slice(start, end);
}

/**
 * The lines from `open`, a card's line, to `line`, where the person pressed
 * Shift: they count as one range when both are in the same hunk of the same
 * side. The card then hangs under the last of them.
 */
export function rangeTo(
  rows: readonly DiffLine[],
  open: ReviewTarget | undefined,
  to: ReviewAnchor,
): ReviewTarget {
  const alone = { ...to, from: to.line };
  if (!open || open.file !== to.file || open.side !== to.side) return alone;
  if (!hunkAround(rows, to.side, to.line).some((row) => lineOn(row, to.side) === open.line)) return alone;
  // Pressing inside the range makes it shorter, outside it longer.
  const first = Math.min(open.from, to.line);
  const last = to.line > open.from ? to.line : open.line;
  return { ...to, from: first, line: last };
}

/** Rows of a long hunk sent with a question: this many on either side of
 * the lines it is about, and no more characters than that in all. */
export const CONTEXT_ROWS = 60;
export const CONTEXT_SIZE = 24_000;

const mark = { add: "+", remove: "-", context: " ", hunk: "" } as const;
const written = (row: DiffLine) => mark[row.kind] + row.text;
/** `text` in a fence no run of backticks inside it can close. */
function fenced(text: string) {
  const runs = text.match(/`{3,}/g) ?? [];
  const fence = "`".repeat(Math.max(3, ...runs.map((run) => run.length + 1)));
  return `${fence}diff\n${text}\n${fence}`;
}

/**
 * What the model reads for a card's first question: where the lines are, the
 * lines themselves as the diff has them, and the hunk they stand in.
 */
export function reviewQuestion(target: ReviewTarget, rows: readonly DiffLine[], question: string) {
  const hunk = hunkAround(rows, target.side, target.line);
  const about = (row: DiffLine) => {
    const line = lineOn(row, target.side);
    return line !== undefined && line >= target.from && line <= target.line;
  };
  const first = hunk.findIndex(about);
  const last = hunk.findLastIndex(about);
  // Lines of the other side between them belong to the same change.
  const chosen = first < 0 ? [] : hunk.slice(first, last + 1);
  const lines =
    target.from < target.line
      ? `lines ${target.from} to ${target.line}`
      : `line ${target.line}`;
  const version = target.side === "original" ? "before the change" : "after the change";
  const parts = [
    `This is about a change under review: ${lines} of ${JSON.stringify(target.file)}, numbered as in the file ${version}.`,
  ];
  if (chosen.length) {
    parts.push(`Asked about:\n${fenced(chosen.map(written).join("\n"))}`);
    const body = hunk[0].kind === "hunk" ? 1 : 0;
    let from = Math.max(body, first - CONTEXT_ROWS);
    let to = Math.min(hunk.length, last + 1 + CONTEXT_ROWS);
    const size = () => hunk.slice(from, to).reduce((total, row) => total + row.text.length + 2, 0);
    // The far ends give way first; the lines asked about always stay.
    while (size() > CONTEXT_SIZE && (from < first || to > last + 1)) {
      if (first - from >= to - last - 1) from++;
      else to--;
    }
    const whole = from === body && to === hunk.length;
    if (to - from > chosen.length)
      parts.push(
        `The hunk it is in${hunk[0].kind === "hunk" ? `, ${hunk[0].text}` : ""}${whole ? "" : " (only the part nearest to it)"}:\n${fenced(hunk.slice(from, to).map(written).join("\n"))}`,
      );
  }
  parts.push(`Question: ${question}`);
  return parts.join("\n\n");
}

/** One question in a card. `sent` is what the model read, `question` what
 * the person typed. */
export interface ReviewTurn extends SideTurn {
  sent: string;
}

/** The questions before a follow-up, as the model read them. */
export const reviewHistory = (turns: readonly ReviewTurn[]) =>
  sideHistory(turns.map((turn) => ({ ...turn, question: turn.sent }))).map(({ question, answer }) => ({
    question,
    answer,
  }));

/** A question and its answer as they go into the chat's message. */
export function answerNote(target: ReviewTarget, turn: Pick<ReviewTurn, "question" | "answer">) {
  const quoted = turn.answer.trim().split("\n").map((line) => (line ? `> ${line}` : ">")).join("\n");
  return `Asked about ${targetName(target)} (${target.side}): ${turn.question}\n\n${quoted}`;
}
