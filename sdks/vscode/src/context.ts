/** What the editor shows, as text a chat can read: file references, selected code and diagnostics. */

export interface Selection {
  /** Relative to the project, with forward slashes. */
  path: string;
  /** Both count from 1, and both lines are included. */
  startLine: number;
  endLine: number;
  language: string;
  text: string;
}

export type Severity = "error" | "warning";

export interface Problem {
  severity: Severity;
  /** Both count from 1. */
  line: number;
  column: number;
  message: string;
  source?: string;
  code?: string;
}

/** Something that goes with the next message: what the composer calls it, and what the chat gets. */
export interface Attachment {
  id: string;
  label: string;
  text: string;
}

const MOST_TEXT = 100_000;
const MOST_PROBLEMS = 50;

/** `src/file.ts#L10-L42`, or `src/file.ts#L10` for one line. */
export function reference(path: string, startLine: number, endLine = startLine): string {
  const [first, last] = startLine <= endLine ? [startLine, endLine] : [endLine, startLine];
  return first === last ? `${path}#L${first}` : `${path}#L${first}-L${last}`;
}

/**
 * The lines a selection covers. One that ends before the first character of a line does not take that line: it is where
 * the caret lands after selecting whole lines.
 */
export function selectedLines(start: { line: number }, end: { line: number; character: number }): [number, number] {
  const last = end.character === 0 && end.line > start.line ? end.line - 1 : end.line;
  return [start.line + 1, last + 1];
}

/** `text` in a code fence that no fence inside it can close. */
export function fenced(text: string, language = ""): string {
  const longest = Math.max(0, ...[...text.matchAll(/`+/g)].map((run) => run[0].length));
  const fence = "`".repeat(Math.max(3, longest + 1));
  return `${fence}${language.replace(/[^\w+#.-]/g, "")}\n${text.replace(/\n$/, "")}\n${fence}`;
}

function cut(text: string): string {
  return text.length > MOST_TEXT
    ? `${text.slice(0, MOST_TEXT)}\n… (${text.length - MOST_TEXT} more characters left out; the file has them)`
    : text;
}

export function selectionText(selection: Selection): string {
  return `${reference(selection.path, selection.startLine, selection.endLine)}\n${fenced(cut(selection.text), selection.language)}`;
}

export function selectionAttachment(selection: Selection): Attachment {
  const label = reference(selection.path, selection.startLine, selection.endLine);
  return { id: `selection:${label}`, label, text: selectionText(selection) };
}

/** A file's errors, then its warnings, each with where it is. `undefined` when it has neither. */
export function problemsText(path: string, problems: readonly Problem[]): string | undefined {
  if (!problems.length) return undefined;
  const order = { error: 0, warning: 1 };
  const sorted = [...problems].sort(
    (a, b) => order[a.severity] - order[b.severity] || a.line - b.line || a.column - b.column,
  );
  const lines = sorted.slice(0, MOST_PROBLEMS).map((problem) => {
    const from = [problem.source, problem.code].filter(Boolean).join(" ");
    const message = problem.message.trim().replace(/\s*\n\s*/g, " ");
    return `- ${problem.severity} ${path}:${problem.line}:${problem.column}: ${message}${from ? ` (${from})` : ""}`;
  });
  if (sorted.length > MOST_PROBLEMS) lines.push(`- … and ${sorted.length - MOST_PROBLEMS} more`);
  return `Problems the editor reports in ${path}:\n${lines.join("\n")}`;
}

/** `2 errors, 1 warning`. */
export function countProblems(problems: readonly Problem[]): string {
  const count = (severity: Severity) => problems.filter((problem) => problem.severity === severity).length;
  const word = (number: number, name: string) => (number ? `${number} ${name}${number === 1 ? "" : "s"}` : "");
  return [word(count("error"), "error"), word(count("warning"), "warning")].filter(Boolean).join(", ");
}

/** What the editor shows now, for a chat that is not handed the code itself. */
export function editorText(editor: { path: string; lines?: [number, number] }): string {
  return editor.lines
    ? `Open in the editor: ${editor.path}, with ${reference(editor.path, ...editor.lines)} selected.`
    : `Open in the editor: ${editor.path}`;
}

/** The message as the chat gets it: what the person wrote, then everything attached to it. */
export function compose(text: string, attachments: readonly Attachment[], editor?: string): string {
  return [text.trim(), ...attachments.map((attachment) => attachment.text), editor].filter(Boolean).join("\n\n");
}
