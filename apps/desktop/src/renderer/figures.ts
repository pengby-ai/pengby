/**
 * What a fenced block draws in a reply: a Mermaid diagram or a Vega-Lite
 * chart. Everything here is plain text work, apart from the drawing
 * (figure-draw.ts) and the page (figure-view.ts).
 */
export type FigureKind = "diagram" | "chart";

/** The longest source drawn; longer ones stay code. */
export const FIGURE_LIMITS = { diagram: 50_000, chart: 512_000 };

/** Added to a figure's language while its fence is still being written, so half a diagram is never drawn. */
export const OPEN_FENCE = "-writing";

/** What a block in this language draws, and whether its fence is still open. */
export function figureLanguage(language: string | undefined): { kind: FigureKind; name: string; writing: boolean } | undefined {
  if (!language) return undefined;
  const lower = language.toLowerCase();
  const writing = lower.endsWith(OPEN_FENCE);
  const name = writing ? lower.slice(0, -OPEN_FENCE.length) : lower;
  if (name === "mermaid" || name === "mmd") return { kind: "diagram", name: "mermaid", writing };
  if (name === "vega-lite" || name === "vegalite") return { kind: "chart", name: "vega-lite", writing };
  return undefined;
}

// ------------------------------------------------------------------ diagrams

/** Text around a diagram that is not part of it, and marks a word processor or an HTML escape changed. */
function tidy(source: string) {
  let text = source.replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n").trim();
  // A fence inside the fence, or the language's name repeated as a first line.
  text = text.replace(/^(?:`{3,}|~{3,})[ \t]*\w*[ \t]*\n/, "").replace(/\n(?:`{3,}|~{3,})$/, "");
  text = text.replace(/^mermaid[ \t]*\n/i, "");
  return text
    .replace(/&gt;/g, ">")
    .replace(/&lt;/g, "<")
    .replace(/&amp;/g, "&")
    .replace(/[“”„]/g, '"')
    .replace(/[‘’]/g, "'")
    .replace(/[\u00a0\u2007\u202f]/g, " ")
    // `–>` and `—>` were `-->` before typography got to them.
    .replace(/(?:[–—]|-[–—]|[–—]-)>/g, "-->");
}

const isFlow = (text: string) => /^(?:---\n[\s\S]*?\n---\n)?(?:\s*%%[^\n]*\n)*\s*(?:graph|flowchart)\b/.test(text);
/** Characters a flowchart label may hold only inside quotes. */
const UNQUOTED = /[()[\]{}|"@/\\<>]/;
const quoted = (label: string) => {
  const inner = label.trim().replace(/^"([\s\S]*)"$/, "$1");
  return `"${inner.replace(/"/g, "#quot;")}"`;
};

/** Node shapes, the longest marks first, so `((` is not read as `(`. */
const SHAPES: [string, string][] = [
  ["(((", ")))"], ["((", "))"], ["([", "])"], ["[[", "]]"], ["[(", ")]"], ["{{", "}}"], ["[", "]"], ["(", ")"], ["{", "}"],
];
/** What may follow a node on its line: a link, another node, a class, or nothing. */
const AFTER_NODE = /^\s*(?:$|;|&|:::|@\{|<?(?:--|==|-\.)|~~~|[ox]--|->|%%)/;

/**
 * One flowchart line with each label that needs quotes quoted. A label ends
 * at the first closing mark that leaves something a diagram can go on with,
 * so `A[Call foo(bar)] --> B` keeps its brackets.
 */
function quoteLine(line: string) {
  let out = "";
  let at = 0;
  while (at < line.length) {
    const rest = line.slice(at);
    // A link's own label: `-->|yes (y)|`.
    const pipe = /^\|([^|"]*)\|/.exec(rest);
    if (pipe && /(?:[-=.]>?|[xo>])\s*$/.test(out)) {
      out += UNQUOTED.test(pipe[1]) ? `|${quoted(pipe[1])}|` : pipe[0];
      at += pipe[0].length;
      continue;
    }
    const shape = /[\p{L}\p{N}_-]$/u.test(out) ? SHAPES.find(([open]) => rest.startsWith(open)) : undefined;
    if (!shape) {
      out += line[at++];
      continue;
    }
    const [open, close] = shape;
    let end = rest.indexOf(close, open.length);
    while (end >= 0 && !AFTER_NODE.test(rest.slice(end + close.length))) end = rest.indexOf(close, end + 1);
    const label = end < 0 ? "" : rest.slice(open.length, end);
    // `[/text/]` and `[\text\]` are shapes of their own.
    const slanted = open === "[" && /^[/\\].*[/\\]$/.test(label);
    if (end < 0 || !label.trim() || /^\s*"[^"]*"\s*$/.test(label) || slanted) {
      out += open;
      at += open.length;
      continue;
    }
    out += open + (UNQUOTED.test(label) ? quoted(label) : label) + close;
    at += end + close.length;
  }
  return out;
}

function repairFlow(text: string) {
  let open = 0;
  let groups = 0;
  const lines = text.split("\n").map((line) => {
    if (/^\s*(?:%%|style\b|classDef\b|class\b|linkStyle\b|click\b|graph\b|flowchart\b|direction\b)/.test(line)) return line;
    // A comment written the way code writes one.
    let next = line.replace(/\s+\/\/\s.*$/, "");
    const group = /^(\s*subgraph\s+)(.+?)\s*$/.exec(next);
    if (group) {
      open++;
      const title = group[2];
      // `subgraph My group (x)`: a title, which needs an id and quotes of its own.
      if (/^[\p{L}\p{N}_-]+(?:\s*\[.*\])?$/u.test(title) || /^"[^"]*"$/.test(title)) return next;
      return `${group[1]}group${++groups}[${quoted(title)}]`;
    }
    if (/^\s*end\s*;?\s*$/.test(next)) {
      open--;
      return next;
    }
    // `->` is a sequence diagram's arrow; a flowchart's is `-->`.
    next = next.replace(/(^|[\s\])}\w])->(?=[\s|\w])/g, "$1-->");
    // `end` closes a group, so a node of that name needs another id.
    next = next.replace(/(^\s*|(?:-->|---|==>|-\.->|&)\s*(?:\|[^|]*\|\s*)?)end(?=\s*(?:$|;|&|--|==|-\.))/g, "$1end_[end]");
    return quoteLine(next);
  });
  while (open-- > 0) lines.push("end");
  return lines.join("\n");
}

