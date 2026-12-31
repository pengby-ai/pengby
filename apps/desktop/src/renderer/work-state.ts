import type { GoalState, Item, LoopConfig, WorkflowDefinition, WorkflowRun, WorkflowRunAgent } from "@haarness/sdk";

/**
 * What goes on in a chat beyond the reply at hand: a goal it works towards,
 * a message it repeats, the workflows it started. The strip above the message
 * box (WorkStrip.tsx) and the workflow window (WorkflowRuns.tsx) read it here.
 */

/** Whether a goal is still something to follow. */
export const goalOpen = (goal: GoalState | undefined): goal is GoalState =>
  !!goal && goal.status !== "complete" && goal.status !== "cleared";

export function goalProgress(goal: GoalState) {
  const criteria = goal.criteria ?? [];
  return { met: criteria.filter((item) => item.satisfied).length, total: criteria.length };
}

/** A server time: seconds or milliseconds since 1970. */
const milliseconds = (time: number) => (time < 1e11 ? time * 1000 : time);

/**
 * How long a goal has been worked on, in milliseconds. The server counts a
 * turn once it ends, so the one running now is added from its start.
 */
export function goalTime(goal: GoalState, workingSince: number | undefined, now: number) {
  const counted = (goal.timeUsedSeconds ?? 0) * 1000;
  if (goal.status !== "active" || workingSince === undefined) return counted;
  return counted + Math.max(0, now - Math.max(workingSince, milliseconds(goal.createdAt)));
}

/** A goal's words and what must hold for it to be met, as one text for the agent. */
export function goalText(objective: string, criteria: readonly string[], heading: string) {
  const lines = criteria.map((line) => line.replace(/^\s*[-*•]\s*/, "").trim()).filter(Boolean);
  const words = objective.trim();
  return lines.length ? `${words}\n\n${heading}\n${lines.map((line) => `- ${line}`).join("\n")}` : words;
}

/** The same text apart again, so an edited goal opens as it was written. */
export function goalParts(goal: Pick<GoalState, "goal" | "criteria">): { objective: string; criteria: string[] } {
  const known = (goal.criteria ?? []).map((item) => item.text);
  const listed = /^([\s\S]*?)\n\n[^\n]+:\n((?:- [^\n]*(?:\n|$))+)$/.exec(goal.goal.trim());
  if (!listed) return { objective: goal.goal.trim(), criteria: known };
  const written = listed[2].trim().split("\n").map((line) => line.slice(2));
  return { objective: listed[1].trim(), criteria: known.length ? known : written };
}

// --------------------------------------------------------------------- loops

export const LOOP_LIMITS = { least: 30, most: 86_400 };

/** `30s`, `5m`, `2h`, or a bare number of minutes, in seconds. */
export function parseInterval(text: string): number | undefined {
  const match = /^(\d+(?:\.\d+)?)\s*(s|sec|m|min|h|hr)?$/i.exec(text.trim());
  if (!match) return undefined;
  const unit = (match[2] ?? "m").toLowerCase()[0];
  const seconds = Math.round(Number(match[1]) * (unit === "s" ? 1 : unit === "h" ? 3600 : 60));
  return seconds >= LOOP_LIMITS.least && seconds <= LOOP_LIMITS.most ? seconds : undefined;
}

/** What a `/loop …` message asks for: undefined for any other message. */
export function loopCommand(
  text: string,
): { kind: "stop" } | { kind: "start"; seconds: number; prompt: string } | { kind: "help" } | undefined {
  const match = /^\/loop(?:\s+([\s\S]*))?$/i.exec(text.trim());
  if (!match) return undefined;
  const words = match[1]?.trim() ?? "";
  if (/^stop$/i.test(words)) return { kind: "stop" };
  const parts = /^(\S+)\s+([\s\S]+)$/.exec(words);
  const seconds = parts ? parseInterval(parts[1]) : undefined;
  return seconds ? { kind: "start", seconds, prompt: parts![2].trim() } : { kind: "help" };
}

/** A repeat's interval as the reader's language writes it: "5m", "1h 30m". */
export function intervalText(seconds: number, locale: string) {
  const unit = (value: number, name: "hour" | "minute" | "second") =>
    new Intl.NumberFormat(locale, { style: "unit", unit: name, unitDisplay: "narrow" }).format(value);
  const parts = [
    [Math.floor(seconds / 3600), "hour"],
    [Math.floor((seconds % 3600) / 60), "minute"],
    [Math.round(seconds % 60), "second"],
  ] as const;
  return parts.filter(([value]) => value).map(([value, name]) => unit(value, name)).join(" ");
}

/** How many times a chat has sent its repeated message, as far as its loaded history says. */
export const loopRuns = (items: readonly Item[], loop: Pick<LoopConfig, "prompt">) =>
  items.filter((item) => item.data.type === "user_message" && item.data.text.trim() === loop.prompt.trim()).length;

/** The time left until the next repeat: the wait starts when the last turn ends. */
export function loopWait(loop: Pick<LoopConfig, "intervalSeconds">, ended: number | undefined, now: number) {
  return ended === undefined ? undefined : Math.max(0, ended + loop.intervalSeconds * 1000 - now);
}

// ----------------------------------------------------------------- workflows

export const runOpen = (run: Pick<WorkflowRun, "status">) => run.status === "running" || run.status === "paused";
/** Whether a chat started this run (or is the chat the run works in). */
export const runOf = (run: WorkflowRun, chat: string) => run.definition.launchThreadId === chat || run.threadId === chat;

