import assert from "node:assert/strict";
import test from "node:test";
import { pinChat, pinnedFirst } from "../src/renderer/chat-pins";

test("pinned chats come first and both parts keep their order", () => {
  const rows = [{ id: "a" }, { id: "b", pinned: true }, { id: "c" }, { id: "d", pinned: true }] as { id: string; pinned?: boolean }[];
  assert.deepEqual(pinnedFirst(rows, (row) => !!row.pinned).map((row) => row.id), ["b", "d", "a", "c"]);
  assert.deepEqual(rows.map((row) => row.id), ["a", "b", "c", "d"], "the list given is left as it is");
});

/** The parts of the app a pin touches: the list on screen. */
function setup(answer: (values: unknown[]) => Promise<unknown>) {
  const shown: boolean[] = [];
  const app = {
    state: { connection: { id: "one" } },
    indexes: () => ({}),
    set: (_list: string, _which: unknown, _field: string, value: boolean) => shown.push(value),
  };
  const calls: unknown[][] = [];
  (globalThis as { window?: unknown }).window = {
    haarness: { api: (...values: unknown[]) => (calls.push(values), answer(values)) },
  };
  return { app: app as never, shown, calls };
}

test("a pin shows at once and goes back when the server says no", async () => {
  const well = setup(async () => ({ id: "a", pinned: true }));
  await pinChat(well.app, "one", { id: "a", pinned: false }, true);
  assert.deepEqual(well.shown, [true]);
  assert.deepEqual(well.calls, [["one", "updateThread", ["a", { pinned: true }]]]);
  const refused = setup(async () => Promise.reject(new Error("offline")));
  await assert.rejects(pinChat(refused.app, "one", { id: "a", pinned: false }, true), /offline/);
  assert.deepEqual(refused.shown, [true, false]);
  // An older server takes the request and pins nothing.
  const older = setup(async () => ({ id: "a" }));
  await assert.rejects(pinChat(older.app, "one", { id: "a", pinned: false }, true));
  assert.deepEqual(older.shown, [true, false]);
});

test("a second click waits for the first", async () => {
  let done = (_: unknown) => {};
  const { app, calls } = setup(() => new Promise((resolve) => (done = resolve)));
  const first = pinChat(app, "one", { id: "a", pinned: false }, true);
  await pinChat(app, "one", { id: "a", pinned: true }, false);
  assert.equal(calls.length, 1);
  done({ id: "a", pinned: true });
  await first;
});
