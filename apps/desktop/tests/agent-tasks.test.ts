import test from "node:test";
import assert from "node:assert/strict";
import type { Item, ItemData, Turn } from "@haarness/sdk";
import {
  agentTasks,
  agentTaskError,
  agentTaskStatus,
  agentTaskActiveTurn,
  engineRun,
} from "../src/renderer/agent-tasks";
const item = (sequence: number, data: ItemData, turnId = "turn"): Item => ({
  id: `item-${sequence}`,
  threadId: "parent",
  turnId,
  sequence,
  createdAt: "2026-09-07T00:00:00Z",
  data,
});
const call = {
  type: "tool_call",
  call_id: "task",
  name: "task",
  arguments: { description: "Inspect routing" },
} as const;
const link = {
  type: "task_link",
  call_id: "task",
  child_thread_id: "child",
} as const;
const state = (state: string) =>
  ({
    type: "task_state",
    call_id: "task",
    child_thread_id: "child",
    child_turn_id: "child-turn",
    state,
  }) as const;

test("agent lifecycle updates keep one anchor; repeated call IDs in different turns stay separate", () => {
  const items = [
    item(1, call),
    item(2, link),
    item(3, state("background")),
    item(4, state("done")),
    item(5, call, "next-turn"),
    item(6, link, "next-turn"),
  ];
  const tasks = [...agentTasks(items).values()];
  assert.equal(tasks.length, 2);
  assert.equal(tasks[0].item.id, "item-1");
  assert.equal(agentTaskStatus(tasks[0]), "completed");
  assert.equal(agentTaskStatus(tasks[1]), "running");
  // A fork may contain the link without its call; it still provides access.
  assert.equal(
    [...agentTasks([items[1], items[3]]).values()][0].item.id,
    "item-2",
  );
});

test("background launch results are not completion, terminal checkpoints win over stale live data", () => {
  const result = item(3, {
    type: "tool_result",
    call_id: "task",
    name: "task",
    output: '<task id="child" state="running">started</task>',
    is_error: false,
  });
  const task = [
    ...agentTasks([item(1, call), item(2, link), result]).values(),
  ][0];
  assert.equal(agentTaskStatus(task), "background");
  assert.equal(
    agentTaskStatus({ ...task, checkpoint: state("cancelled") }),
    "stopped",
  );
  assert.equal(
    agentTaskStatus({ ...task, checkpoint: state("failed") }),
    "failed",
  );
  assert.equal(
    agentTaskStatus(
      { ...task, checkpoint: state("done") },
      {
        callId: "task",
        childThreadId: "child",
        childTurnId: "child-turn",
        state: "running",
      },
    ),
    "completed",
  );
});

test("continued background references settle with their original child turn", () => {
  const items = [
    item(1, call),
    item(2, link),
    item(3, state("background")),
    item(4, call, "guidance"),
    item(5, state("background"), "guidance"),
    item(6, state("done")),
    item(7, call, "new-run"),
    item(
      8,
      { ...state("background"), child_turn_id: "another-turn" },
      "new-run",
    ),
  ];
  const tasks = [...agentTasks(items).values()];
  assert.deepEqual(
    tasks.map((task) => agentTaskStatus(task)),
    ["completed", "completed", "background"],
  );
});

test("a fast child's completion wins over a late background-launch checkpoint", () => {
  const tasks = agentTasks([
    item(1, call),
    item(2, link),
    item(3, state("done")),
    item(4, state("background")),
  ]);
  assert.equal(agentTaskStatus([...tasks.values()][0]), "completed");
});

test("stop controls belong to the exact live child run, never a newer run in its conversation", () => {
  const task = [
    ...agentTasks([
      item(1, call),
      item(2, link),
      item(3, state("background")),
    ]).values(),
  ][0];
  const turn: Turn = {
    id: "child-turn",
    threadId: "child",
    status: "running",
    agent: "general",
    provider: "echo",
    model: "echo-1",
    requestId: "request",
    createdAt: "",
    updatedAt: "",
  };
  assert.equal(agentTaskActiveTurn(task, undefined, [turn]), turn);
  assert.equal(
    agentTaskActiveTurn(task, undefined, [{ ...turn, id: "new-run" }]),
    undefined,
  );
  assert.equal(
    agentTaskActiveTurn(task, undefined, [{ ...turn, threadId: "sibling" }]),
    undefined,
  );
  assert.equal(
    agentTaskActiveTurn(task, undefined, [{ ...turn, status: "completed" }]),
    undefined,
  );
  assert.equal(
    agentTaskActiveTurn({ ...task, checkpoint: state("done") }, undefined, [
      turn,
    ]),
    undefined,
  );
  // Live progress can supply identity before the durable checkpoint arrives.
  const progress = {
    callId: "task",
    childThreadId: "child",
    childTurnId: "child-turn",
    state: "running",
  };
  assert.equal(
    agentTaskActiveTurn({ ...task, checkpoint: undefined }, progress, [turn]),
    turn,
  );
  assert.equal(
    agentTaskActiveTurn({ ...task, checkpoint: undefined }, undefined, [turn]),
    undefined,
  );
  assert.equal(
    agentTaskActiveTurn(task, { ...progress, state: "cancelled" }, [turn]),
    undefined,
  );
});

