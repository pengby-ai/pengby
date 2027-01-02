import test from "node:test";
import assert from "node:assert/strict";
import type { AgentProfile, EngineInfo, Item, ProviderInfo, Thread } from "@haarness/sdk";
import {
  delegatedRun,
  subagentState,
  subagentTakesWords,
  subagentWho,
  subagentWords,
  whoLine,
} from "../src/renderer/subagent-view";
import type { TaskProgress } from "../src/renderer/agent-tasks";

const thread = (more: Partial<Thread> = {}) =>
  ({ id: "child", parentId: "parent", isSubagent: true, agent: "explore", provider: "openai", model: "gpt-6.1-sol", title: "Look around", ...more }) as Thread;
const onEngine = (model: string, more: Partial<Thread> = {}) =>
  thread({ agent: "build", provider: "claude-code", model, engine: { type: "external", instanceId: "claude-code", driverId: "claude" } as Thread["engine"], ...more });
const agent = (id: string, more: Partial<AgentProfile> = {}) =>
  ({ id, name: id, description: "", hidden: false, maxSubagents: 0, ...more }) as AgentProfile;
const providers = [
  { id: "openai", models: [{ id: "gpt-6.1-sol", displayName: "GPT-6.1 Sol" }, { id: "in-house", displayName: "in-house" }] },
] as unknown as ProviderInfo[];
const engines = [
  { id: "claude-code", name: "Claude Code", effort: "high", models: [{ id: "haiku", name: "Haiku 5.5" }] },
] as unknown as EngineInfo[];
const catalog = { agents: [agent("explore"), agent("build")], engines, providers };

test("one of Pengby's own subagents goes by its agent and its model's name", () => {
  const who = subagentWho(thread(), undefined, catalog);
  assert.deepEqual(who, { engine: "", agent: "explore", provider: "openai", model: "GPT-6.1 Sol", effort: "" });
  assert.equal(whoLine(who), "explore · GPT-6.1 Sol");
});

test("an effort shows where one was set, and a model's default never does", () => {
  const set = (effort: string | null, more: Partial<Thread> = {}) =>
    subagentWho(thread(more), undefined, { ...catalog, agents: [agent("explore", { effort })] }).effort;
  assert.equal(set("high"), "high");
  assert.equal(set("default"), "");
  assert.equal(set(" "), "");
  assert.equal(set(null), "");
  assert.equal(set("low", { ultracode: true }), "ultracode");
});

test("a model nothing names yet says whose it is, and only until the lists are in", () => {
  const model = (id: string, more = catalog) => subagentWho(thread({ model: id }), undefined, more).model;
  assert.equal(model("in-house", { ...catalog, providers: [] }), "openai/in-house");
  assert.equal(model("in-house"), "in-house");
  assert.equal(model("team/in-house", { ...catalog, providers: [] }), "team/in-house");
  // One the built-in table knows needs no list.
  assert.equal(model("gpt-6.1-sol", { ...catalog, providers: [] }), "GPT-6.1 Sol");
});

test("an engine's subagent goes by the engine, its model and the effort it was given", () => {
  const run = (more: object) => ({ id: "claude-code", name: "Claude Code", agent: "", model: "", effort: "", steps: 0, step: "", durationMs: 0, childThreadId: "child", ...more });
  assert.equal(whoLine(subagentWho(onEngine("haiku"), run({ effort: "low" }), catalog)), "Claude Code · Haiku 5.5 · low");
  // The engine's own word for the model comes before the list's.
  assert.equal(subagentWho(onEngine("haiku"), run({ model: "Haiku 5.5 (fast)" }), catalog).model, "Haiku 5.5 (fast)");
  // Nothing known yet: neither a "default" nor the engine's setting is made up.
  assert.equal(whoLine(subagentWho(onEngine("default"), undefined, catalog)), "Claude Code");
  // An engine the server no longer lists keeps the name the work went by.
  assert.equal(subagentWho(onEngine("default"), run({ name: "My Claude" }), { ...catalog, engines: [] }).engine, "My Claude");
});