export interface WorkflowStage {
  title: string;
  detail?: string;
  status: "waiting" | "running" | "completed" | "failed" | "cancelled";
  agents: WorkflowRunAgent[];
}

/**
 * A run's phases in order, each with the agents it started: the ones its
 * definition names, then any it entered besides, then agents outside a phase.
 */
export function workflowStages(run: WorkflowRun): WorkflowStage[] {
  const agents = run.agents ?? [];
  const stages = new Map<string, WorkflowStage>();
  const stage = (title: string, detail?: string | null) => {
    let made = stages.get(title);
    if (!made) stages.set(title, (made = { title, detail: detail ?? undefined, status: "waiting", agents: [] }));
    return made;
  };
  for (const phase of run.definition.meta.phases ?? []) stage(phase.title, phase.detail);
  for (const log of run.logs ?? []) if (log.phase) stage(log.phase);
  if (run.phase) stage(run.phase);
  for (const agent of agents) stage(agent.phase ?? "").agents.push(agent);
  const list = [...stages.values()];
  const reached = list.findLastIndex((item) => item.title === run.phase || item.agents.length > 0);
  list.forEach((item, index) => {
    const has = (status: WorkflowRunAgent["status"]) => item.agents.some((agent) => agent.status === status);
    if (has("running")) item.status = run.status === "running" ? "running" : "cancelled";
    else if (index < reached) item.status = has("failed") && !has("completed") ? "failed" : "completed";
    else if (index === reached)
      item.status =
        run.status === "running" || run.status === "paused"
          ? "running"
          : run.status === "completed"
            ? "completed"
            : run.status === "failed"
              ? "failed"
              : "cancelled";
  });
  return list;
}

/** The most agents drawn one by one in a phase; more are counted together. */
const DRAWN_AGENTS = 8;

/**
 * A run as a diagram for the same renderer replies use: one box per phase,
 * its agents inside, one phase after the other. `say` words the parts a
 * reader sees; `colors` are plain values of the theme.
 */
export function workflowDiagram(
  stages: readonly WorkflowStage[],
  say: { agents: (count: number) => string; time: (agent: WorkflowRunAgent) => string; loose: string },
  colors: { done: string; running: string; failed: string; quiet: string; ground: string; text: string; muted: string },
) {
  const words = (text: string) =>
    `"${text.replace(/\s+/g, " ").trim().slice(0, 60).replace(/&/g, "#amp;").replace(/"/g, "#quot;").replace(/</g, "#lt;").replace(/>/g, "#gt;").replace(/`/g, "'")}"`;
  const lines = ["flowchart LR"];
  const mark = { completed: "done", running: "running", failed: "failed", cancelled: "quiet", waiting: "waiting" } as const;
  stages.forEach((stage, index) => {
    const title = stage.title || say.loose;
    if (!stage.agents.length) {
      lines.push(`  p${index}[${words(title)}]:::${mark[stage.status]}`);
      return;
    }
    lines.push(`  subgraph p${index}[${words(title)}]`, "    direction TB");
    const drawn = stage.agents.length > DRAWN_AGENTS ? stage.agents.slice(0, DRAWN_AGENTS - 1) : stage.agents;
    drawn.forEach((agent, at) => {
      const time = say.time(agent);
      lines.push(`    a${index}_${at}[${words((agent.label || agent.agent || agent.id) + (time ? ` · ${time}` : ""))}]:::${mark[agent.status]}`);
    });
    if (drawn.length < stage.agents.length) {
      const rest = stage.agents.slice(drawn.length);
      const status = rest.some((agent) => agent.status === "running") ? "running" : rest.some((agent) => agent.status === "failed") ? "failed" : "completed";
      lines.push(`    a${index}_more[${words(say.agents(rest.length))}]:::${mark[status]}`);
    }
    lines.push("  end");
  });
  for (let index = 1; index < stages.length; index++) lines.push(`  p${index - 1} --> p${index}`);
  const kind = (name: string, stroke: string, text: string, more = "") =>
    lines.push(`  classDef ${name} fill:${colors.ground},stroke:${stroke},color:${text}${more}`);
  kind("done", colors.done, colors.text);
  kind("running", colors.running, colors.text, ",stroke-width:2px");
  kind("failed", colors.failed, colors.text);
  kind("quiet", colors.quiet, colors.muted);
  kind("waiting", colors.quiet, colors.muted, ",stroke-dasharray:4 4");
  return lines.join("\n");
}

/** What a start form's fields hold, as the arguments the workflow takes. */
export function startArguments(
  definition: Pick<WorkflowDefinition, "dialect" | "meta">,
  values: Readonly<Record<string, string | boolean>>,
): Record<string, unknown> | undefined {
  const declared = Object.entries(definition.meta.arguments ?? {});
  if (!declared.length) {
    const text = String(values.input ?? "").trim();
    if (!text) return undefined;
    // A portable workflow takes any JSON value; other words are its input.
    if (definition.dialect === "claude-portable")
      try {
        return JSON.parse(text);
      } catch {}
    return { input: text };
  }
  const args: Record<string, unknown> = {};
  for (const [name, argument] of declared) {
    const value = values[name];
    if (argument.type === "boolean") args[name] = value === true;
    else if (typeof value === "string" && value.trim())
      // Left empty, the workflow's own default counts.
      args[name] = argument.type === "number" ? Number(value) : value;
  }
  return args;
}
