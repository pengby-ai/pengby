/**
 * Dictated words are tidied after the fact: they stand in the message box as
 * they were heard, and a moment later the same words come back with their
 * punctuation and capitals. The person is already writing on by then, so
 * this follows where the words are, and gives the tidied ones up as soon as
 * they no longer belong there.
 */

/** Dictated words in the message box: the whole text, and where they are. */
export interface DictatedSpan {
  text: string;
  start: number;
  end: number;
}

/** A change of the message box that replaces the dictated words alone. */
export interface PolishEdit {
  start: number;
  end: number;
  words: string;
  /** Where a position of the text before the change is after it. */
  place: (position: number) => number;
}

/** The server gives up after four seconds; this allows for the way there. */
export const POLISH_WAIT = 5_000;
/** The server's own limit (`DICTATION_POLISH_LIMIT`). */
const LONGEST = 6_000;

const LETTER = /[\p{L}\p{N}]/u;
const letters = (text: string) => text.match(/[\p{L}\p{N}]/gu)?.length ?? 0;

/** Whether tidying has anything to do: "yes" or "looks good" is fine as it is. */
export function worthPolishing(text: string) {
  const words = text.trim();
  if (!words || words.length > LONGEST) return false;
  return (
    words.split(/\s+/).length >= 3 ||
    letters(words) >= 12 ||
    // Written without spaces, and with more said in a character.
    (words.match(/[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Thai}]/gu)
      ?.length ?? 0) >= 4
  );
}

/**
 * Where the dictated words are once the message box holds `next`; nothing
 * once an edit changed them. Writing before or after them only moves them.
 */
export function followSpan(span: DictatedSpan, next: string): DictatedSpan | undefined {
  const { text, start, end } = span;
  const moved = next.startsWith(text.slice(0, end))
    ? 0
    : next.endsWith(text.slice(start))
      ? next.length - text.length
      : undefined;
  return moved === undefined
    ? undefined
    : { text: next, start: start + moved, end: end + moved };
}
/** Whether something written beside the words is part of their first or last
 * one ("their" become "theirs"). A word being written in front of them is,
 * until its space, so this counts only once they are to be replaced. */
const joined = ({ text, start, end }: DictatedSpan) =>
  [start, end].some((at) => LETTER.test(text[at - 1] ?? "") && LETTER.test(text[at] ?? ""));

/**
 * The tidied words as they fit where the dictated ones are. Tidied on their
 * own they always read as whole sentences; in the middle of one they get
 * neither its first capital nor its full stop.
 */
export function fitted(span: DictatedSpan, polished: string) {
  const heard = span.text.slice(span.start, span.end);
  const before = span.text.slice(0, span.start).trimEnd();
  const after = span.text.slice(span.end);
  let words = polished.trim();
  const line = span.text.slice(0, span.start).split("\n").at(-1)!;
  const continues = !!line.trim() && !/[.!?…:。！？।؟"”)\]]$/u.test(before) && !/^\s*([-*+>#]+|\d+[.)])\s*$/.test(line);
  if (
    continues &&
    !/^I\b/.test(words) &&
    words[0] !== heard[0] &&
    words[0].toLowerCase() === heard[0]
  )
    words = heard[0] + words.slice(1);
  const mark = /[.!?…。！？।؟]+$/u.exec(words)?.[0];
  if (mark && !heard.endsWith(mark)) {
    const rest = /^\s*(\S)/u.exec(after)?.[1] ?? "";
    // Another mark is there already, or the sentence goes on.
    const closed = /^[.,;:!?…。，、；：！？।؟]/u.test(after);
    const goesOn = /^[.。।]$/u.test(mark) && !/^\s*\n/.test(after) && /\p{Ll}/u.test(rest);
    if (closed || goesOn) words = words.slice(0, -mark.length);
  }
  return words;
}

/** Where a position inside `heard` is in the tidied `words`: after the same
 * letters, on the same side of a space. */
function inside(heard: string, words: string, position: number) {
  const before = heard.slice(0, position);
  const same = (left: string, right: string) => left.toLowerCase() === right.toLowerCase();
  const plain = (text: string) => (text.match(/[\p{L}\p{N}]/gu) ?? []).join("");
  const count = letters(before);
  // Counted from the front while the letters agree, else from the back: one
  // misheard word changes the count on its own side only.
  const fromFront = same([...plain(words)].slice(0, count).join(""), plain(before));
  const wanted = fromFront ? count : Math.max(0, letters(words) - letters(heard.slice(position)));
  let at = 0;
  let seen = 0;
  while (at < words.length && seen < wanted) {
    const char = String.fromCodePoint(words.codePointAt(at)!);
    if (LETTER.test(char)) seen++;
    at += char.length;
  }
  if (/\s$/.test(before)) at += /^[^\p{L}\p{N}]*\s/u.exec(words.slice(at))?.[0].length ?? 0;
  return at;
}

/** The change that puts the tidied words in place of the dictated ones;
 * nothing when they are the same, or have become part of another word. */
export function polishEdit(span: DictatedSpan, polished: string): PolishEdit | undefined {
  if (joined(span)) return;
  const { start, end } = span;
  const heard = span.text.slice(start, end);
  const words = fitted(span, polished);
  if (!words || words === heard) return;
  return {
    start,
    end,
    words,
    place: (position) =>
      position <= start
        ? position
        : position >= end
          ? position + words.length - heard.length
          : start + inside(heard, words, position - start),
  };
}

/**
 * Asks for the tidied words and puts them in place, for one piece of
 * dictation at a time. Anything that goes wrong, or an edit of the words,
 * leaves them as they were heard, without a word about it.
 */
export function createPolish(options: {
  /** The tidied words, or nothing when they stay as they are. */
  ask: (words: string) => Promise<string | undefined>;
  apply: (edit: PolishEdit) => void;
  /** Whether words are being tidied, for the note beside the microphone. */
  busy: (busy: boolean) => void;
  /** An input method owns the message box; its text is not touched then. */
  composing?: () => boolean;
  wait?: number;
}) {
  let current: { span: DictatedSpan; timer: ReturnType<typeof setTimeout> } | undefined;
  function drop() {
    if (!current) return;
    clearTimeout(current.timer);
    current = undefined;
    options.busy(false);
  }
  async function begin(span: DictatedSpan) {
    drop();
    const words = span.text.slice(span.start, span.end);
    if (!worthPolishing(words)) return;
    const mine = { span, timer: setTimeout(() => current === mine && drop(), options.wait ?? POLISH_WAIT) };
    current = mine;
    options.busy(true);
    const polished = await options.ask(words).catch(() => undefined);
    if (current !== mine) return;
    const place = mine.span;
    drop();
    if (!polished || options.composing?.()) return;
    const edit = polishEdit(place, polished);
    if (edit) options.apply(edit);
  }
  /** The person changed the message box to `text`. */
  function edited(text: string) {
    if (!current) return;
    const span = followSpan(current.span, text);
    if (span) current.span = span;
    else drop();
  }
  return { begin, edited, drop };
}
