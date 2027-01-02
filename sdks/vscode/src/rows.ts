/** A chat's items as the rows the view shows. */

import type { FileDiff, Item, PendingPermissionInfo, PendingQuestionInfo } from "../../typescript/src/types.js";
import { unified } from "./diff.ts";
import type { Approval, ChangedFile, Choice, Question, Row } from "./protocol.ts";

const MOST_OUTPUT = 4_000;
const MOST_LINES = 400;

type Json = Record<string, unknown>;

const object = (value: unknown): Json => (value && typeof value === "object" && !Array.isArray(value) ? (value as Json) : {});
const words = (value: unknown): string => (typeof value === "string" ? value.trim() : "");

function clip(text: string, most: number): string {
  return text.length > most ? `${text.slice(0, most)}…` : text;
}

/** What a tool call is about: its command, file, address, or what the server says a mobile or Mac step does. */
export function target(call: unknown): string {
  const args = object(call);
  for (const prepared of ["__mobile", "__mac"]) {
    const summary = words(object(args[prepared]).summary);
    if (summary) return summary;
  }
  for (const key of ["command", "path", "file_path", "url", "pattern", "query", "action", "description", "prompt", "name"]) {
    const value = words(args[key]);
    if (value) return value;
  }
  return "";
}

export function changedFile(diff: FileDiff): ChangedFile {
  // A tool's change usually comes as the file before and after it, and a review's as a patch.
  const lines =
    diff.patch === undefined && !diff.binary && !diff.truncated && (diff.before !== undefined || diff.after !== undefined)
      ? unified(diff.before ?? "", diff.after ?? "")
      : (diff.patch ?? "").split("\n").filter((line) => !/^(diff |index |--- |\+\+\+ |=+$|Index: )/.test(line));
  while (lines.at(-1) === "") lines.pop();
  return {
    file: diff.file,
    additions: diff.additions,
    deletions: diff.deletions,
    lines: lines.slice(0, MOST_LINES),
    ...(lines.length > MOST_LINES || diff.truncated ? { cut: true } : {}),
  };
}

export function diffs(metadata: unknown): FileDiff[] {
  const found = object(metadata).diffs;
  return Array.isArray(found) ? found.filter((diff): diff is FileDiff => typeof object(diff).file === "string") : [];
}

/** Rows by id, in the order they came. A tool's result is told in its call's row. */
export class Rows {
  private readonly rows = new Map<string, Row>();
  private readonly changes = new Map<string, FileDiff[]>();
  /** The row of the latest call with an id: some models count their calls from one again in every step. */
  private readonly calls = new Map<string, string>();
  /** The row each result was told in, for one that comes a second time. */
  private readonly results = new Map<string, string>();

  constructor(private readonly most = 300) {}

  get all(): Row[] {
    return [...this.rows.values()];
  }

  clear(): void {
    for (const map of [this.rows, this.changes, this.calls, this.results]) map.clear();
  }

  /** The change a tool made to `file`, whole. */
  change(row: string, file: string): FileDiff | undefined {
    return this.changes.get(row)?.find((diff) => diff.file === file);
  }

  /** Takes in an item and returns the row it changed, if it shows as one. */
  add(item: Item): Row | undefined {
    const row = this.row(item);
    if (!row) return undefined;
    this.rows.set(row.id, row);
    for (const id of this.rows.keys()) {
      if (this.rows.size <= this.most) break;
      this.rows.delete(id);
      this.changes.delete(id);
    }
    return row;
  }

  /** Forgets an item the server deleted, and says whether it showed as a row. */
  drop(id: string): boolean {
    this.changes.delete(id);
    return this.rows.delete(id);
  }

  /** Marks what still runs as over: the turn ended, and no result will come. */
  settle(): Row[] {
    const settled: Row[] = [];
    for (const [id, row] of this.rows) {
      if (row.kind !== "tool" || row.state !== "running") continue;
      const over: Row = { ...row, state: "failed" };
      this.rows.set(id, over);
      settled.push(over);
    }
    return settled;
  }

