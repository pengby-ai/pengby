/** A chat's items as the rows the view shows. */

import type { EngineInfo, FileDiff, Item, ItemData, PendingPermissionInfo, PendingQuestionInfo } from "../../typescript/src/types.js";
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

/* Steps with words of their own */

/** A tool's name without the prefix some models put before it. */
const bare = (name: string) => name.replace(/^(?:functions\.)+/i, "");

/** The tools whose calls hand work to an agent. It may go on after the call is answered. */
const handsOut = (name: string) => name === "task" || name === "delegate_harness";

/** `server / tool`, for a tool as Pengby names it or as its server does. */
function serverTool(tool: string, server = ""): string {
  const [, from, own] = /^(?:mcp|ext)__(.+?)__(.+)$/.exec(tool) ?? [undefined, server, tool];
  return [from, own].filter(Boolean).join(" / ");
}

/** The tool an engine reaches through Pengby: the resource it reads, or the tool and its server. */
function reached(args: Json): string {
  const tool = words(args.tool);
  if (!/^mcp_resource_(?:list|read)$/.test(tool)) return serverTool(tool, words(args.server));
  const inner = object(given(args.arguments));
  return [words(inner.server), words(inner.uri) || "resources"].filter(Boolean).join(" / ");
}

/** Arguments as a value: some models write them as text, which the server reads too. */
function given(value: unknown): unknown {
  if (typeof value !== "string") return value;
  try {
    return JSON.parse(value);
  } catch {
    return value;
  }
}

/** Who an engine's work went to, in the names a person knows. `told` is what the server said of it since. */
function worker(args: Json, told: Json, engines: readonly EngineInfo[]): { engine: string; about: string } {
  const id = words(told.engineId) || words(args.engine);
  const known = engines.find((engine) => engine.id === id || engine.aliases?.includes(id));
  const model = words(told.model) || words(args.model);
  const name = words(told.modelName) || words(args.modelName) || known?.models?.find((one) => one.id === model)?.name || model;
  return {
    engine: words(told.engineName) || words(args.engineName) || known?.name || id,
    about: [name, words(told.effort) || words(args.effort)].filter(Boolean).join(" · "),
  };
}

/** What a step's row calls it and says it is about. */
export function step(called: string, call: unknown, told: unknown = {}, engines: readonly EngineInfo[] = []): { name: string; target: string; about?: string } {
  const args = object(call);
  switch (bare(called)) {
    case "pengby_skill":
      return { name: "Read skill", target: words(args.name) };
    case "pengby_mcp_tools":
      return { name: "Look up MCP tools", target: [words(args.query), words(args.server)].filter(Boolean).join(" in ") };
    case "pengby_mcp_call":
      return { name: "Use MCP tool", target: reached(args) };
    case "delegate_harness": {
      const { engine, about } = worker(args, object(told), engines);
      const task = (words(args.description) || words(args.prompt)).replace(/\s+/g, " ");
      return { name: "Delegate", target: [engine, task].filter(Boolean).join(" · "), ...(about ? { about } : {}) };
    }
    case "task": {
      // One of Pengby's own agents, which an engine may run.
      const { engine, about } = worker({}, object(told), engines);
      return { name: called, target: target(args), ...(engine ? { about: [engine, about].filter(Boolean).join(" · ") } : {}) };
    }
    default:
      return { name: called, target: target(args) };
  }
}

/** How work that was handed out ended; nothing while it goes on. */
function ending(state: unknown): "done" | "failed" | undefined {
  if (state === "done" || state === "completed") return "done";
  if (state === "failed" || state === "error" || state === "cancelled" || state === "interrupted") return "failed";
  return undefined;
}

/** How the work stood when its call was answered. An answer that only says it goes on in the background is no end. */
function standing(result: Extract<ItemData, { type: "tool_result" }>): "running" | "done" | "failed" {
  if (result.is_error) return "failed";
  const told = object(result.metadata);
  const state = words(told.state) || /^<task\b[^>]*\bstate="([^"]+)"/.exec(result.output)?.[1];
  return ending(state) ?? (state === "running" || told.background === true ? "running" : "done");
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

type Step = Extract<Row, { kind: "tool" }>;

/** Rows by id, in the order they came. A tool's result is told in its call's row. */
export class Rows {
  private readonly rows = new Map<string, Row>();
  private readonly changes = new Map<string, FileDiff[]>();
  /** The row of the latest call with an id: some models count their calls from one again in every step. */
  private readonly calls = new Map<string, string>();
  /** The row each result was told in, for one that comes a second time. */
  private readonly results = new Map<string, string>();
  /** What the calls that hand work out were given, and were told of it, by row. */
  private readonly handed = new Map<string, { name: string; args: unknown; told: unknown }>();
  /** The rows that tell of an agent's turn, and how it ended. A call that adds to work under way has a row of its own. */
  private readonly work = new Map<string, { rows: Set<string>; ended?: "done" | "failed" }>();
  /** The turn each waiting message was sent into. */
  private readonly sentInto = new Map<string, string | null | undefined>();
  /** Messages the agent has read: what is heard late does not make them wait again. */
  private readonly consumed = new Set<string>();
  private engines: readonly EngineInfo[] = [];

