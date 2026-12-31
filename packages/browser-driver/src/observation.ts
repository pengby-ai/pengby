// What a click changed on the page, as its result reports it: the new lines
// rather than the whole page, most of which the agent has already read.

/** A document as one look read it (`readText` in `page-scripts.ts`). */
export interface PageText {
  url: string;
  text: string;
  /** The text's full length; more than `text` holds on a very long page. */
  length: number;
  loading: boolean;
}

export interface Observation {
  /** The added lines, or the page's opening text after a navigation. */
  text: string;
  truncated: boolean;
  /** Whether the visible text changed; absent when there was nothing to compare with. */
  changed?: boolean;
  /** The click led to another document or address. */
  navigated?: boolean;
  added?: string[];
  removed?: string[];
  /** Why the page could not be read, and what to do instead. */
  unavailable?: string;
}

/** The most characters of a new page's text. */
const EXCERPT = 4_000;
/** The most characters and lines of added text, and of removed text. */
const ADDED = { characters: 2_000, lines: 60 };
const REMOVED = { characters: 500, lines: 10 };
const LINE = 500;

/** A page's text as an answer checked it, or undefined for anything else. */
export function pageText(value: unknown): PageText | undefined {
  const text = value as Partial<PageText> | null | undefined;
  return typeof text?.url === "string" && typeof text.text === "string"
    ? { url: text.url, text: text.text, length: Number(text.length) || text.text.length, loading: text.loading === true }
    : undefined;
}

/** Whether two looks saw the same page with the same text. */
export function sameText(before: PageText, after: PageText) {
  return address(before) === address(after) && before.text === after.text && before.length === after.length;
}

/** `replaced`: the document itself is another one, whatever its address. */
export function observation(before: PageText | undefined, after: PageText, replaced = false): Observation {
  const cut = after.length > after.text.length;
  const excerpt = { text: after.text.slice(0, EXCERPT), truncated: after.length > EXCERPT };
  if (replaced || (before && address(before) !== address(after))) return { ...excerpt, changed: true, navigated: true };
  if (!before) return excerpt;
  if (sameText(before, after)) return { text: "", truncated: cut, changed: false };
  const was = lines(before.text);
  const now = lines(after.text);
  const added = bounded(without(now, was), ADDED);
  const removed = bounded(without(was, now), REMOVED);
  // Only the space between the same lines moved: nothing a reader would see.
  if (!cut && !added.lines.length && !removed.lines.length && was.join("\n") === now.join("\n"))
    return { text: "", truncated: false, changed: false };
  return {
    text: added.lines.join("\n"),
    truncated: cut || added.cut || removed.cut,
    changed: true,
    added: added.lines,
    ...(removed.lines.length ? { removed: removed.lines } : {}),
  };
}

/** An address without its fragment: a jump within the page is not a navigation. */
function address(page: PageText) {
  return page.url.replace(/#.*$/, "");
}

function lines(text: string) {
  return text
    .split("\n")
    .map((line) => line.replace(/\s+/g, " ").trim())
    .filter(Boolean);
}

/** The lines of `from` beyond those `other` has too, each counted as often as it appears. */
function without(from: string[], other: string[]) {
  const seen = new Map<string, number>();
  for (const line of other) seen.set(line, (seen.get(line) ?? 0) + 1);
  return from.filter((line) => {
    const left = seen.get(line) ?? 0;
    if (left) seen.set(line, left - 1);
    return !left;
  });
}

function bounded(all: string[], limit: { characters: number; lines: number }) {
  const kept: string[] = [];
  let room = limit.characters;
  let cut = false;
  for (const line of all) {
    if (kept.length === limit.lines || room <= 0) {
      cut = true;
      break;
    }
    const part = line.slice(0, Math.min(LINE, room));
    cut ||= part.length < line.length;
    kept.push(part);
    room -= part.length;
  }
  return { lines: kept, cut };
}
