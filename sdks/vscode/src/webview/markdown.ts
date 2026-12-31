/**
 * The Markdown models write, as a small tree. The view builds elements from it with their text as text, so nothing in
 * an answer is ever read as HTML.
 */

export type Inline =
  | { type: "text"; text: string }
  | { type: "code"; text: string }
  | { type: "strong" | "em"; children: Inline[] }
  | { type: "link"; href: string; children: Inline[] };

export type Block =
  | { type: "paragraph"; children: Inline[] }
  | { type: "heading"; level: number; children: Inline[] }
  | { type: "code"; language: string; text: string }
  | { type: "list"; ordered: boolean; start: number; items: Inline[][] }
  | { type: "quote"; children: Block[] }
  | { type: "table"; head: Inline[][]; rows: Inline[][][] }
  | { type: "rule" };

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)[^`]*$/;
const ITEM = /^(\s*)(?:[-*+]|(\d{1,9})[.)])\s+(.*)$/;

export function blocks(source: string): Block[] {
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  const found: Block[] = [];
  let paragraph: string[] = [];
  const close = () => {
    if (paragraph.length) found.push({ type: "paragraph", children: inline(paragraph.join("\n")) });
    paragraph = [];
  };
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index]!;
    const fence = FENCE.exec(line);
    if (fence) {
      close();
      const mark = fence[1]!;
      const code: string[] = [];
      // An answer still being written has not closed its fence yet.
      while (++index < lines.length) {
        const end = /^ {0,3}(`{3,}|~{3,})\s*$/.exec(lines[index]!);
        if (end && end[1]![0] === mark[0] && end[1]!.length >= mark.length) break;
        code.push(lines[index]!);
      }
      found.push({ type: "code", language: fence[2] ?? "", text: code.join("\n") });
      continue;
    }
    if (!line.trim()) {
      close();
      continue;
    }
    const heading = /^ {0,3}(#{1,6})\s+(.*?)\s*#*$/.exec(line);
    if (heading) {
      close();
      found.push({ type: "heading", level: heading[1]!.length, children: inline(heading[2]!) });
      continue;
    }
    if (/^ {0,3}([-*_])(?:\s*\1){2,}\s*$/.test(line)) {
      close();
      found.push({ type: "rule" });
      continue;
    }
    if (/^ {0,3}>/.test(line)) {
      close();
      const quoted: string[] = [];
      while (index < lines.length && /^ {0,3}>/.test(lines[index]!)) quoted.push(lines[index++]!.replace(/^ {0,3}> ?/, ""));
      index -= 1;
      found.push({ type: "quote", children: blocks(quoted.join("\n")) });
      continue;
    }
    if (line.includes("|") && /^[\s|:-]*-[\s|:-]*$/.test(lines[index + 1] ?? "") && lines[index + 1]!.includes("|")) {
      close();
      const head = cells(line);
      const rows: Inline[][][] = [];
      index += 2;
      while (index < lines.length && lines[index]!.includes("|") && lines[index]!.trim()) rows.push(cells(lines[index++]!));
      index -= 1;
      found.push({ type: "table", head, rows });
      continue;
    }
    const item = ITEM.exec(line);
    // A paragraph's line that starts with a number is not a list unless it starts at one.
    if (item && (!paragraph.length || !item[2] || item[2] === "1")) {
      close();
      const items: string[] = [];
      const ordered = item[2] !== undefined;
      for (; index < lines.length; index += 1) {
        const next = lines[index]!;
        const more = ITEM.exec(next);
        // A list of the other kind is another list, unless it is set in below this item.
        if (more && !more[1] && (more[2] !== undefined) !== ordered) break;
        if (more && (more[2] !== undefined) === ordered) items.push(more[3]!);
        else if (more || /^\s+\S/.test(next)) items[items.length - 1] += `\n${next.trim()}`;
        else if (!next.trim() && ITEM.test(lines[index + 1] ?? "")) continue;
        else break;
      }
      index -= 1;
      found.push({ type: "list", ordered, start: Number(item[2] ?? 1), items: items.map(inline) });
      continue;
    }
    paragraph.push(line.trim());
  }
  close();
  return found;
}

