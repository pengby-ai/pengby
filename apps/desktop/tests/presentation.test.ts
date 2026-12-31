import { test } from "node:test";
import assert from "node:assert/strict";
import { createStore } from "solid-js/store";
import type * as T from "@haarness/sdk";
import {
  forgetPlan,
  freshContext,
  keepPlans,
  planDraft,
  planGone,
  planOutcome,
  presentation,
  presentationMarkdown,
  presented,
  type PresentedPlan,
} from "../src/renderer/presentation";
import { chatMarkdown } from "../src/renderer/chat-export";
import { findConversationMessages } from "../src/renderer/conversation-history";
import { describeTool } from "../src/renderer/transcript";
import { reduceEvent, type Live } from "../src/renderer/sync";

const plan = { kind: "plan", title: "Retry failed\nuploads", summary: "Two more attempts.", body: "## Approach\n\nBack off." };
const report = {
  kind: "report",
  title: "Uploads retry",
  summary: "They try three times.",
  checks: [
    { label: "42 tests", status: "passed" },
    { label: "lint", status: "failed", detail: "2 warnings" },
    { label: "odd", status: "unheard of" },
    { status: "passed" },
  ],
  files: [{ path: "src/upload.ts", additions: 12, deletions: 0 }, { path: " " }, { path: "a.md", additions: -1 }],
  next_steps: ["Write the changelog", " ", "Open a pull request", "Tag it", "Rest"],
};
const read = (value: unknown, metadata?: unknown) => presentation(value, metadata);

test("a plan reads from its call while it waits, and from its result once decided", () => {
  assert.deepEqual(read(plan), {
    kind: "plan", title: "Retry failed uploads", summary: "Two more attempts.", body: "## Approach\n\nBack off.",
    targetAgent: undefined, switched: false, action: undefined, feedback: undefined,
  });
  assert.equal((read({ ...plan, target_agent: "docs" }) as PresentedPlan).targetAgent, "docs");
  const kept = { present: { ...plan, title: "As shown", targetAgent: "build", switched: true, action: "approve" } };
  const decided = read(plan, kept) as PresentedPlan;
  assert.deepEqual([decided.title, decided.targetAgent, decided.switched, decided.action], ["As shown", "build", true, "approve"]);
  // Nothing to draw: the row then reads as any tool's.
  for (const value of [undefined, null, "plan", [], {}, { ...plan, body: "" }, { ...plan, title: " " }, { ...plan, kind: "poem" }])
    assert.equal(read(value), undefined);
});

test("a report keeps what can be shown, from its call and from its result alike", () => {
  const shown = read(report);
  assert.ok(shown?.kind === "report");
  assert.deepEqual(shown.checks, [
    { label: "42 tests", status: "passed", detail: undefined },
    { label: "lint", status: "failed", detail: "2 warnings" },
  ]);
  assert.deepEqual(shown.files, [
    { path: "src/upload.ts", additions: 12, deletions: 0 },
    { path: "a.md", additions: undefined, deletions: undefined },
  ]);
  assert.deepEqual(shown.nextSteps, ["Write the changelog", "Open a pull request", "Tag it"]);
  const { next_steps, ...rest } = report;
  assert.deepEqual(read({}, { present: { ...rest, nextSteps: next_steps } }), shown);
});

test("a decision reads in a few words, and a plan nobody decided on does not go on waiting", () => {
  const outcome = (more: Partial<PresentedPlan>, waiting = false) =>
    planOutcome({ ...(read(plan) as PresentedPlan), ...more }, waiting);
  assert.deepEqual(outcome({ action: "approve", switched: true, targetAgent: "build" }), { text: "Approved · Switched to build", tone: "approved" });
  assert.deepEqual(outcome({ action: "approve", targetAgent: "build" }), { text: "Approved", tone: "approved" });
  assert.deepEqual(outcome({ action: "approve_clear", switched: true, targetAgent: "build" }), { text: "Approved with fresh context", tone: "approved" });
  assert.equal(outcome({ action: "revise" }).text, "Changes requested");
  assert.equal(outcome({ action: "dismiss" }).text, "Dismissed");
  assert.deepEqual(outcome({}, true), { text: "Waiting for your response", tone: "waiting" });
  for (const action of [undefined, "cancel"] as const) assert.deepEqual(outcome({ action }), { text: "Stopped", tone: "quiet" });
});

