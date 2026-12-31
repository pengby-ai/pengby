import test from "node:test";
import assert from "node:assert/strict";
import mermaid from "mermaid";
import type { GoalState, Item, WorkflowRun } from "@haarness/sdk";
import {
  goalOpen, goalParts, goalProgress, goalText, goalTime, intervalText, loopCommand, loopRuns, loopWait, parseInterval, runOf, startArguments,
  workflowDiagram, workflowStages,
} from "../src/renderer/work-state";

const goal = (more: Partial<GoalState> = {}): GoalState => ({
  goal: "Ship it", goalID: "g", status: "active", createdAt: 1_800_000_000, updatedAt: 1_800_000_000, ...more,
});

test("a goal is followed until it is met or cleared, and counts what it has met", () => {
  assert.equal(goalOpen(undefined), false);
  for (const status of ["active", "paused", "blocked", "usage_limited", "budget_limited"] as const) assert.equal(goalOpen(goal({ status })), true);
  for (const status of ["complete", "cleared"] as const) assert.equal(goalOpen(goal({ status })), false);
  const criteria = [{ id: "1", text: "a", satisfied: true }, { id: "2", text: "b", satisfied: null }, { id: "3", text: "c" }];
  assert.deepEqual(goalProgress(goal({ criteria })), { met: 1, total: 3 });
  assert.deepEqual(goalProgress(goal()), { met: 0, total: 0 });
});

test("a goal's time counts the turn running now, and rests while paused", () => {
  const start = 1_800_000_000_000;
  assert.equal(goalTime(goal({ timeUsedSeconds: 60 }), undefined, start + 5000), 60_000);
  assert.equal(goalTime(goal({ timeUsedSeconds: 60 }), start + 1000, start + 5000), 64_000);
  assert.equal(goalTime(goal({ timeUsedSeconds: 60, status: "paused" }), start, start + 5000), 60_000);
  // A turn that began before the goal was set counts from the goal on; a clock behind counts nothing.
  assert.equal(goalTime(goal(), start - 9000, start + 5000), 5000);
  assert.equal(goalTime(goal(), start + 9000, start + 5000), 0);
});

test("an edited goal opens as it was written", () => {
  const text = goalText(" Ship the cache ", ["- tests pass", "", "docs updated"], "Done when:");
  assert.equal(text, "Ship the cache\n\nDone when:\n- tests pass\n- docs updated");
  assert.deepEqual(goalParts({ goal: text }), { objective: "Ship the cache", criteria: ["tests pass", "docs updated"] });
  // What the agent settled on wins over what was asked for.
  assert.deepEqual(goalParts({ goal: text, criteria: [{ id: "1", text: "all tests pass" }] }).criteria, ["all tests pass"]);
  assert.equal(goalText("Only words", [" "], "Done when:"), "Only words");
  assert.deepEqual(goalParts({ goal: "Only words" }), { objective: "Only words", criteria: [] });
});

test("/loop reads an interval and a message", () => {
  assert.deepEqual(loopCommand("/loop 5m check the build"), { kind: "start", seconds: 300, prompt: "check the build" });
  assert.deepEqual(loopCommand("/loop 90s go\non"), { kind: "start", seconds: 90, prompt: "go\non" });
  assert.deepEqual(loopCommand("/loop 2h x"), { kind: "start", seconds: 7200, prompt: "x" });
  assert.deepEqual(loopCommand(" /loop stop "), { kind: "stop" });
  for (const text of ["/loop", "/loop 5m", "/loop soon check", "/loop 5s check", "/loop 48h check"])
    assert.deepEqual(loopCommand(text), { kind: "help" }, text);
  assert.equal(loopCommand("/looping 5m x"), undefined);
  assert.equal(loopCommand("say /loop 5m x"), undefined);
  assert.equal(parseInterval("10"), 600);
  assert.equal(intervalText(5400, "en"), "1h 30m");
  assert.equal(intervalText(45, "en"), "45s");
});

