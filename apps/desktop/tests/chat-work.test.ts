import assert from "node:assert/strict";
import test from "node:test";
import type * as T from "@haarness/sdk";
import { createChatWork, readPausedLoop } from "../src/renderer/chat-work";

const goal = (text: string, status = "active") => ({ goal: text, goalID: "g", status, createdAt: 1, updatedAt: 1 }) as unknown as T.GoalState;
const run = (id: string, created: string, more = {}) => ({ id, workflowName: id, status: "running", time: { created }, ...more }) as unknown as T.WorkflowRun;
const loop = { prompt: "Check the build", intervalSeconds: 300 };

function setup(answers: Record<string, unknown> = {}, capabilities = ["goals", "workflows"]) {
  const kept = new Map<string, unknown>();
  const calls: [string, unknown[]][] = [];
  const work = createChatWork({
    connection: () => ({ id: "one", capabilities }),
    connected: () => true,
    selected: () => "",
    call: (async (_: string, method: string, args: unknown[]) => {
      calls.push([method, args]);
      const answer = answers[method];
      return typeof answer === "function" ? answer(...args) : (answer ?? {});
    }) as never,
    storage: async (key, value) => {
      if (value === undefined) return kept.get(key);
      if (value === null) kept.delete(key);
      else kept.set(key, value);
    },
  });
  return { work, kept, calls };
}
const event = (type: string, payload: object, threadId = "a") => ({ type, threadId, payload }) as unknown as T.EventEnvelope;

test("a chat's goal, repeat and runs are read together", async () => {
  const { work } = setup({ getGoal: { state: goal("Ship") }, getLoop: { loop }, listWorkflowRuns: [run("x", "2026-01-01"), run("y", "2026-01-02")] });
  await work.read("one", "a");
  assert.equal(work.goal("one", "a")?.goal, "Ship");
  assert.equal(work.loop("one", "a")?.prompt, "Check the build");
  assert.deepEqual(work.runs().map((item) => item.id), ["y", "x"]);
});

test("a server without goals or workflows is not asked for them", async () => {
  const { work, calls } = setup({}, []);
  await work.read("one", "a");
  assert.deepEqual(calls.map(([method]) => method), ["getLoop"]);
});

test("an event that comes while a read is on its way counts over its answer", async () => {
  let answer!: (value: unknown) => void;
  const { work } = setup({ getGoal: () => new Promise((done) => (answer = done)) });
  const reading = work.read("one", "a");
  work.event("one", event("goal.updated", { state: goal("Newer") }));
  answer({ state: goal("Older") });
  await reading;
  assert.equal(work.goal("one", "a")?.goal, "Newer");
  work.event("one", event("goal.updated", { state: goal("Newer", "complete") }));
  assert.equal(work.goal("one", "a"), undefined);
});

test("a repeat held back is kept on this computer and starts again as it was", async () => {
  const { work, kept, calls } = setup({ getLoop: { loop }, setLoop: (_: string, body: object) => ("stop" in body ? {} : { loop: body }) });
  await work.read("one", "a");
  await work.pauseLoop("one", "a");
  assert.equal(work.loop("one", "a"), undefined);
  assert.deepEqual(work.pausedLoop("one", "a"), loop);
  assert.equal(kept.size, 1);
  assert.deepEqual(calls.at(-1), ["setLoop", ["a", { stop: true }]]);
  await work.startLoop("one", "a", work.pausedLoop("one", "a")!);
  assert.equal(work.pausedLoop("one", "a"), undefined);
  assert.equal(work.loop("one", "a")?.intervalSeconds, 300);
  assert.equal(kept.size, 0);
  await work.stopLoop("one", "a");
  assert.equal(work.loop("one", "a"), undefined);
});

test("runs follow their events, and a deleted one is gone", () => {
  const { work } = setup();
  work.event("one", event("workflow.updated", { info: run("x", "2026-01-01") }));
  assert.equal(work.runs().length, 1);
  work.event("one", event("workflow.deleted", { runId: "x" }));
  assert.equal(work.runs().length, 0);
});

test("a damaged record of a held repeat counts as none", () => {
  for (const value of [null, "x", {}, { prompt: " ", intervalSeconds: 5 }, { prompt: "x" }]) assert.equal(readPausedLoop(value), undefined);
  assert.deepEqual(readPausedLoop({ ...loop, more: 1 }), loop);
});