  private row(item: Item): Row | undefined {
    const { data, id } = item;
    switch (data.type) {
      case "user_message":
        return data.synthetic ? undefined : { id, kind: "user", text: data.text, ...(data.queued ? { waiting: true } : {}) };
      case "queue_consumed": {
        const row = this.rows.get(data.item_id);
        return row?.kind === "user" ? { id: row.id, kind: "user", text: row.text } : undefined;
      }
      case "assistant_message":
        return data.text.trim() ? { id, kind: "assistant", text: data.text } : undefined;
      case "tool_call":
        this.calls.set(data.call_id, id);
        return {
          id,
          kind: "tool",
          name: data.name,
          target: clip(target(data.arguments), 500),
          state: "running",
          output: "",
          files: [],
        };
      case "tool_result": {
        const at = this.results.get(id) ?? this.calls.get(data.call_id) ?? id;
        this.results.set(id, at);
        const call = this.rows.get(at);
        const changed = diffs(data.metadata);
        if (changed.length) this.changes.set(at, changed);
        return {
          id: at,
          kind: "tool",
          name: data.name,
          target: call?.kind === "tool" ? call.target : "",
          state: data.is_error ? "failed" : "done",
          output: clip(data.output, MOST_OUTPUT),
          files: changed.map(changedFile),
        };
      }
      case "error":
        return { id, kind: "error", text: data.message };
      case "compaction":
        return { id, kind: "note", text: "Earlier messages were summarized to make room." };
      default:
        return undefined;
    }
  }
}

const TITLES: Record<string, string> = {
  bash: "Run a command",
  edit: "Edit a file",
  read: "Read a file",
  external_directory: "Use a folder outside the project",
  webfetch: "Open a web page",
  browser: "Use the browser",
  browser_site: "Use a website",
  computer: "Use this Mac",
  mobile_action: "Use a mobile device",
  workflow: "Run a workflow",
  delegate_harness: "Hand work to another engine",
  doom_loop: "Repeat the same step again",
};

export function approval(pending: PendingPermissionInfo): Approval {
  const kind = pending.permission || pending.operation.split(":")[0] || "";
  const engine = pending.engineName ? `${pending.engineName}: ` : "";
  const patterns = pending.patterns?.length ? pending.patterns.join("\n") : pending.operation;
  const reason = [pending.subagentTitle && `Asked by ${pending.subagentTitle}`, pending.overrideReason, pending.hookReason]
    .filter(Boolean)
    .join(". ");
  return {
    id: pending.permissionId,
    title: engine + (TITLES[kind] ?? (kind ? `Use ${kind}` : "Approve this step")),
    // Whole: what is approved is never shortened out of sight.
    subject: target(pending.detail) || patterns,
    lines: proposed(pending.detail),
    ...(reason ? { reason } : {}),
    choices: choices(pending),
  };
}

/** The change a file tool asks to make, as lines of a diff: whole, since it is what the answer allows. */
export function proposed(detail: unknown): string[] {
  const args = object(detail);
  const marked = (mark: string, text: unknown) =>
    typeof text === "string" && text ? text.replace(/\n$/, "").split("\n").map((line) => mark + line) : [];
  if (typeof args.patch === "string") return args.patch.split("\n");
  if (Array.isArray(args.edits)) return args.edits.flatMap((edit) => proposed(edit));
  if (typeof args.content === "string") return marked("+", args.content);
  return [...marked("-", args.old), ...marked("+", args.new)];
}

function choices(pending: PendingPermissionInfo): Choice[] {
  // An engine takes only the answers it offers.
  if (pending.options?.length) {
    return pending.options.map((option) => ({
      id: `option:${option.id}`,
      label: option.label,
      tone: option.kind.startsWith("reject") ? "deny" : option.kind === "allow_once" ? "allow" : "always",
    }));
  }
  return [
    { id: "once", label: "Allow", tone: "allow" },
    ...(pending.allowAlways === false
      ? []
      : [
          {
            id: "always",
            label: "Always in this session",
            tone: "always",
            ...(pending.alwaysPatterns?.length ? { covers: pending.alwaysPatterns.join("\n") } : {}),
          } as const,
        ]),
    { id: "reject", label: "Reject", tone: "deny" },
  ];
}

export function question(pending: PendingQuestionInfo): Question {
  const offered = pending.choices ?? [];
  return {
    id: pending.questionId,
    prompt: pending.prompt,
    choices: offered,
    multiple: pending.multiple === true,
    custom: pending.custom !== false || !offered.length,
  };
}