  constructor(private readonly most = 300) {}

  get all(): Row[] {
    return [...this.rows.values()];
  }

  clear(): void {
    for (const map of [this.rows, this.changes, this.calls, this.results, this.handed, this.work, this.sentInto, this.consumed]) map.clear();
  }

  has(id: string): boolean {
    return this.rows.has(id);
  }

  /** Whether `id` is a message the agent has not read yet. */
  waits(id: string): boolean {
    const row = this.rows.get(id);
    return row?.kind === "user" && row.waiting === true;
  }

  /** The change a tool made to `file`, whole. */
  change(row: string, file: string): FileDiff | undefined {
    return this.changes.get(row)?.find((diff) => diff.file === file);
  }

  /** Takes in an item and returns the row it changed, if it shows as one. */
  add(item: Item): Row | undefined {
    return this.take(item)[0];
  }

  /** The same, with every row it changed: several may tell of the same work. */
  take(item: Item): Row[] {
    const own = this.row(item);
    const changed = item.data.type === "task_state" ? this.state(item.data) : own ? [own] : [];
    for (const row of changed) this.rows.set(row.id, row);
    for (const id of this.rows.keys()) {
      if (this.rows.size <= this.most) break;
      this.drop(id);
    }
    return changed;
  }

  /** Forgets an item the server deleted, and says whether it showed as a row. */
  drop(id: string): boolean {
    for (const map of [this.changes, this.handed, this.sentInto]) map.delete(id);
    return this.rows.delete(id);
  }

  /** A message waits no longer: the agent read it, or its turn is over. */
  read(id: string): Row | undefined {
    this.consumed.add(id);
    this.sentInto.delete(id);
    const row = this.rows.get(id);
    if (row?.kind !== "user" || !row.waiting) return undefined;
    const read: Row = { id, kind: "user", text: row.text };
    this.rows.set(id, read);
    return read;
  }

  /**
   * Marks what is over, when `turn` is the one that runs, or none does: a message sent into another turn waits no longer,
   * and without a turn no result will come. Work in the background goes on without one.
   */
  settle(turn?: string): Row[] {
    const settled: Row[] = [];
    for (const [id, row] of this.rows) {
      if (row.kind === "user" && row.waiting && (!turn || this.sentInto.get(id) !== turn)) settled.push(this.read(id)!);
      if (turn || row.kind !== "tool" || row.state !== "running" || row.background) continue;
      const over: Row = { ...row, state: "failed" };
      this.rows.set(id, over);
      settled.push(over);
    }
    return settled;
  }

  /** Learns what engines and their models are called, and returns the rows that read differently now. */
  name(engines: readonly EngineInfo[]): Row[] {
    this.engines = engines;
    const changed: Row[] = [];
    for (const [id, { name, args, told }] of this.handed) {
      const row = this.rows.get(id);
      if (row?.kind !== "tool") continue;
      const now: Row = { ...row, ...this.step(name, args, told) };
      if (now.target === row.target && now.about === row.about) continue;
      this.rows.set(id, now);
      changed.push(now);
    }
    return changed;
  }

  private step(name: string, args: unknown, told?: unknown): Pick<Step, "name" | "target" | "about"> {
    const words = step(name, args, told, this.engines);
    return { ...words, target: clip(words.target, 500) };
  }

  /** How work that was handed out stands. What came last does not count: a start may be told after a quick end. */
  private state({ call_id, child_turn_id, state }: Extract<ItemData, { type: "task_state" }>): Row[] {
    const work = this.work.get(child_turn_id) ?? { rows: new Set() };
    this.work.set(child_turn_id, work);
    const end = ending(state);
    const call = this.calls.get(call_id);
    // By its call's id only at first: by the time long work ends, another call may have that id.
    if (call && this.handed.has(call) && !work.ended && (!end || !work.rows.size)) work.rows.add(call);
    work.ended ??= end;
    return [...work.rows].flatMap((id): Row[] => {
      const row = this.rows.get(id);
      if (row?.kind !== "tool" || row.state !== "running" || (!work.ended && state !== "background")) return [];
      const { background: _, ...rest } = row;
      return [work.ended ? { ...rest, state: work.ended } : { ...rest, background: true }];
    });
  }