test("a delegation a restart cut off reads stopped, not failed", () => {
  const result = {
    type: "tool_result",
    call_id: "task",
    name: "task",
    output: "This call did not finish, so there is no result. It may have done part of its work before it stopped.",
    is_error: true,
    metadata: { unfinished: true },
  } as const;
  const [task] = [...agentTasks([item(1, call), item(2, link), item(3, result)]).values()];
  assert.equal(agentTaskStatus(task), "stopped");
  assert.equal(agentTaskError(task), "");
  const failed = { ...result, metadata: null };
  const [other] = [...agentTasks([item(1, call), item(2, link), item(3, failed)]).values()];
  assert.equal(agentTaskStatus(other), "failed");
  assert.notEqual(agentTaskError(other), "");
});

test("a delegation Stop reached before it began reads stopped, not failed", () => {
  for (const metadata of [{ notRun: true }, null]) {
    const result = {
      type: "tool_result",
      call_id: "task",
      name: "task",
      output: "operation cancelled",
      is_error: true,
      metadata,
    } as const;
    const [task] = [...agentTasks([item(1, call), item(2, result)]).values()];
    assert.equal(agentTaskStatus(task), "stopped");
    assert.equal(agentTaskError(task), "");
  }
  // Not run for another reason (the turn's step limit) is no stop: the row
  // says so in the refusal's words.
  const refused = {
    type: "tool_result",
    call_id: "task",
    name: "task",
    output: "This call was not run: the turn reached its step limit, so no more tools run in it.",
    is_error: true,
    metadata: { notRun: true },
  } as const;
  const [task] = [...agentTasks([item(1, call), item(2, refused)]).values()];
  assert.equal(agentTaskStatus(task), "failed");
  assert.equal(agentTaskError(task), refused.output);
});

test("a delegation keeps its first result, and a call made again under its key starts over", () => {
  const result = (output: string, metadata: unknown = null) =>
    ({ type: "tool_result", call_id: "task", name: "task", output, is_error: true, metadata }) as ItemData;
  const stored = result("This call did not finish.", { unfinished: true });
  const late = { ...result("<task state=\"completed\">done</task>"), is_error: false } as ItemData;
  const [task] = [...agentTasks([item(1, call), item(2, link), item(3, stored), item(4, late)]).values()];
  assert.equal(agentTaskStatus(task), "stopped", "the late result does not overrule what the model was told");
  const again = [
    ...agentTasks([item(1, call), item(2, stored), item(3, call), item(4, late)]).values(),
  ][0];
  assert.equal(agentTaskStatus(again), "completed");
});

const delegation = {
  type: "tool_call",
  call_id: "hand",
  name: "delegate_harness",
  arguments: { engine: "claude-work", engineName: "Claude at work", prompt: "Fix the parser", description: "Fix the parser" },
} as const;
const delegated = (metadata: Record<string, unknown>, is_error = false) =>
  ({ type: "tool_result", call_id: "hand", name: "delegate_harness", output: "Done.", is_error, metadata }) as unknown as ItemData;

test("work handed to an external engine is a task that says who does it and how far it is", () => {
  const [open] = agentTasks([item(1, delegation), item(2, { ...link, call_id: "hand" })]).values();
  assert.deepEqual(engineRun(open), {
    id: "claude-work",
    name: "Claude at work",
    agent: "",
    model: "",
    effort: "",
    steps: undefined,
    step: "",
    durationMs: undefined,
    childThreadId: "",
  });
  const live = { state: "running", steps: 3, currentStep: "Editing parser.rs", engineId: "claude-work" } as never;
  assert.equal(engineRun(open, live)?.step, "Editing parser.rs");
  assert.equal(engineRun(open, live)?.steps, 3);
  assert.equal(agentTaskStatus(open, live), "running");
});

