import { Marked, type Token, type Tokens } from "marked";

/**
 * Formulas in Markdown: `$x$` and `\(x\)` in a line, `$$x$$` and `\[x\]` on
 * their own, and a ```math block. The lexer only finds them; each comes out as
 * a `code` naming what it is (`language-math-inline`, `language-math-display`)
 * and holding its TeX, which reads as code until math-view.ts draws it. A
 * dollar sign is far more often money, a shell variable or a pattern than a
 * formula, so what lies between two of them has to look like one.
 */

/** The longest TeX read as one formula. */
const LONGEST = 4000;
export const MATH_INLINE = "language-math-inline";
export const MATH_DISPLAY = "language-math-display";
/** A formula on its own lines whose closing mark has not come yet. */
export const MATH_OPEN = "language-math-open";

/**
 * Whether text between math marks reads as a formula. Two plain words side by
 * side are prose ("$5 for lunch and 3$"), unless they are inside a command
 * that sets words (`\text{if even}`). Otherwise a command, an operator, a
 * script or a short expression will do.
 */
export function looksLikeMath(text: string) {
  const content = text.trim();
  if (!content || content.length > LONGEST) return false;
  const bare = content
    .replace(/\\(?:text|textbf|textit|textrm|mathrm|operatorname|mbox|label|tag|begin|end)\*?\s*\{[^{}]*\}/g, " ")
    .replace(/\\[A-Za-z]+/g, " \\ ");
  if (/\p{L}{3,}[,;:]?\s+\p{L}{2,}/u.test(bare)) return false;
  if (/[\\^_=+*<>|/∑∫√≤≥≠≈±×÷∞∈∀∃→]/u.test(content)) return true;
  // A letter, a number, `n-1`, `f(x)`, `(a, b)`: never a whole word.
  return content.length <= 24 && !/\p{L}{4,}/u.test(content);
}

const inline = (raw: string, text: string, display: boolean): Tokens.Generic => ({
  type: "math",
  raw,
  text: text.trim(),
  display,
});

const DOLLARS = /^\$\$((?:\\[\s\S]|[^\\$])+?)\$\$/;
const DOLLAR = /^\$((?:\\[^\n]|[^\\$\n])+?)\$(?![\p{L}\p{N}_{$])/u;
const PARENS = /^\\\(((?:\\(?![()])[\s\S]|[^\\])+?)\\\)/;
const BRACKETS = /^\\\[((?:\\(?![[\]])[\s\S]|[^\\])+?)\\\]/;
const blank = /\n[ \t]*\n/;

/** A formula in a line of text at the start of `source`; `before` is the character ahead of it. */
export function inlineMath(source: string, before = ""): Tokens.Generic | undefined {
  if (source.startsWith("$")) {
    // `US$5`, `a$b`: the mark belongs to the word before it.
    if (/[\p{L}\p{N}$\\]/u.test(before)) return undefined;
    const pair = DOLLARS.exec(source);
    if (pair) return blank.test(pair[1]) || !looksLikeMath(pair[1]) ? undefined : inline(pair[0], pair[1], true);
    const one = DOLLAR.exec(source);
    if (!one || /^\s|\s$/.test(one[1]) || !looksLikeMath(one[1])) return undefined;
    return inline(one[0], one[1], false);
  }
  const [match, display] = source.startsWith("\\(")
    ? [PARENS.exec(source), false]
    : source.startsWith("\\[")
      ? [BRACKETS.exec(source), true]
      : [null, false];
  if (!match || blank.test(match[1]) || !looksLikeMath(match[1])) return undefined;
  return inline(match[0], match[1], display);
}

const BLOCK_OPEN = /^ {0,3}(\$\$|\\\[)/;

/**
 * A formula standing on its own lines at the start of `source`. One opened on
 * a line of its own and not closed before the text ends is still being
 * written: it is kept together, `open`, so its half-written TeX is not read as
 * emphasis and links meanwhile.
 */
export function blockMath(source: string): Tokens.Generic | undefined {
  const opening = BLOCK_OPEN.exec(source);
  if (!opening) return undefined;
  const from = opening[0].length;
  const mark = opening[1] === "$$" ? "$$" : "\\]";
  const gap = blank.exec(source.slice(from));
  const limit = gap ? from + gap.index : source.length;
  const close = source.indexOf(mark, from);
  if (close >= 0 && close < limit) {
    const rest = /^[ \t]*(?:\n+|$)/.exec(source.slice(close + 2));
    const text = source.slice(from, close);
    if (!rest || !looksLikeMath(text)) return undefined;
    return { type: "mathBlock", raw: source.slice(0, close + 2 + rest[0].length), text: text.trim() };
  }
  if (gap || !/^[ \t]*\n/.test(source.slice(from)) || source.length > LONGEST) return undefined;
  const text = source.slice(from).trim();
  return text && !looksLikeMath(text) ? undefined : { type: "mathBlock", raw: source, text, open: true };
}

const escaped = (text: string) =>
  text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const code = (kind: string, text: string) => `<code class="${kind}">${escaped(text)}</code>`;

const math = new Marked({
  extensions: [
    {
      name: "mathBlock",
      level: "block",
      start(source) {
        for (const line of source.matchAll(/(?:^|\n)(?= {0,3}(?:\$\$|\\\[))/g)) {
          const at = line.index + line[0].length;
          if (blockMath(source.slice(at))) return at;
        }
        return undefined;
      },
      tokenizer: (source) => blockMath(source),
      renderer: (token) =>
        token.open
          ? `<pre>${code(MATH_OPEN, token.text)}</pre>\n`
          : `<p>${code(MATH_DISPLAY, token.text)}</p>\n`,
    },
    {
      name: "math",
      level: "inline",
      start(source) {
        const at = source.search(/\$|\\[([]/);
        return at < 0 ? undefined : at;
      },
      tokenizer: (source, tokens) => inlineMath(source, tokens.at(-1)?.raw.at(-1)),
      renderer: (token) => code(token.display ? MATH_DISPLAY : MATH_INLINE, token.text),
    },
  ],
});

/** The extensions as the lexer and the parser take them in their options. */
export const mathExtensions = math.defaults.extensions;

/** A closed ```math block is a formula on its own lines too. */
export function mathFence(token: Token) {
  if (token.type !== "code" || token.lang?.trim().toLowerCase() !== "math" || !closedFence(token.raw)) return;
  if (token.text.trim() && token.text.length <= LONGEST) Object.assign(token, { type: "mathBlock", text: token.text.trim() });
}

/** Whether a fenced block's closing line has been written. */
export function closedFence(raw: string) {
  const open = /^ {0,3}(`{3,}|~{3,})/.exec(raw)?.[1];
  if (!open) return false;
  const last = raw.replace(/\s+$/, "").split("\n").slice(1).at(-1)?.trim();
  return !!last && last.length >= open.length && [...last].every((mark) => mark === open[0]);
}