  private row(item: Item): Row | undefined {
    const { data, id } = item;
    switch (data.type) {
      case "user_message": {
        if (data.synthetic) return undefined;
        const waiting = data.queued === true && !this.consumed.has(id);
        if (waiting) this.sentInto.set(id, item.turnId);
        // A command shows as the line it was typed as, and not as the prompt it became.
        return { id, kind: "user", text: data.command_line || data.text, ...(waiting ? { waiting } : {}) };
      }
      case "queue_consumed":
        return this.read(data.item_id);
      case "assistant_message":
        return data.text.trim() ? { id, kind: "assistant", text: data.text } : undefined;
      case "tool_call": {
        const before = this.rows.get(id);
        if (!before) this.calls.set(data.call_id, id);
        const told = this.handed.get(id)?.told;
        if (handsOut(bare(data.name))) this.handed.set(id, { name: data.name, args: data.arguments, told });
        const said = this.step(data.name, data.arguments, told);
        // A call told again keeps what came of it.
        if (before?.kind === "tool") return { ...before, ...said };
        return { id, kind: "tool", ...said, state: "running", output: "", files: [] };
      }
      case "tool_result": {
        const at = this.results.get(id) ?? this.calls.get(data.call_id) ?? id;
        this.results.set(id, at);
        const call = this.rows.get(at);
        const changed = diffs(data.metadata);
        if (changed.length) this.changes.set(at, changed);
        const row: Step = {
          id: at,
          kind: "tool",
          ...(call?.kind === "tool" ? { name: call.name, target: call.target } : this.step(data.name, {})),
          state: data.is_error ? "failed" : "done",
          output: clip(data.output, MOST_OUTPUT),
          files: changed.map(changedFile),
        };
        return handsOut(bare(data.name)) ? this.answered(row, data) : row;
      }
      case "error":
        return { id, kind: "error", text: data.message };
      case "compaction":
        return { id, kind: "note", text: "Earlier messages were summarized to make room." };
      default:
        return undefined;
    }
  }

  /** The row of a call that handed work out, now that it is answered: the work may be over, or go on. */
  private answered(row: Step, result: Extract<ItemData, { type: "tool_result" }>): Row {
    const handed = { name: result.name, args: this.handed.get(row.id)?.args, told: result.metadata };
    this.handed.set(row.id, handed);
    const said = { ...row, ...this.step(handed.name, handed.args, handed.told) };
    const state = standing(result);
    if (state !== "running") return { ...said, state };
    const ended = [...this.work.values()].find(({ rows }) => rows.has(row.id))?.ended;
    return ended ? { ...said, state: ended } : { ...said, state, background: true };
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
  pengby_skill: "Load one of your skills",
  pengby_mcp_tools: "Look up MCP tools",
  pengby_mcp_call: "Use an MCP tool",
  doom_loop: "Repeat the same step again",
};

export function approval(pending: PendingPermissionInfo): Approval {
  const kind = pending.permission || pending.operation.split(":")[0] || "";
  const engine = pending.engineName ? `${pending.engineName}: ` : "";
  const patterns = pending.patterns?.length ? pending.patterns.join("\n") : pending.operation;
  const reason = [
    ...(kind === "delegate_harness" ? destination(object(pending.detail)) : []),
    pending.subagentTitle && `Asked by ${pending.subagentTitle}`,
    pending.overrideReason,
    pending.hookReason,
  ]
    .filter(Boolean)
    .join(". ");
  return {
    id: pending.permissionId,
    title: engine + (TITLES[overMcp(kind) ? "pengby_mcp_call" : kind] ?? (kind ? `Use ${kind}` : "Approve this step")),
    // Whole: what is approved is never shortened out of sight.
    subject: subject(kind, object(pending.detail)) || patterns,
    lines: overMcp(kind) ? [] : proposed(pending.detail),
    ...(reason ? { reason } : {}),
    choices: choices(pending),
  };
}

/** An MCP server's tool, asked for by its own name or through Pengby. */
const overMcp = (kind: string) => kind === "pengby_mcp_call" || kind.startsWith("mcp__");

/** What an approval is about. Work for an engine is the whole task, and an MCP tool comes with what it is given. */
function subject(kind: string, detail: Json): string {
  if (kind === "delegate_harness") return words(detail.prompt) || target(detail);
  if (kind === "pengby_mcp_tools") return step(kind, detail).target;
  if (!overMcp(kind)) return target(detail);
  const shared = kind === "pengby_mcp_call";
  const args = Object.entries(object(shared ? given(detail.arguments) : detail)).filter(([key]) => !key.startsWith("__"));
  return [shared ? reached(detail) : serverTool(kind), args.length ? JSON.stringify(Object.fromEntries(args), null, 2) : ""].filter(Boolean).join("\n");
}

/** Where work goes that is about to be handed out, and what the engine may do there. */
function destination(detail: Json): string[] {
  const { engine, about } = worker(detail, {}, []);
  const to = [words(detail.agent), engine, about].filter(Boolean).join(" · ");
  return [to && `Goes to ${to}`, words(detail.sandbox).replace(/\.$/, "")];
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
