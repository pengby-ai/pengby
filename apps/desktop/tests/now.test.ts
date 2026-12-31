import assert from "node:assert/strict";
import test from "node:test";
import type { UnreadChat, WaitingRequest, WorkingChat } from "../src/activity";
import { nowView, needsAttention } from "../src/now";
import { sessionKey } from "../src/projects";

const waits = (connection: string, thread: string, id = thread) =>
  ({ id, kind: "question", connection, thread, title: thread, project: connection, createdAt: "2026-12-30T10:00:00Z" }) as WaitingRequest;
const works = (connection: string, thread: string, startedAt?: string): WorkingChat => ({ connection, thread, title: thread, project: connection, startedAt });
const ended = (connection: string, thread: string, at: string, failed = false): UnreadChat => ({
  key: sessionKey(connection, thread), by: "finish", finish: { at, failed, title: thread, project: connection },
});

test("each chat of every project is in one list only", () => {
  const view = nowView(
    [waits("harbour", "gate")],
    [works("harbour", "gate"), works("lighthouse", "lamp", "2026-12-30T10:00:00Z"), works("harbour", "tide", "2026-12-30T11:00:00Z")],
    [ended("harbour", "gate", "2026-12-30T09:00:00Z"), ended("harbour", "berths", "2026-12-30T08:00:00Z"), ended("lighthouse", "oil", "2026-12-30T09:30:00Z", true)],
  );
  assert.deepEqual(view.waiting.map((item) => item.thread), ["gate"]);
  assert.deepEqual(view.working.map((item) => item.thread), ["tide", "lamp"], "what began last is first, and what waits is not at work");
  assert.deepEqual(view.finished.map((item) => [item.connection, item.thread, item.failed]), [["lighthouse", "oil", true], ["harbour", "berths", false]]);
});

test("the same chat id in two projects is two chats", () => {
  const view = nowView([waits("one", "a")], [], [ended("two", "a", "2026-12-30T09:00:00Z")]);
  assert.equal(view.finished.length, 1);
});

test("a mark the person made, or one that names no chat, has not finished", () => {
  const view = nowView([], [], [
    { key: sessionKey("one", "a"), by: "person" },
    { key: sessionKey("one", "b"), by: "finish" },
    { key: "not a key", by: "finish", finish: { at: "2026-12-30T09:00:00Z", failed: false } },
  ]);
  assert.deepEqual(view.finished, []);
});

test("the number beside Now counts chats that wait, not their questions", () => {
  assert.equal(needsAttention({ waiting: [] }), 0);
  assert.equal(needsAttention({ waiting: [waits("one", "a", "1"), waits("one", "a", "2"), waits("two", "a", "3")] }), 2);
});
