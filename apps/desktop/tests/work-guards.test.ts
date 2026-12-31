import assert from "node:assert/strict";
import test from "node:test";
import { badgeCount, createKeepAwake, createQuitGuard } from "../src/main/work-signals";
import { createUnread } from "../src/main/unread";
import { createActivity, type ActivitySource } from "../src/main/activity";

const tick = () => new Promise((done) => setImmediate(done));

test("the computer is held awake once, and let go when the work ends", () => {
  const calls: string[] = [];
  const awake = createKeepAwake({
    start: (kind) => (calls.push(kind), 7),
    stop: (id) => calls.push("stop " + id),
  });
  awake.update(false);
  awake.update(true);
  awake.update(true);
  assert.equal(awake.holding, true);
  awake.update(false);
  awake.update(false);
  assert.equal(awake.holding, false);
  assert.deepEqual(calls, ["prevent-app-suspension", "stop 7"]);
});

const settings = {
  dockBadge: true, notifications: true, permissionNotifications: true, questionNotifications: true, completionNotifications: "background" as const,
};
const waits = [
  { connection: "a", thread: "1", kind: "approval" as const },
  { connection: "a", thread: "1", kind: "question" as const },
  { connection: "a", thread: "2", kind: "question" as const },
];
test("the badge counts each chat once and follows the notification settings", () => {
  assert.equal(badgeCount(settings, waits, []), 2);
  assert.equal(badgeCount(settings, [], [{ key: "x", by: "finish" }, { key: "y", by: "person" }]), 2);
  assert.equal(badgeCount({ ...settings, questionNotifications: false }, waits, []), 1);
  assert.equal(badgeCount({ ...settings, completionNotifications: "never" }, [], [{ key: "x", by: "finish" }, { key: "y", by: "person" }]), 1);
  assert.equal(badgeCount({ ...settings, notifications: false }, waits, []), 0);
  assert.equal(badgeCount({ ...settings, dockBadge: false }, waits, []), 0);
});

test("quitting asks once while chats work, and an answer to go is final", async () => {
  let working = 0;
  let quits = 0;
  let kept = 0;
  let answer!: (go: boolean) => void;
  const asked: number[] = [];
  const guard = createQuitGuard({
    working: () => working,
    ask: (chats) => (asked.push(chats), new Promise((done) => (answer = done))),
    quit: () => quits++,
    kept: () => kept++,
  });
  assert.equal(guard.holds(), false);
  working = 2;
  assert.equal(guard.holds(), true);
  assert.equal(guard.holds(), true);
  assert.deepEqual(asked, [2]);
  answer(false);
  await tick();
  assert.deepEqual([kept, quits], [1, 0]);
  assert.equal(guard.holds(), true);
  answer(true);
  await tick();
  assert.equal(quits, 1);
  assert.equal(guard.holds(), false);
  guard.rearm();
  assert.equal(guard.holds(), true);
  guard.release();
  assert.equal(guard.holds(), false);
});

/** Timers that run when told. */
function clock() {
  const due = new Set<() => void>();
  return {
    schedule: ((run: () => void) => (due.add(run), run)) as never,
    cancel: ((run: () => void) => void due.delete(run)) as never,
    run() {
      const now = [...due];
      due.clear();
      for (const each of now) each();
    },
    get waiting() {
      return due.size;
    },
  };
}
const unread = (saved: unknown = undefined) => {
  const time = clock();
  const saves: unknown[] = [];
  return { time, saves, marks: createUnread({ saved, save: (marks) => saves.push(marks), changed() {}, ...time }) };
};

test("a chat that finishes out of sight is unread until it is looked at", () => {
  const { time, marks } = unread();
  marks.show(1, "a");
  marks.focus(1, true);
  marks.finished("a");
  marks.finished("b");
  time.run();
  assert.deepEqual(marks.list(), [{ key: "b", by: "finish" }]);
  marks.show(1, "b");
  assert.deepEqual(marks.list(), []);
});

test("a window left behind does not read what finishes in it until the person is back", () => {
  const { time, marks } = unread();
  marks.show(1, "a");
  marks.focus(1, false);
  marks.finished("a");
  time.run();
  assert.equal(marks.list().length, 1);
  marks.focus(1, true);
  assert.deepEqual(marks.list(), []);
});

test("a chat whose next message starts at once has not finished", () => {
  const { time, marks } = unread();
  marks.finished("a");
  marks.started("a");
  assert.equal(time.waiting, 0);
  time.run();
  assert.deepEqual(marks.list(), []);
});