test("a finished hand-over keeps its steps, its time and how it ended", () => {
  const ended = (metadata: Record<string, unknown>, is_error = false) =>
    [...agentTasks([item(1, delegation), item(2, delegated(metadata, is_error))]).values()][0];
  const done = ended({ state: "completed", steps: 7, durationMs: 62_000, childThreadId: "child", engineName: "Claude Code" });
  assert.equal(agentTaskStatus(done), "completed");
  assert.deepEqual(
    [engineRun(done)?.name, engineRun(done)?.steps, engineRun(done)?.durationMs, engineRun(done)?.childThreadId],
    ["Claude Code", 7, 62_000, "child"],
  );
  assert.equal(agentTaskStatus(ended({ state: "interrupted", stopped: true }, true)), "stopped");
  assert.equal(agentTaskStatus(ended({ state: "failed" }, true)), "failed");
});

test("a hand-over left in the background works on, and its call's count is not its last word", () => {
  const moved = { state: "running", background: true, steps: 3, durationMs: 9_000, childThreadId: "child", engineName: "Claude Code" };
  const items = [
    item(1, delegation),
    item(2, { ...link, call_id: "hand" }),
    item(3, { ...state("background"), call_id: "hand" }),
    item(4, delegated(moved)),
  ];
  const [task] = agentTasks(items).values();
  assert.equal(agentTaskStatus(task), "background");
  // The result alone says so too: an older page may hold the checkpoint.
  assert.equal(agentTaskStatus({ ...task, checkpoint: undefined }), "background");
  const live = { state: "running", engineId: "claude-work", steps: 8, currentStep: "Running the tests" } as never;
  assert.deepEqual([engineRun(task, live)?.steps, engineRun(task, live)?.step], [8, "Running the tests"]);
  const ended = { state: "done", engineId: "claude-work", steps: 12, durationMs: 300_000 } as never;
  const [done] = agentTasks([...items, item(5, { ...state("done"), call_id: "hand" })]).values();
  assert.equal(agentTaskStatus(done, ended), "completed");
  assert.deepEqual([engineRun(done, ended)?.steps, engineRun(done, ended)?.durationMs], [12, 300_000]);
  // Read again later, without its progress: nothing stands in for the count.
  assert.deepEqual([engineRun(done)?.name, engineRun(done)?.steps, engineRun(done)?.durationMs], ["Claude Code", undefined, undefined]);
});

test("a hand-over says the model by its name and the effort it was given, once there is a choice", () => {
  const [open] = agentTasks([item(1, delegation)]).values();
  const runs = (run: ReturnType<typeof engineRun>) => [run?.model, run?.effort];
  const live = { state: "running", engineId: "claude-work", model: "large-4", modelName: "Large", effort: "xhigh" } as never;
  assert.deepEqual(runs(engineRun(open, live)), ["Large", "xhigh"]);
  // The result has the last word, by id where the engine gave no name.
  const metadata = { state: "completed", engineId: "claude-work", model: "small-4", effort: "low" };
  const [done] = agentTasks([item(1, delegation), item(2, delegated(metadata, false))]).values();
  assert.deepEqual(runs(engineRun(done, { state: "running" } as never)), ["small-4", "low"]);
  assert.deepEqual(runs(engineRun(open, { state: "running", engineId: "claude-work" } as never)), ["", ""]);
});

test("a task for an agent that runs on an engine names both, from its call to its result", () => {
  const asked = {
    ...call,
    // What the model calls an engine is no engine's name here.
    arguments: { subagent_type: "reviewer", engine: "made-up", description: "Inspect routing" },
  } as const;
  const names = (run: ReturnType<typeof engineRun>) => [run?.agent, run?.id, run?.name];
  const [open] = agentTasks([item(1, asked)]).values();
  assert.equal(engineRun(open), undefined);
  assert.deepEqual(names(engineRun(open, undefined, "birch")), ["reviewer", "birch", "birch"]);
  const live = { state: "running", engineId: "birch", engineName: "Birch Agent" } as never;
  assert.deepEqual(names(engineRun(open, live)), ["reviewer", "birch", "Birch Agent"]);
  const metadata = { state: "completed", steps: 2, engineId: "birch", engineName: "Birch Agent", agent: "reviewer" };
  const result = { type: "tool_result", call_id: "task", name: "task", output: "Done.", is_error: false, metadata };
  const [done] = agentTasks([item(1, asked), item(2, result as unknown as ItemData)]).values();
  assert.deepEqual(names(engineRun(done)), ["reviewer", "birch", "Birch Agent"]);
  assert.equal(agentTaskStatus(done), "completed");
});

test("a task of Pengby's own agents has no engine", () => {
  const [own] = agentTasks([item(1, call), item(2, link)]).values();
  assert.equal(engineRun(own), undefined);
});