test("a repeat counts its runs and the time to the next", () => {
  const said = (text: string) => ({ data: { type: "user_message", text } }) as unknown as Item;
  assert.equal(loopRuns([said("check "), said("other"), said("check")], { prompt: "check" }), 2);
  assert.equal(loopWait({ intervalSeconds: 60 }, 1000, 31_000), 30_000);
  assert.equal(loopWait({ intervalSeconds: 60 }, 1000, 99_000), 0);
  assert.equal(loopWait({ intervalSeconds: 60 }, undefined, 0), undefined);
});

const run = (more: Partial<WorkflowRun> = {}): WorkflowRun => ({
  id: "r", workflowName: "audit", directory: "/x", sourceHash: "", status: "running", time: { created: "", updated: "" },
  definition: { dialect: "native", invocation: "audit", name: "audit", launchThreadId: "chat", meta: { name: "audit", phases: [{ title: "Map" }, { title: "Check", detail: "each file" }, { title: "Report" }] } },
  phase: "Check",
  agents: [
    { id: "1", label: "mapper", phase: "Map", status: "completed", startedAt: "" },
    { id: "2", label: 'api "v1" <x>', phase: "Check", status: "running", startedAt: "" },
    { id: "3", phase: "Check", status: "failed", startedAt: "" },
  ],
  ...more,
});

test("a run's phases say what is done, under way and still to come", () => {
  const states = (value: WorkflowRun) => workflowStages(value).map((stage) => `${stage.title}:${stage.status}:${stage.agents.length}`);
  assert.deepEqual(states(run()), ["Map:completed:1", "Check:running:2", "Report:waiting:0"]);
  assert.deepEqual(states(run({ status: "cancelled" })), ["Map:completed:1", "Check:cancelled:2", "Report:waiting:0"]);
  assert.deepEqual(states(run({ status: "completed", phase: "Report", agents: [] })), ["Map:completed:0", "Check:completed:0", "Report:completed:0"]);
  assert.deepEqual(states(run({ phase: null, agents: [], definition: { ...run().definition, meta: { name: "x" } } })), []);
  assert.equal(runOf(run(), "chat"), true);
  assert.equal(runOf(run(), "other"), false);
});

test("a run draws with the renderer replies use, whatever its agents are called", async () => {
  mermaid.initialize({ startOnLoad: false, securityLevel: "strict" });
  const colors = { done: "#0a0", running: "#f80", failed: "#f00", quiet: "#888", ground: "#222", text: "#fff", muted: "#aaa" };
  const say = { agents: (count: number) => `${count} more`, time: () => "3s", loose: "Steps" };
  const many = Array.from({ length: 30 }, (_, index) => ({ id: String(index), label: `end [${index}] | {x}`, status: "completed" as const, startedAt: "" }));
  for (const value of [run(), run({ agents: many }), run({ status: "failed" })]) {
    const { svg, warnings } = await mermaid.render("run", workflowDiagram(workflowStages(value), say, colors));
    assert.ok(svg.length > 500);
    assert.deepEqual(warnings, []);
  }
  const text = workflowDiagram(workflowStages(run({ agents: many })), say, colors);
  assert.match(text, /23 more/);
  assert.equal(text.match(/direction TB/g)?.length, 1);
});

test("a workflow starts with what was filled in, typed as it declares", () => {
  const declared = { dialect: "pengby" as const, meta: { arguments: { count: { type: "number" }, deep: { type: "boolean" }, area: { type: "string" } } } } as never;
  assert.deepEqual(startArguments(declared, { count: "3", deep: true, area: "  " }), { count: 3, deep: true });
  assert.deepEqual(startArguments(declared, {}), { deep: false });
  const free = { dialect: "pengby", meta: {} } as never;
  assert.equal(startArguments(free, { input: "  " }), undefined);
  assert.deepEqual(startArguments(free, { input: "src" }), { input: "src" });
  const portable = { dialect: "claude-portable", meta: {} } as never;
  assert.deepEqual(startArguments(portable, { input: '{"a":1}' }), { a: 1 });
  assert.deepEqual(startArguments(portable, { input: "just words" }), { input: "just words" });
});
