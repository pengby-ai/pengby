/*
 * What the window knows about external engines, worked out from what the
 * server says: the engines it lists (`GET /v1/engines`) and what each chat
 * can do (`Thread.capabilities`). No rule here names an engine; one the
 * server adds tomorrow behaves as its own description says.
 */
import type * as T from "@haarness/sdk";
import { MODES, type Mode } from "./approval-mode";
import { reasoningLevels } from "./reasoning";

/** What a server must say before the window shows anything of engines. */
export const ENGINES = "engines.v1";
/** The model a chat names while its engine picks one itself. */
export const ENGINE_CHOICE = "default";

/** Everything a chat can do, each answered. */
export interface Capabilities {
  steer: boolean;
  queue: boolean;
  compact: boolean;
  btw: boolean;
  rollbackConversation: boolean;
  forkNative: boolean;
  forkAtItem: boolean;
  approvalModes: readonly Mode[];
  policyEnforcement: T.PolicyEnforcement;
  hostMcpBridge: boolean;
  customAgents: boolean;
  subagentApprovals: boolean;
  promoteToThread: boolean;
}
/** Pengby's own chats, and every chat of a server that says nothing of it. */
export const NATIVE: Capabilities = {
  steer: true,
  queue: true,
  compact: true,
  btw: true,
  rollbackConversation: true,
  forkNative: true,
  forkAtItem: true,
  approvalModes: MODES,
  policyEnforcement: "native",
  hostMcpBridge: false,
  customAgents: true,
  subagentApprovals: true,
  promoteToThread: false,
};
/** Capabilities as a server sent them: what it left out cannot be done. */
export function readCapabilities(sent: T.ThreadCapabilities): Capabilities {
  const modes = MODES.filter((mode) => sent.approvalModes?.includes(mode));
  return {
    steer: !!sent.steer,
    queue: sent.queue !== false,
    compact: !!sent.compact,
    btw: !!sent.btw,
    rollbackConversation: !!sent.rollbackConversation,
    forkNative: !!sent.forkNative,
    forkAtItem: !!sent.forkAtItem,
    // A chat always has a mode, and Review is the one that promises nothing.
    approvalModes: modes.length ? modes : ["review"],
    policyEnforcement: sent.policyEnforcement ?? "native",
    hostMcpBridge: !!sent.hostMcpBridge,
    customAgents: !!sent.customAgents,
    subagentApprovals: !!sent.subagentApprovals,
    promoteToThread: !!sent.promoteToThread,
  };
}

type Runs = Pick<T.Thread, "engine" | "capabilities">;
/** The external engine a chat runs on, by id; empty for Pengby itself. */
export const engineId = (thread?: Pick<T.Thread, "engine"> | null) =>
  thread?.engine?.type === "external" ? thread.engine.instanceId : "";
export const engineRef = (engine: T.EngineInfo): T.EngineRef => ({
  type: "external",
  instanceId: engine.id,
  driverId: engine.driverId,
});
/** The listed engine a chat runs on. A chat can outlive its engine's entry. */
export const threadEngine = (thread: Pick<T.Thread, "engine"> | null | undefined, engines: T.EngineInfo[]) => {
  const id = engineId(thread);
  return id ? engines.find((engine) => engine.id === id) : undefined;
};
/** What `thread` can do: its own word, else its engine's, else all of it. */
export function threadCapabilities(thread: Runs | null | undefined, engines: T.EngineInfo[]): Capabilities {
  if (thread?.capabilities) return readCapabilities(thread.capabilities);
  if (!engineId(thread)) return NATIVE;
  return engineCapabilities(threadEngine(thread, engines));
}
/** What a chat on `engine` can do, before there is one. */
export const engineCapabilities = (engine?: T.EngineInfo): Capabilities =>
  readCapabilities(engine?.capabilities ?? {});

const usable = (engine: T.EngineInfo) => engine.enabled && engine.available;
/** Engines a chat may run on. */
export const directEngines = (engines: T.EngineInfo[]) =>
  engines.filter((engine) => usable(engine) && engine.directEnabled);
/** The engine a new chat starts on while Pengby itself has no model: one known
 * to be signed in, else the first that does not say it is signed out. */
export const firstEngine = (engines: T.EngineInfo[]) =>
  engines.find((engine) => engine.authStatus === "authenticated") ??
  engines.find((engine) => !needsSignIn(engine)) ??
  engines[0];
