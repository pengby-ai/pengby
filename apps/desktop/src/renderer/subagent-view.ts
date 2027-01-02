/*
 * What a subagent's own chat says of itself at its foot: who does the work, on
 * which model and at what effort, and how the work stands. A subagent keeps
 * all of these from the moment it starts, so they are told, never offered.
 */
import type * as T from "@haarness/sdk";
import { modelName } from "../model-names";
import { agentEngineId } from "./agent-engines";
import { DELEGATE_ENGINE, agentTasks, engineRun, type TaskProgress } from "./agent-tasks";
import { ENGINE_CHOICE, engineId } from "./engines";
import { MODEL_DEFAULT_EFFORT } from "./reasoning";
import { memberWords } from "./swarm-state";

/** Who works in a subagent's chat; what is not known is "". */
export interface SubagentWho {
  /** The external engine's name; "" for Pengby's own agents. */
  engine: string;
  /** The agent. An engine asked for itself has none. */
  agent: string;
  /** Whose model it is, for its mark; "" on an engine. */
  provider: string;
  model: string;
  /** The effort, where one was set: a model's own default is not worth a word. */
  effort: string;
}
type EngineRun = NonNullable<ReturnType<typeof engineRun>>;
type Catalog = { agents: T.AgentProfile[]; engines: T.EngineInfo[]; providers: T.ProviderInfo[] };

/** The name of the model a delegation runs on. An engine's own word comes
 * first, then its list; one that picks the model itself has not named any. */
export function delegatedModel(
  run: Pick<EngineRun, "id" | "model"> | undefined,
  provider: string | undefined,
  id: string | undefined,
  { engines, providers }: Pick<Catalog, "engines" | "providers">,
): string {
  if (!run) return modelName(provider, id, providers);
  if (run.model) return run.model;
  if (!id || id === ENGINE_CHOICE) return "";
  return engines.find((item) => item.id === run.id)?.models?.find((item) => item.id === id)?.name ?? id;
}

/** `run` is what the delegation says of an engine's work, once it is known. */
export function subagentWho(
  thread: T.Thread,
  run: EngineRun | undefined,
  catalog: Catalog,
): SubagentWho {
  const profile = catalog.agents.find((agent) => agent.id === thread.agent);
  const id = engineId(thread);
  // An agent's own effort counts where the agent is what runs: one of Pengby's,
  // or one made for the engine.
  const set = !id || agentEngineId(profile) === id ? (profile?.effort?.trim() ?? "") : "";
  const effort = thread.ultracode ? "ultracode" : run?.effort || set;
  const told = effort === MODEL_DEFAULT_EFFORT ? "" : effort;
  if (!id) {
    const name = delegatedModel(undefined, thread.provider, thread.model, catalog);
    // A model no table knows reads by its id alone, which says little until
    // the lists are in: its provider goes before it.
    const bare = !!name && name === thread.model && !name.includes("/");
    const listed = catalog.providers.some((provider) => provider.id === thread.provider);
    return {
      engine: "",
      agent: thread.agent,
      provider: thread.provider,
      model: bare && !listed && thread.provider ? `${thread.provider}/${name}` : name,
      effort: told,
    };
  }
  const engine = catalog.engines.find((item) => item.id === id)?.name ?? run?.name ?? id;
  // Only an agent made to run on an engine says more than the engine does.
  const agent = run?.agent || (agentEngineId(profile) ? thread.agent : "");
  return {
    engine,
    agent: agent.toLowerCase() === engine.toLowerCase() ? "" : agent,
    provider: "",
    model: delegatedModel({ id, model: run?.model ?? "" }, undefined, thread.model, catalog),
    effort: told,
  };
}
/** The same in one line, for a tooltip. */
export const whoLine = (who: SubagentWho) =>
  [who.agent, who.engine, who.model, who.effort].filter(Boolean).join(" · ");

/** What a parent's `items` and a live report say of the engine that works in
 * the chat `child`: the latest run there, as a chat can be continued. */
export function delegatedRun(
  child: T.Thread,
  items: T.Item[],
  progress: TaskProgress | undefined,
): EngineRun | undefined {
  const known = engineId(child);
  if (!known) return undefined;
  const task = [...agentTasks(items).values()].findLast((item) => item.link?.child_thread_id === child.id);
  const run = engineRun(task ?? {}, progress, known);
  if (!run || run.effort || progress?.engineId || task?.result || task?.call?.name !== DELEGATE_ENGINE) return run;
  // Still at work and not heard from: what it was asked to work at stands in.
  const asked = (task.call.arguments as { effort?: unknown } | null)?.effort;
  return { ...run, effort: typeof asked === "string" ? asked.trim() : "" };
}

/** A subagent's chat has a message box while a word of the person's can still
 * reach the work, and for as long as one they began is in it. */
export const subagentTakesWords = (chat: { working: boolean; steer: boolean; draft: string }) =>
  (chat.working && chat.steer) || !!chat.draft.trim();

export type SubagentState = "running" | "approval" | "question" | "idle" | "completed" | "stopped" | "failed";
/** How the work stands; undefined until a finished chat's last turn is read.
 * A team's member with nothing to do waits for more, where a task is done. */
export function subagentState(now: {
  working: boolean;
  approval: boolean;
  question: boolean;
  last?: T.TurnStatus;
  member?: T.TeamMemberStatus;
}): SubagentState | undefined {
  if (now.working) return now.approval ? "approval" : now.question ? "question" : "running";
  if (now.member === "idle") return "idle";
  switch (now.last) {
    case "completed":
      return "completed";
    case "failed":
      return "failed";
    case "interrupted":
      return "stopped";
    default:
      return undefined;
  }
}
/** Each state in words, as catalog keys. */
export const subagentWords: Record<SubagentState, string> = {
  running: "Running",
  approval: "Needs approval",
  question: "Needs an answer",
  idle: memberWords.idle,
  completed: "Completed",
  stopped: "Stopped",
  failed: "Failed",
};