function cells(line: string): Inline[][] {
  return line
    .trim()
    .replace(/^\||\|$/g, "")
    .split(/(?<!\\)\|/)
    .map((cell) => inline(cell.trim().replace(/\\\|/g, "|")));
}

export function inline(source: string): Inline[] {
  const found: Inline[] = [];
  let text = "";
  const flush = () => {
    if (text) found.push({ type: "text", text });
    text = "";
  };
  let at = 0;
  while (at < source.length) {
    const rest = source.slice(at);
    const code = /^(`+)([\s\S]*?[^`])\1(?!`)/.exec(rest);
    if (code) {
      flush();
      found.push({ type: "code", text: code[2]!.replace(/^ (.+) $/, "$1") });
      at += code[0].length;
      continue;
    }
    const link = /^\[([^\]\n]+)\]\(<?([^\s()<>]*(?:\([^\s()]*\)[^\s()<>]*)*)>?(?:\s+"[^"]*")?\)/.exec(rest);
    if (link) {
      flush();
      found.push({ type: "link", href: link[2]!, children: inline(link[1]!) });
      at += link[0].length;
      continue;
    }
    const address = bare(rest);
    if (address && !/\w$/.test(source.slice(0, at))) {
      flush();
      found.push({ type: "link", href: address, children: [{ type: "text", text: address }] });
      at += address.length;
      continue;
    }
    const strong = /^(\*\*|__)(?=\S)([\s\S]*?\S)\1/.exec(rest);
    if (strong) {
      flush();
      found.push({ type: "strong", children: inline(strong[2]!) });
      at += strong[0].length;
      continue;
    }
    // An underscore inside a word is part of a name.
    const em = /^(\*)(?=[^\s*])([^*\n]*[^\s*])\*(?!\*)/.exec(rest) ?? (/\w$/.test(text) ? null : /^(_)(?=[^\s_])([^_\n]*[^\s_])_(?!\w)/.exec(rest));
    if (em) {
      flush();
      found.push({ type: "em", children: inline(em[2]!) });
      at += em[0].length;
      continue;
    }
    if (rest[0] === "\\" && /[\\`*_{}[\]()#+.!|<>~-]/.test(rest[1] ?? "")) {
      text += rest[1];
      at += 2;
      continue;
    }
    // Everything up to the next character that could start something.
    const plain = /^[^`[*_\\h]+|^h(?!ttps?:\/\/)/.exec(rest);
    const step = plain ? plain[0] : rest[0]!;
    text += step;
    at += step.length;
  }
  flush();
  return found;
}

/** An address written as it is, without the punctuation of the sentence around it. */
function bare(text: string): string | undefined {
  let address = /^https?:\/\/[^\s<>"'`]+/.exec(text)?.[0];
  while (address && /[.,:;!?*_\])]$/.test(address)) {
    // A bracket that was opened inside the address belongs to it.
    if (address.endsWith(")") && address.split("(").length >= address.split(")").length) break;
    address = address.slice(0, -1);
  }
  return address && address.length > "https://".length ? address : undefined;
}

/** `src/file.ts:12` or `src/file.ts#L12-L20`, as models name places in a project. */
export function place(text: string): { path: string; line?: number } | undefined {
  const match = /^((?:[\w.@~-]+\/)*[\w.@-]+\.[A-Za-z][\w]{0,9})(?:(?::|#L)(\d{1,7})(?:[-:]L?\d+)?)?$/.exec(text.trim());
  if (!match || (!match[2] && !match[1]!.includes("/"))) return undefined;
  return { path: match[1]!, ...(match[2] ? { line: Number(match[2]) } : {}) };
}
