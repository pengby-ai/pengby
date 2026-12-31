/*
 * Agents whose file names an external engine to run on (`engine:`), which the
 * server passes on as `AgentProfile.engine`. Choosing one brings a chat to
 * that engine; nothing here turns an engine on or puts another in its place.
 */
import type * as T from "@haarness/sdk";
import { conversationAgents } from "./agent-selection";
import { t } from "./i18n";

type Pinned = Pick<T.AgentProfile, "engine">;

/** The external engine `agent` runs on, by id; "" for Pengby's own agents. */
export const agentEngineId = (agent?: Pinned | null) =>
  agent?.engine && agent.engine !== "native" ? agent.engine : "";

/** Where `agent` runs, and what keeps a chat from starting there now. */
export interface AgentPlace {
  id: string;
  name: string;
  state: "ready" | "unknown" | "off" | "missing" | "closed";
}
/** `on` is the window's own word on whether an engine is on, which is ahead
 * of the server's for one just turned on or off. */
export function agentPlace(
  agent: Pinned | null | undefined,
  engines: T.EngineInfo[],
  on: (engine: T.EngineInfo) => boolean = (engine) => engine.enabled,
): AgentPlace | undefined {
  const id = agentEngineId(agent);
  if (!id) return;
  const engine = engines.find((item) => item.id === id);
  if (!engine) return { id, name: id, state: "unknown" };
  // One that is not installed is off too, and turning it on would not help.
  const state = !engine.available
    ? "missing"
    : !on(engine) || !engine.enabled
      ? "off"
      : engine.directEnabled
        ? "ready"
        : "closed";
  return { id, name: engine.name, state };
}

/** The engine a file's own words mean: its id, or one of its short names. */
export const engineNamed = (name: string, engines: T.EngineInfo[]) => {
  const wanted = name.trim().toLowerCase();
  return (
    engines.find((engine) => engine.id === name.trim()) ??
    engines.find((engine) => engine.aliases?.some((alias) => alias.toLowerCase() === wanted))
  );
};
/** Whether a file's `engine:` leaves its agent on Pengby. */
export const namesPengby = (name?: string | null) => ["", "native", "pengby"].includes(name?.trim().toLowerCase() ?? "");

/** An engine's name beside its agent, and in a word why it is out of reach. */
export function placeLabel(place: AgentPlace) {
  const engine = place.name;
  if (place.state === "unknown") return t("{engine} (not available)", { engine });
  if (place.state === "off") return t("{engine} (off)", { engine });
  if (place.state === "missing") return t("{engine} (not found)", { engine });
  return engine;
}

/** Why no chat can go on as `agent`, and what would change that; "" when one
 * can. */
export function placeRefusal(agent: string, place: AgentPlace | undefined) {
  const about = { agent, engine: place?.name ?? "" };
  switch (place?.state) {
    case "unknown":
      return t('Agent "{agent}" runs on {engine}, which is not available on this server.', about);
    case "off":
      return t('Agent "{agent}" runs on {engine}, which is switched off. Turn it on in Settings → Engines.', about);
    case "missing":
      return t('Agent "{agent}" runs on {engine}, which was not found on this computer.', about);
    case "closed":
      return t('Agent "{agent}" runs on {engine}, which is not set to run chats. Allow that in Settings → Engines.', about);
    default:
      return "";
  }
}

/** The agents the message box offers, in the server's order. Pengby's own
 * follow `basics`: every one of them, or those the chat's engine has a mode
 * for. An agent with an engine of its own is always among them, since
 * choosing it takes the chat there, and then so is the way back. */
export function agentsOffered(agents: T.AgentProfile[], basics?: readonly string[]) {
  const all = conversationAgents(agents);
  if (!basics) return all;
  const own = basics.length || !all.some((agent) => agentEngineId(agent)) ? basics : ["build"];
  return all.filter((agent) => agentEngineId(agent) || own.includes(agent.id));
}

/** Whether `agent` answers in a chat that runs on `engine` ("" for Pengby)
 * as it is. Any other choice starts with a handoff. */
export const answersOn = (agent: Pinned | undefined, engine: string) =>
  !agentEngineId(agent) || agentEngineId(agent) === engine;

/** The agent for a new chat once a model of `engine` ("" for Pengby) was
 * picked for it: one that runs elsewhere gives way to Pengby's usual one. */
export const agentForEngine = (agents: T.AgentProfile[], agent: string, engine: string) =>
  answersOn(agents.find((item) => item.id === agent), engine) ? agent : "build";

/** Agents a chat can hand work to with `@`: one with an engine of its own
 * only where that engine takes work. */
export const delegatesTo = (agent: Pinned, delegates: T.EngineInfo[]) =>
  !agentEngineId(agent) || delegates.some((engine) => engine.id === agentEngineId(agent));