/** A pie's slices need their names quoted. */
const repairPie = (text: string) =>
  text.replace(/^(\s*)(?!pie\b|title\b|showData\b|acc\w+\b|%%)([^":\n][^":\n]*?)\s*:\s*(\d[\d.]*)\s*$/gm, '$1"$2" : $3');

/** A sequence message ends at a `;`, so one in its words is written as its code. */
const repairSequence = (text: string) =>
  text.replace(/^(\s*[^:\n]*(?:->>|-->>|->|-->|-x|--x|-\)|--\))[^:\n]*:)([^\n]*)$/gm, (_, head: string, words: string) =>
    head + words.replace(/;(?!\s*$)/g, "#59;"),
  );

/**
 * Other ways to read a diagram that did not draw as written, nearest first:
 * tidied alone, then with the slips models make most often put right (labels
 * that need quotes, an unclosed group, a flowchart arrow short of a dash).
 * Empty when there is nothing to change.
 */
export function repairDiagram(source: string): string[] {
  const clean = tidy(source);
  const fixed = isFlow(clean)
    ? repairFlow(clean)
    : /^\s*pie\b/.test(clean)
      ? repairPie(clean)
      : /^\s*sequenceDiagram\b/.test(clean)
        ? repairSequence(clean)
        : clean;
  return [...new Set([clean, fixed])].filter((text) => text && text !== source);
}

// -------------------------------------------------------------------- charts

/** Why a chart is shown as its source instead. */
export type ChartProblem = "syntax" | "remote";

type Json = Record<string, unknown>;
const isObject = (value: unknown): value is Json => !!value && typeof value === "object" && !Array.isArray(value);

/**
 * A chart's description, made safe to draw: data only from the block itself
 * (an address would be asked for without the person knowing), and controls
 * that stay in the chart (`bind.element` can name any part of the page).
 */
export function readChart(source: string): { spec: Json } | { problem: ChartProblem; detail?: string } {
  let spec: unknown;
  try {
    spec = JSON.parse(source);
  } catch (error) {
    // Trailing commas and comments are the usual slips in hand-written JSON.
    try {
      spec = JSON.parse(lenient(source));
    } catch {
      return { problem: "syntax", detail: error instanceof Error ? error.message : undefined };
    }
  }
  if (!isObject(spec)) return { problem: "syntax" };
  let remote: string | undefined;
  const visit = (value: unknown, key: string, depth: number): void => {
    if (depth > 60 || remote !== undefined) return;
    if (Array.isArray(value)) return value.forEach((item) => visit(item, key, depth + 1));
    if (!isObject(value)) return;
    if ((key === "data" || key === "from") && typeof value.url === "string") {
      remote = value.url;
      return;
    }
    if (key === "bind") delete value.element;
    for (const [name, item] of Object.entries(value)) {
      // Rows of data are values, not description.
      if (name === "values" || name === "datasets") continue;
      visit(item, name, depth + 1);
    }
  };
  visit(spec, "", 0);
  return remote === undefined ? { spec } : { problem: "remote", detail: remote };
}

/** JSON with its comments and trailing commas taken out, strings left as they are. */
function lenient(source: string) {
  return source
    .replace(/("(?:\\.|[^"\\])*")|\/\/[^\n]*|\/\*[\s\S]*?\*\//g, (_, text?: string) => text ?? "")
    .replace(/("(?:\\.|[^"\\])*")|,(?=\s*[}\]])/g, (_, text?: string) => text ?? "");
}

/** Whether a chart has controls of its own to show (a slider, a menu), so it is made live at once. */
export function chartHasControls(spec: unknown): boolean {
  if (Array.isArray(spec)) return spec.some(chartHasControls);
  if (!isObject(spec)) return false;
  return Object.entries(spec).some(
    ([key, value]) =>
      key !== "values" && key !== "datasets" && ((key === "bind" && isObject(value)) || chartHasControls(value)),
  );
}

/** A file name for a saved figure: its title when it has one. */
export function figureName(kind: FigureKind, source: string) {
  const title =
    kind === "diagram"
      ? /^\s*(?:title\s*:?|pie\s+(?:showData\s+)?title)\s+(.+)$/m.exec(source)?.[1]
      : /"title"\s*:\s*"((?:\\.|[^"\\])*)"/.exec(source)?.[1];
  const safe = title
    ?.normalize("NFKC")
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60)
    .toLowerCase();
  return safe || kind;
}