/** Engines Pengby may hand part of its work to. */
export const delegateEngines = (engines: T.EngineInfo[]) =>
  engines.filter((engine) => usable(engine) && !!engine.delegateEnabled);

/** How a chat gets to `target` (an engine's id, or "" for Pengby):
 * `model` changes only its model, `continue` moves it to another account
 * that can go on with the same session, and `handoff` starts a session over
 * from a summary, which the person agrees to first. */
export function engineSwitch(
  thread: Pick<T.Thread, "engine">,
  target: string,
  engines: T.EngineInfo[],
): "model" | "continue" | "handoff" {
  const from = engineId(thread);
  if (from === target) return "model";
  const group = (id: string) => engines.find((engine) => engine.id === id)?.continuationGroup;
  return from && target && group(from) && group(from) === group(target) ? "continue" : "handoff";
}

const ENGINE_VALUE = "engine:";
/** An engine's model as a picker's value, apart from `provider/model`. */
export const engineModelValue = (engine: string, model: string) => `${ENGINE_VALUE}${engine}/${model}`;
export function parseEngineModel(value: string): { engine: string; model: string } | undefined {
  if (!value.startsWith(ENGINE_VALUE)) return;
  const slash = value.indexOf("/");
  if (slash < 0) return;
  const engine = value.slice(ENGINE_VALUE.length, slash);
  const model = value.slice(slash + 1);
  return engine && model ? { engine, model } : undefined;
}

/** Whether the person has to sign in before `engine` can answer. */
export const needsSignIn = (engine: T.EngineInfo) => engine.authStatus === "signed_out";
/** The allowance closest to its end, when one is worth a word. */
export function tightestQuota(engine: T.EngineInfo): T.EngineQuotaWindow | undefined {
  return (engine.quotas ?? []).reduce<T.EngineQuotaWindow | undefined>(
    (tightest, quota) => (!tightest || quota.usedPercent > tightest.usedPercent ? quota : tightest),
    undefined,
  );
}
/** A share of an allowance, whole and within its bar. */
export const quotaPercent = (quota: T.EngineQuotaWindow) =>
  Math.round(Math.min(100, Math.max(0, quota.usedPercent)));

/** One or two letters for an engine with no drawing of its own: its words'
 * initials ("Claude Code" is CC), or its name's first letter. */
export function monogram(name: string) {
  const words = name.match(/[\p{L}\p{N}]+/gu) ?? ["?"];
  return words
    .slice(0, 2)
    .map((word) => Array.from(word)[0])
    .join("")
    .toLocaleUpperCase("en");
}

/** The mode the person set for every chat on `engine`, "" when each chat's
 * approval mode decides. The server's `defaultMode` is that setting, or,
 * once the engine has been asked, the mode its own session opened in, which
 * nobody chose; `known` is what this window saw set or read before then. */
export function configuredMode(engine: T.EngineInfo, known?: string): string {
  if (known !== undefined) return known;
  const mode = engine.defaultMode ?? "";
  if (!mode || !engine.modes?.length) return mode;
  const option = engine.modes.find((item) => item.id === mode);
  return option?.approvalMode === "auto" || option?.approvalMode === "yolo" ? mode : "";
}
/** The model of `engine` a chat on `model` runs, as far as it is known: which
 * one the engine picks itself is not told once the person set another for new
 * chats. */
export function modelRun(engine: Pick<T.EngineInfo, "model" | "defaultModel"> | undefined, model?: string | null) {
  if (model && model !== ENGINE_CHOICE) return model;
  return engine?.model ? ENGINE_CHOICE : (engine?.defaultModel ?? undefined);
}
/** The efforts `engine` takes with `model`; with none named, every one that
 * any of its models takes, in the order they are listed. */
export const engineEfforts = (engine: Pick<T.EngineInfo, "models"> | undefined, model?: string | null) =>
  reasoningLevels(
    (engine?.models ?? []).filter((item) => !model || item.id === model).flatMap((item) => item.reasoningEfforts ?? []),
  );
/** The effort `engine` is set to, where a chat's `model` takes it: what a
 * message that names none runs at. */
export function engineEffort(engine: T.EngineInfo | undefined, model?: string | null) {
  const effort = engine?.effort;
  if (!engine || !effort) return undefined;
  const run = modelRun(engine, model);
  return !wasAsked(engine) || (run && engineEfforts(engine, run).includes(effort)) ? effort : undefined;
}
/** Whether an engine's list has been read from the engine itself, rather
 * than from what Pengby knows of it. */
