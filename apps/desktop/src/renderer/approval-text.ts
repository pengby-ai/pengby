/**
 * Text on an approval card, taken apart for a person deciding on it: each
 * character that would not show, or would change the order the rest is read
 * in, stands out under its own name, and a very long text keeps its start and
 * its end in sight. What is approved is the text as it was sent.
 */
import { spelledCharacter, spelledOutParts } from "./display-text";

/** Short names the characters go by in the Unicode charts. */
const NAMES: Readonly<Record<number, string>> = {
  ...Object.fromEntries(
    "NUL SOH STX ETX EOT ENQ ACK BEL BS HT LF VT FF CR SO SI DLE DC1 DC2 DC3 DC4 NAK SYN ETB CAN EM SUB ESC FS GS RS US"
      .split(" ")
      .map((name, code) => [code, name]),
  ),
  0x7f: "DEL",
  0xad: "SHY",
  0x34f: "CGJ",
  0x61c: "ALM",
  0x180e: "MVS",
  0x200b: "ZWSP",
  0x200e: "LRM",
  0x200f: "RLM",
  0x2028: "LSEP",
  0x2029: "PSEP",
  0x202a: "LRE",
  0x202b: "RLE",
  0x202c: "PDF",
  0x202d: "LRO",
  0x202e: "RLO",
  0x2060: "WJ",
  0x2066: "LRI",
  0x2067: "RLI",
  0x2068: "FSI",
  0x2069: "PDI",
  0xfeff: "BOM",
};
/** `[U+202E RLO]`, or `[U+E0041]` for one with no short name. */
export function characterName(character: string) {
  const code = character.codePointAt(0)!;
  const name = NAMES[code];
  return `[U+${code.toString(16).toUpperCase().padStart(4, "0")}${name ? " " + name : ""}]`;
}
export interface ApprovalPart {
  text: string;
  /** The part is the name of a character that does not show. */
  named: boolean;
}
export const approvalParts = (text: string): ApprovalPart[] =>
  spelledOutParts(text).map((part) => ({
    text: part.code ? characterName(spelledCharacter(part.text) ?? part.text) : part.text,
    named: part.code,
  }));

/** Past these a text is cut; it then keeps this much of both ends. */
const LONG = { lines: 16, characters: 1600 };
const HEAD = { lines: 6, characters: 700 };
const TAIL = { lines: 4, characters: 400 };
export interface LongText {
  head: string;
  tail: string;
  /** What is left out between them. */
  lines: number;
  characters: number;
  /** How many of those do not show, which the cut must not hide. */
  named: number;
}
/** `text` with its middle left out, or undefined when it is short enough to
 * show whole. */
export function longText(text: string): LongText | undefined {
  const characters = Array.from(text);
  const lines = text.split("\n");
  if (lines.length <= LONG.lines && characters.length <= LONG.characters) return;
  const head = Array.from(lines.slice(0, HEAD.lines).join("\n")).slice(0, HEAD.characters).join("");
  const tail = Array.from(lines.slice(-TAIL.lines).join("\n")).slice(-TAIL.characters).join("");
  const middle = text.slice(head.length, text.length - tail.length);
  if (head.length + tail.length >= text.length) return;
  return {
    head,
    tail,
    lines: middle.split("\n").filter(Boolean).length,
    characters: Array.from(middle).length,
    named: spelledOutParts(middle).filter((part) => part.code).length,
  };
}
