import { test } from "node:test";
import assert from "node:assert/strict";
import type { AgentProfile, EngineInfo } from "@haarness/sdk";
import {
  agentEngineId,
  agentForEngine,
  agentPlace,
  agentsOffered,
  answersOn,
  delegatesTo,
  engineNamed,
  namesPengby,
  placeLabel,
  placeRefusal,
} from "../src/renderer/agent-engines";
import { selectConversationAgent } from "../src/renderer/agent-selection";
import { mentionAgents } from "../src/renderer/prompt-context";

// Made-up engines: nothing in this window may know one by name.
const engine = (id: string, more: Partial<EngineInfo> = {}): EngineInfo => ({
  id,
  driverId: id,
  name: id[0].toUpperCase() + id.slice(1),
  description: "",
  protocol: "acp",
  builtin: true,
  available: true,
  enabled: true,
  autoDelegate: false,
  directEnabled: true,
  delegateEnabled: true,
  sandboxDescription: "",
  continuationGroup: id,
  ...more,
});
const agent = (id: string, runsOn?: string, more: Partial<AgentProfile> = {}): AgentProfile => ({
  id,
  name: id,
  description: "",
  hidden: false,
  maxSubagents: 0,
  ...(runsOn === undefined ? {} : { engine: runsOn }),
  ...more,
});
const engines = [
  engine("birch", { aliases: ["bi", "Birch Agent"] }),
  engine("dogwood", { enabled: false }),
  engine("elm", { available: false, enabled: false }),
  engine("cedar", { directEnabled: false }),
];

test("an agent is Pengby's own unless its file names another engine", () => {
  for (const own of [undefined, null, agent("a"), agent("a", "native"), agent("a", undefined, { engine: null })])
    assert.equal(agentEngineId(own), "");
  assert.equal(agentEngineId(agent("a", "birch")), "birch");
  assert.equal(agentPlace(agent("a"), engines), undefined);
  for (const word of [undefined, null, "", " ", "native", "Pengby"]) assert.ok(namesPengby(word), String(word));
  assert.ok(!namesPengby("birch"));
});

test("an agent whose engine cannot run says which, why, and what to do about it", () => {
  const said = (runsOn: string) => {
    const place = agentPlace(agent("a", runsOn), engines)!;
    return [placeLabel(place), placeRefusal("a", place)];
  };
  assert.deepEqual(said("birch"), ["Birch", ""]);
  assert.deepEqual(said("dogwood"), [
    "Dogwood (off)",
    'Agent "a" runs on Dogwood, which is switched off. Turn it on in Settings → Engines.',
  ]);
  assert.deepEqual(said("elm"), [
    "Elm (not found)",
    'Agent "a" runs on Elm, which was not found on this computer.',
  ]);
  assert.deepEqual(said("fir"), [
    "fir (not available)",
    'Agent "a" runs on fir, which is not available on this server.',
  ]);
  assert.match(said("cedar")[1], /not set to run chats/);
  // A server without engines runs none of them.
  assert.equal(agentPlace(agent("a", "birch"), [])!.state, "unknown");
  // One just turned off here is off at once; one just turned on waits.
  assert.equal(agentPlace(agent("a", "birch"), engines, () => false)!.state, "off");
  assert.equal(agentPlace(agent("a", "dogwood"), engines, () => true)!.state, "off");
});

test("agents of an engine are offered in every chat, with the way back", () => {
  const all = [agent("build"), agent("plan"), agent("writer"), agent("sub", "birch", { mode: "subagent" })];
  const ids = (list: AgentProfile[]) => list.map((item) => item.id);
  assert.deepEqual(ids(agentsOffered(all)), ["build", "plan", "writer"]);
  assert.deepEqual(ids(agentsOffered(all, ["build", "plan"])), ["build", "plan"]);
  assert.deepEqual(ids(agentsOffered(all, [])), []);
  const pinned = [...all, agent("reviewer", "birch")];
  assert.deepEqual(ids(agentsOffered(pinned)), ["build", "plan", "writer", "reviewer"]);
  assert.deepEqual(ids(agentsOffered(pinned, ["build", "plan"])), ["build", "plan", "reviewer"]);
  assert.deepEqual(ids(agentsOffered(pinned, [])), ["build", "reviewer"]);
});

test("choosing a model elsewhere leaves an engine's agent behind", () => {
  const all = [agent("build"), agent("writer"), agent("reviewer", "birch")];
  assert.equal(agentForEngine(all, "reviewer", "birch"), "reviewer");
  assert.equal(agentForEngine(all, "reviewer", "cedar"), "build");
  assert.equal(agentForEngine(all, "reviewer", ""), "build");
  assert.equal(agentForEngine(all, "writer", "cedar"), "writer");
  assert.ok(answersOn(all[2], "birch") && !answersOn(all[2], ""));
});

test("no engine's agent stands in for one that is gone", () => {
  assert.equal(selectConversationAgent([agent("reviewer", "birch"), agent("writer")], "gone"), "writer");
  assert.equal(selectConversationAgent([agent("reviewer", "birch"), agent("build")], "reviewer"), "reviewer");
});

test("@ offers an engine's agent only while that engine takes work", () => {
  const all = [agent("writer"), agent("reviewer", "birch"), agent("chat-only", "birch", { mode: "primary" })];
  const ids = (delegates?: EngineInfo[]) => mentionAgents(all, delegates).map((item) => item.id);
  assert.deepEqual(ids([engines[0]]), ["writer", "reviewer"]);
  assert.deepEqual(ids([]), ["writer"]);
  assert.deepEqual(ids(), ["writer"]);
  assert.ok(delegatesTo(agent("a", "native"), []));
});

test("a file's word finds its engine by id or by one of its names, whole", () => {
  assert.equal(engineNamed("birch", engines)?.id, "birch");
  assert.equal(engineNamed("Birch agent", engines)?.id, "birch");
  assert.equal(engineNamed("BI", engines)?.id, "birch");
  assert.equal(engineNamed("bir", engines), undefined);
  assert.equal(engineNamed("", engines), undefined);
});