test("an agent made for an engine is named beside it, and one that only repeats it is not", () => {
  const made = { ...catalog, agents: [agent("reviewer", { engine: "claude-code" }), agent("Claude Code", { engine: "claude-code" })] };
  assert.equal(whoLine(subagentWho(onEngine("haiku", { agent: "reviewer" }), undefined, made)), "reviewer · Claude Code · Haiku 5.5");
  assert.equal(whoLine(subagentWho(onEngine("haiku", { agent: "Claude Code" }), undefined, made)), "Claude Code · Haiku 5.5");
  assert.equal(subagentWho(onEngine("haiku"), undefined, made).agent, "");
  // The effort set for such an agent is its own; that of an agent of Pengby's is not the engine's.
  const set = { ...catalog, agents: [agent("reviewer", { engine: "claude-code", effort: "low" }), agent("build", { effort: "max" })] };
  assert.equal(subagentWho(onEngine("haiku", { agent: "reviewer" }), undefined, set).effort, "low");
  assert.equal(subagentWho(onEngine("haiku"), undefined, set).effort, "");
});

test("what an engine was given is read from live reports, else from the parent's transcript", () => {
  const item = (sequence: number, turnId: string, data: unknown) => ({ id: "i" + sequence, sequence, threadId: "parent", turnId, data }) as Item;
  const call = (sequence: number, turn: string, child: string, effort: string) => [
    item(sequence, turn, { type: "tool_call", call_id: "c", name: "delegate_harness", arguments: { engine: "claude-code" } }),
    item(sequence + 1, turn, { type: "task_link", call_id: "c", child_thread_id: child }),
    item(sequence + 2, turn, { type: "tool_result", call_id: "c", name: "delegate_harness", output: "done", is_error: false, metadata: { engineId: "claude-code", effort } }),
  ];
  const items = [...call(1, "one", "child", "low"), ...call(4, "two", "child", "high"), ...call(7, "three", "other", "max")];
  assert.equal(delegatedRun(onEngine("haiku"), items, undefined)?.effort, "high");
  assert.equal(delegatedRun(onEngine("haiku"), [], { callId: "c", childThreadId: "child", childTurnId: "t", state: "running", engineId: "claude-code", effort: "low", currentStep: "npm test" } as TaskProgress)?.step, "npm test");
  assert.equal(delegatedRun(onEngine("haiku"), [], undefined)?.effort, "");
  // Still at work: what the call asked for stands in, until something is heard.
  const open = [
    item(1, "one", { type: "tool_call", call_id: "c", name: "delegate_harness", arguments: { engine: "claude-code", effort: "xhigh" } }),
    item(2, "one", { type: "task_link", call_id: "c", child_thread_id: "child" }),
  ];
  const heard = { callId: "c", childThreadId: "child", childTurnId: "t", state: "running", engineId: "claude-code" } as TaskProgress;
  assert.equal(delegatedRun(onEngine("haiku"), open, undefined)?.effort, "xhigh");
  assert.equal(delegatedRun(onEngine("haiku"), open, heard)?.effort, "");
  assert.equal(delegatedRun(thread(), items, undefined), undefined);
});

test("only work that can take a message has a message box, and a draft keeps it", () => {
  const box = (working: boolean, steer: boolean, draft = "") => subagentTakesWords({ working, steer, draft });
  assert.equal(box(true, true), true);
  assert.equal(box(true, false), false);
  assert.equal(box(false, true), false);
  assert.equal(box(false, false), false);
  assert.equal(box(true, false, "Skip the third"), true);
  assert.equal(box(false, true, "Skip the third"), true);
  assert.equal(box(false, true, "  \n"), false);
});

test("the bar says how the work stands", () => {
  const state = (more: Partial<Parameters<typeof subagentState>[0]>) =>
    subagentState({ working: false, approval: false, question: false, ...more });
  assert.equal(state({ working: true }), "running");
  assert.equal(state({ working: true, approval: true, question: true }), "approval");
  assert.equal(state({ working: true, question: true }), "question");
  assert.equal(state({ last: "completed" }), "completed");
  assert.equal(state({ last: "failed" }), "failed");
  assert.equal(state({ last: "interrupted" }), "stopped");
  // Nothing is claimed before the last turn is read.
  assert.equal(state({}), undefined);
  assert.equal(state({ last: "running" }), undefined);
  // A member of a team between two tasks waits for the next.
  assert.equal(state({ last: "completed", member: "idle" }), "idle");
  assert.equal(state({ last: "completed", member: "done" }), "completed");
  assert.equal(subagentWords.idle, "Idle");
});