test("a call that failed reads as a tool's row, and one its turn stopped still shows its plan", () => {
  const failed = (output: string, metadata?: unknown) => presented(plan, { output, is_error: true, metadata });
  assert.equal(failed("present.target_agent: \"plan\" cannot change files"), undefined);
  assert.equal(failed("operation cancelled")?.title, "Retry failed uploads");
  assert.equal(failed("interrupted", { unfinished: true })?.title, "Retry failed uploads");
  assert.equal(presented(plan)?.title, "Retry failed uploads");
  const row = describeTool("present", plan);
  assert.deepEqual([row.verb, row.attempt, row.target], ["Presented", "Tried to present", "Retry failed uploads"]);
});

test("only the compaction that keeps an approved plan alone starts afresh", () => {
  assert.equal(freshContext("Fresh context for an approved plan.\n\n# Retry"), "# Retry");
  assert.equal(freshContext("The chat so far: a plan was approved."), undefined);
});

test("what is written about a plan is kept while it waits, and no longer", () => {
  const [draft, set] = planDraft("one", "p1");
  set({ writing: true, feedback: "smaller" });
  assert.equal(planDraft("one", "p1")[0], draft);
  planDraft("two", "p2")[1]("feedback", "other");
  keepPlans("one", [{ id: "p1" }]);
  assert.equal(planDraft("one", "p1")[0].feedback, "smaller");
  keepPlans("one", []);
  assert.equal(planDraft("one", "p1")[0].feedback, "");
  // Another server's list says nothing about it.
  assert.equal(planDraft("two", "p2")[0].feedback, "other");
  forgetPlan("p2");
  assert.equal(planDraft("two", "p2")[0].feedback, "");
  assert.equal(planGone(new Error("Error invoking remote method 'api': not found: plan review 0199")), true);
  assert.equal(planGone(new Error("not found: thread")), false);
});

test("a plan waits in every window until it is decided", () => {
  const [state, set] = createStore<Live>({
    selected: "chat", threads: [], items: [], turns: [], streams: {}, permissions: [], questions: [], elicitations: [], planReviews: [],
  } as unknown as Live);
  const send = (type: string, payload: unknown) =>
    reduceEvent(state, set, { type, payload, threadId: "chat", eventId: 1 } as unknown as T.EventEnvelope);
  send("plan_review.requested", { id: "p1", title: "One", threadId: "chat" });
  send("plan_review.requested", { id: "p1", title: "Again", threadId: "chat" });
  send("plan_review.requested", { id: "p2", title: "Two", threadId: "chat" });
  assert.deepEqual(state.planReviews.map((item) => item.title), ["One", "Two"]);
  planDraft("one", "p1")[1]("feedback", "smaller");
  send("plan_review.resolved", { id: "p1", threadId: "chat", action: "dismiss" });
  assert.deepEqual(state.planReviews.map((item) => item.id), ["p2"]);
  assert.equal(planDraft("one", "p1")[0].feedback, "");
  forgetPlan("p1");
});

test("an exported chat and Find hold plans and reports as they were written", () => {
  const call = (sequence: number, args: unknown) => ({ id: `i${sequence}`, turnId: "t", sequence, data: { type: "tool_call", name: "present", call_id: `c${sequence}`, arguments: args } });
  const result = (sequence: number, of: number, metadata: unknown) => ({ id: `i${sequence}`, turnId: "t", sequence, data: { type: "tool_result", name: "present", call_id: `c${of}`, output: "for the model", is_error: false, metadata } });
  const items = [
    call(1, plan),
    result(2, 1, { present: { ...plan, action: "revise", feedback: "Smaller\nsteps" } }),
    call(3, report),
    result(4, 3, { present: read(report) }),
  ];
  const words = {
    you: "You", agent: "Pengby", plan: "Plan", summary: "Summarized", exported: String, tool: (name: string) => "Tool " + name,
    failed: String, attachments: String, subagent: String,
  };
  const archive = { rootThreadId: "r", threads: [{ thread: { id: "r", title: "Chat" }, turns: [], items }] } as unknown as T.SessionArchive;
  for (const tools of [false, true]) {
    const text = chatMarkdown(archive, words, { tools, date: "" });
    assert.match(text, /\*\*Retry failed uploads\*\*\n\nTwo more attempts\.\n\n## Approach\n\nBack off\.\n\n> Smaller\n> steps/);
    assert.match(text, /- ✓ 42 tests\n- ✗ lint: 2 warnings\n\n- `src\/upload\.ts`/);
    assert.doesNotMatch(text, /for the model|Tool present/);
  }
  const rows = items as unknown as T.Item[];
  assert.deepEqual(findConversationMessages(rows, rows, "back off").map((hit) => hit.id), ["i1"]);
  assert.deepEqual(findConversationMessages(rows, rows, "2 warnings").map((hit) => hit.id), ["i3"]);
  assert.match(presentationMarkdown(read(report)!), /^\*\*Uploads retry\*\*/);
});