test("a person's own mark stays while the chat is open, and until it is opened again", () => {
  const { marks, saves } = unread();
  marks.show(1, "a");
  marks.focus(1, true);
  marks.mark("a");
  marks.focus(1, false);
  marks.focus(1, true);
  assert.deepEqual(marks.list(), [{ key: "a", by: "person" }]);
  marks.show(1, "b");
  assert.equal(marks.list().length, 1);
  marks.show(1, "a");
  assert.deepEqual(marks.list(), []);
  assert.deepEqual(saves.at(-1), []);
});

test("marks outlive a restart, damaged ones do not, and a project's go with it", () => {
  const { marks } = unread([{ key: "a:1", by: "person" }, { key: 4 }, { key: "b:1", by: "finish" }, null, { key: "c", by: "else" }]);
  assert.deepEqual(marks.list().map((item) => item.key), ["a:1", "b:1"]);
  marks.forget((key) => key.startsWith("a:"));
  assert.deepEqual(marks.list().map((item) => item.key), ["b:1"]);
});

const thread = (id: string, over: object = {}) => ({ id, title: "Chat " + id, isSubagent: false, ...over });
const source = (over: Partial<Record<keyof ActivitySource, unknown>> = {}) => {
  const threads: Record<string, object> = { a: thread("a"), b: thread("b", { isSubagent: true, parentId: "a" }), c: thread("c") };
  return {
    activeTurns: async () => [],
    listPermissions: async () => [],
    listQuestions: async () => [],
    listElicitations: async () => [],
    listPlanReviews: async () => [],
    listWorkflowRuns: async () => [],
    getThread: async (id: string) => threads[id],
    ...over,
  } as unknown as ActivitySource;
};
const settle = async (time: ReturnType<typeof clock>) => {
  time.run();
  for (let round = 0; round < 12; round++) await tick();
};
const follow = () => {
  const time = clock();
  let changes = 0;
  const activity = createActivity({ changed: () => changes++, place: () => "Lighthouse", ...time });
  return { time, activity, changes: () => changes };
};

test("a subagent's work and requests count for the chat they belong to", async () => {
  const { time, activity } = follow();
  activity.watch("one", source({
    activeTurns: async () => [{ threadId: "a" }, { threadId: "b" }],
    listPermissions: async () => [
      { permissionId: "p2", threadId: "b", createdAt: "2026-01-02" },
      { permissionId: "p1", threadId: "c", rootThreadId: "c", createdAt: "2026-01-01" },
      { permissionId: "p3", threadId: "c", createdAt: "2026-01-03", review: { status: "reviewing" } },
    ],
  }), true);
  await settle(time);
  assert.deepEqual(activity.working().map((item) => item.thread), ["a"]);
  assert.deepEqual(activity.waiting().map((item) => [item.id, item.thread, item.title, item.project]), [
    ["p1", "c", "Chat c", "Lighthouse"], ["p2", "a", "Chat a", "Lighthouse"],
  ]);
});

test("an answered request leaves at once, and a server that is lost holds nothing", async () => {
  const { time, activity, changes } = follow();
  activity.watch("one", source({
    activeTurns: async () => [{ threadId: "a" }],
    listQuestions: async () => [{ questionId: "q", threadId: "a", prompt: "Which?", createdAt: "2026-01-01" }],
  }), true);
  await settle(time);
  assert.equal(activity.waiting().length, 1);
  activity.settled("one", "q");
  assert.equal(activity.waiting().length, 0);
  const before = changes();
  activity.lost("one");
  activity.lost("one");
  assert.equal(activity.working().length, 0);
  assert.equal(changes(), before + 1);
});

test("only events that can change the lists read them again, and a workflow counts while it runs", async () => {
  const { time, activity } = follow();
  let reads = 0;
  let runs: object[] = [{ status: "running", threadId: "c", workflowName: "x" }, { status: "running", workflowName: "Nightly" }];
  activity.watch("one", source({ activeTurns: async () => (reads++, []), listWorkflowRuns: async () => runs }), false);
  await settle(time);
  assert.deepEqual(activity.working().map((item) => item.thread || item.title), ["c", "Nightly"]);
  assert.equal(activity.working("local").length, 0);
  activity.event("one", { type: "message.delta" });
  assert.equal(time.waiting, 0);
  runs = [];
  activity.event("one", { type: "workflow.finished" });
  activity.event("one", { type: "turn.finished" });
  await settle(time);
  assert.equal(reads, 2);
  assert.equal(activity.working().length, 0);
});

test("a server out of reach for a moment keeps what was known", async () => {
  const { time, activity } = follow();
  let fail = false;
  activity.watch("one", source({
    activeTurns: async () => {
      if (fail) throw new Error("gone");
      return [{ threadId: "a" }];
    },
  }), true);
  await settle(time);
  fail = true;
  activity.refresh("one");
  await settle(time);
  assert.equal(activity.working().length, 1);
  activity.forget("one");
  assert.equal(activity.working().length, 0);
});