export const wasAsked = (engine: T.EngineInfo) => !!engine.models?.length;

/** `engine` as the server lists it now, with what it last said of itself
 * while it waits to be asked again: a changed setting makes the server
 * forget its models, account and allowances, which a list that empties and
 * fills again would only show as a flicker. Another program or account
 * starts with nothing. */
export function keepAnswers(before: T.EngineInfo | undefined, engine: T.EngineInfo): T.EngineInfo {
  if (!before || wasAsked(engine) || !wasAsked(before) || !engine.available) return engine;
  if (before.driverId !== engine.driverId || before.binary !== engine.binary || before.configDir !== engine.configDir)
    return engine;
  return {
    ...engine,
    models: before.models,
    modes: before.modes,
    quotas: before.quotas,
    authStatus: before.authStatus,
    authMethods: before.authMethods,
    version: engine.version ?? before.version,
  };
}

/** A limit an engine reported in a chat, in the server's words. */
export interface EngineLimit {
  engineId: string;
  engineName: string;
  message: string;
  resetAt?: string;
  window?: string;
  turnId?: string;
}
export function readLimit(event: Pick<T.EventEnvelope, "payload" | "turnId">): EngineLimit | undefined {
  const payload = event.payload as Record<string, unknown> | null;
  const text = (value: unknown) => (typeof value === "string" && value ? value : undefined);
  const engine = text(payload?.engineId);
  const message = text(payload?.message);
  if (!engine || !message) return;
  return {
    engineId: engine,
    engineName: text(payload?.engineName) ?? engine,
    message,
    resetAt: text(payload?.resetAt),
    window: text(payload?.window),
    turnId: event.turnId ?? undefined,
  };
}
/** Whether a limit still says something about `thread`: not once its chat
 * has moved to another engine, or the allowance has started over. */
export function limitHolds(limit: EngineLimit | undefined, thread: Pick<T.Thread, "engine"> | undefined, now: number) {
  if (!limit || !thread || engineId(thread) !== limit.engineId) return false;
  const reset = limit.resetAt ? Date.parse(limit.resetAt) : NaN;
  return Number.isNaN(reset) || reset > now;
}

/** An engine's install hint taken apart: the command it gives after its
 * colon ("Install it with: …"), or the page it points to. `copy` is what a
 * person takes from it: the command, the address, else its words. */
export function installHint(hint: string): { command?: string; url?: string; copy: string } {
  const command = /:\s+(\S.*)$/.exec(hint)?.[1];
  if (command) return { command, copy: command };
  const url = /https?:\/\/\S+/.exec(hint)?.[0].replace(/[.,;)]+$/, "");
  return url ? { url, copy: url } : { copy: hint };
}

/** An id for an account or program the person names: its words in lower
 * case, joined by dashes, and not one already taken. */
export function engineIdFor(name: string, taken: string[]) {
  const base =
    name
      .normalize("NFKD")
      .replace(/\p{M}+/gu, "")
      .toLowerCase()
      .replace(/[^a-z0-9._-]+/g, "-")
      .replace(/^[^a-z0-9]+|[-._]+$/g, "")
      .slice(0, 56) || "engine";
  const used = new Set([...taken, ...RESERVED]);
  if (!used.has(base)) return base;
  for (let number = 2; ; number++) if (!used.has(`${base}-${number}`)) return `${base}-${number}`;
}
/** Ids the server keeps for itself. */
const RESERVED = ["native", "pengby", "custom", "registry"];

/** A program's arguments as typed on one line: split at spaces, with quotes
 * keeping a phrase whole and a backslash keeping the next character. */
export function splitArguments(line: string): string[] {
  const words: string[] = [];
  let word = "";
  let started = false;
  let quote = "";
  for (let at = 0; at < line.length; at++) {
    const character = line[at];
    if (quote) {
      if (character === quote) quote = "";
      else if (character === "\\" && quote === '"' && /["\\]/.test(line[at + 1] ?? "")) word += line[++at];
      else word += character;
    } else if (character === "'" || character === '"') {
      quote = character;
      started = true;
    } else if (character === "\\" && at + 1 < line.length) {
      word += line[++at];
      started = true;
    } else if (/\s/.test(character)) {
      if (started) words.push(word);
      word = "";
      started = false;
    } else {
      word += character;
      started = true;
    }
  }
  if (started) words.push(word);
  return words;
}
