import assert from "node:assert/strict";
import test from "node:test";
import type * as T from "@haarness/sdk";
import { createThreadItems, sameItems } from "../src/renderer/thread-items";

const item = (thread: string, sequence: number, text = `${thread} ${sequence}`) =>
  ({
    id: `${thread}-${sequence}`,
    threadId: thread,
    turnId: "turn",
    sequence,
    data: { type: "assistant_message", text },
  }) as unknown as T.Item;
const event = (type: string, threadId: string, payload: unknown = {}, more: Partial<T.EventEnvelope> = {}) =>
  ({ type, threadId, payload, eventId: 1, serverInstanceId: "run", ...more }) as unknown as T.EventEnvelope;
const texts = (items: T.Item[] | undefined) => items?.map((value) => (value.data as { text: string }).text);
const turn = () => new Promise((resolve) => setImmediate(resolve));

/** A server whose answers wait for `answer`. */
function server(limits: { chats?: number; text?: number } = {}) {
  const asked: { connection: string; thread: string; answer: (items: T.Item[]) => void; fail: (error: Error) => void }[] = [];
  let time = 0;
  const history = createThreadItems({
    read: (connection, thread) =>
      new Promise((answer, fail) => void asked.push({ connection, thread, answer, fail })),
    now: () => time,
    ...limits,
  });
  history.enter("alpha", "run", 0);
  return {
    history,
    asked,
    pass: (ms: number) => void (time += ms),
    /** Reads `thread` and answers with `items`. */
    async read(thread: string, items: T.Item[]) {
      const loaded = history.load(thread, true);
      asked.at(-1)!.answer(items);
      return loaded;
    },
  };
}

test("a chat read once is known at once, and a press and its click read it once", async () => {
  const { history, asked, pass } = server();
  assert.equal(history.peek("a"), undefined);
  const pressed = history.load("a");
  const clicked = history.load("a");
  assert.equal(asked.length, 1, "the click joins the read the press began");
  asked[0].answer([item("a", 1)]);
  assert.equal(await pressed, await clicked);
  assert.deepEqual(texts(history.peek("a")), ["a 1"]);
  pass(200);
  await history.load("a");
  assert.equal(asked.length, 1, "read while the button was down");
  pass(900);
  void history.load("a");
  assert.equal(asked.length, 2, "looked at again later, it is read again");
});

test("events reach the chats that are not on screen, and a read on its way", async () => {
  const { history, asked, read } = server();
  await read("a", [item("a", 1), item("a", 3)]);
  const before = history.peek("a")!;
  history.event(event("item.created", "a", item("a", 2)), []);
  history.event(event("item.updated", "a", item("a", 3, "rewritten")), []);
  history.event(event("item.created", "b", item("b", 1)), []);
  assert.deepEqual(texts(history.peek("a")), ["a 1", "a 2", "rewritten"]);
  assert.equal(before.length, 2, "a list on screen is never changed in place");
  assert.equal(history.peek("b"), undefined, "an event alone is not a history");

  const again = history.load("a", true);
  history.event(event("item.created", "a", item("a", 4)), []);
  asked.at(-1)!.answer([item("a", 1), item("a", 2), item("a", 3, "rewritten")]);
  assert.deepEqual(texts(await again), ["a 1", "a 2", "rewritten", "a 4"], "answered before the item was made");
  assert.deepEqual(texts(history.peek("a")), ["a 1", "a 2", "rewritten", "a 4"]);
});

for (const type of ["thread.compacted", "thread.reverted", "thread.unreverted", "thread.deleted"])
  test(`${type} drops the history, and a read under way is made again`, async () => {
    const { history, asked, read } = server();
    await read("a", [item("a", 1)]);
    await read("b", [item("b", 1)]);
    const reading = history.load("a", true);
    history.event(event(type, "a"), []);
    assert.equal(history.peek("a"), undefined);
    assert.ok(history.peek("b"), "another chat's history stays");
    asked.at(-1)!.answer([item("a", 1, "from before")]);
    await turn();
    assert.equal(asked.length, 4, "the answer may be from before the event");
    asked.at(-1)!.answer([item("a", 9, "from after")]);
    assert.deepEqual(texts(await reading), ["from after"]);
    assert.deepEqual(texts(history.peek("a")), ["from after"]);
  });

test("an undo, its redo and a message in its place drop the history; any other change keeps it", async () => {
  const { history, read } = server();
  const plain = { id: "a", title: "A" } as unknown as T.Thread;
  const undone = { ...plain, revert: { sequence: 3 } } as unknown as T.Thread;
  const updated = (thread: T.Thread) => event("thread.updated", "a", thread);
  await read("a", [item("a", 1)]);
  history.event(updated({ ...plain, title: "Renamed" } as T.Thread), [plain]);
  assert.ok(history.peek("a"));
  history.event(updated(undone), [plain]);
  assert.equal(history.peek("a"), undefined);
  await read("a", [item("a", 1)]);
  history.event(updated({ ...undone, title: "Renamed" } as T.Thread), [undone]);
  assert.ok(history.peek("a"));
  history.event(updated(plain), [undone]);
  assert.equal(history.peek("a"), undefined);
});

test("missed events or another server run leave nothing, and a read under way asks the new run", async () => {
  const { history, asked, read } = server();
  await read("a", [item("a", 1)]);
  const reading = history.load("b");
  history.clear();
  assert.deepEqual(history.kept, { chats: [], size: 0 });
  asked.at(-1)!.answer([item("b", 1, "the run before")]);
  await turn();
  asked.at(-1)!.answer([item("b", 1, "this run")]);
  assert.deepEqual(texts(await reading), ["this run"]);
});

test("a project comes back with its chats only when nothing happened there meanwhile", async () => {
  const { history, asked, read } = server();
  await read("a", [item("a", 1)]);
  history.leave("run", 7);
  assert.equal(history.enter("beta", "other", 3), false, "never open before");
  assert.equal(history.peek("a"), undefined, "one project never shows another's chat");
  await read("a", [item("a", 1, "beta's")]);
  history.event(event("item.created", "a", item("a", 2, "beta's too")), []);
  history.leave("other", 4);
  assert.equal(history.enter("alpha", "run", 7), true);
  assert.deepEqual(texts(history.peek("a")), ["a 1"]);

  for (const [instance, cursor] of [["run", 8], ["run-2", 7], ["run", undefined]] as const) {
    await read("a", [item("a", 1)]);
    history.leave("run", 7);
    assert.equal(history.enter("alpha", instance, cursor), false, `${instance} at ${cursor}`);
    assert.equal(history.peek("a"), undefined);
  }
  // Left before its stream began: nothing says how far it was followed.
  await read("a", [item("a", 1)]);
  history.leave("", 0);
  history.enter("alpha", "", 0);
  assert.equal(history.peek("a"), undefined);

  // What the project left behind was still being read.
  const late = history.load("a");
  history.leave("run", 7);
  history.enter("beta", "other", 9);
  asked.at(-1)!.answer([item("a", 1, "alpha's")]);
  assert.equal(await late, undefined);
  assert.equal(history.peek("a"), undefined);
});

test("the chats looked at longest ago go first, by number and by size", async () => {
  const few = server({ chats: 2 });
  await few.read("a", [item("a", 1)]);
  await few.read("b", [item("b", 1)]);
  few.history.peek("a");
  await few.read("c", [item("c", 1)]);
  assert.deepEqual(few.history.kept.chats, [["alpha", "a"], ["alpha", "c"]]);

  const small = server({ text: 1_000 });
  await small.read("a", [item("a", 1, "x".repeat(300))]);
  await small.read("b", [item("b", 1, "x".repeat(300))]);
  assert.equal(small.history.kept.chats.length, 2);
  // One that grows while it waits counts too.
  small.history.event(event("item.created", "b", item("b", 2, "x".repeat(300))), []);
  assert.deepEqual(small.history.kept.chats, [["alpha", "b"]]);
  await small.read("huge", [item("huge", 1, "x".repeat(5_000))]);
  assert.deepEqual(small.history.kept.chats, [["alpha", "b"]], "one with no room pushes nothing out");
  // Rewriting an item again and again is not growth.
  const size = small.history.kept.size;
  for (let i = 0; i < 20; i++)
    small.history.event(event("item.updated", "b", item("b", 2, "y".repeat(300))), []);
  assert.equal(small.history.kept.size, size);
});

test("chats the project no longer has go, and a read that failed is asked again", async () => {
  const { history, asked, read } = server();
  await read("a", [item("a", 1)]);
  await read("b", [item("b", 1)]);
  history.retain([{ id: "b" }]);
  assert.deepEqual(history.kept.chats, [["alpha", "b"]]);
  const reading = history.load("c");
  asked.at(-1)!.fail(new Error("unreachable"));
  await assert.rejects(reading, /unreachable/);
  void history.load("c").catch(() => {});
  assert.equal(asked.length, 4);
});

test("a read that says the same keeps the same objects, so nothing is drawn again", async () => {
  const before = [item("a", 1), item("a", 2)];
  assert.equal(sameItems(before, structuredClone(before)), before);
  const next = [...structuredClone(before), item("a", 3)];
  next[1] = item("a", 2, "rewritten");
  const merged = sameItems(before, next);
  assert.notEqual(merged, before);
  assert.equal(merged[0], before[0]);
  assert.equal(merged[1], next[1]);
  assert.equal(merged[2], next[2]);
  assert.notEqual(sameItems(before, [before[0]]), before);
  const { history, read } = server();
  const first = await read("a", before);
  assert.equal(await read("a", structuredClone(before)), first);
  assert.equal(history.peek("a"), first);
});

test("item.deleted drops removed steering from a kept history and an in-flight read", async () => {
  const { history, asked, read } = server();
  const kept = [item("a", 1, "first"), item("a", 2, "to remove")];
  await read("a", kept);
  const sizeBefore = history.kept.size;
  history.event(event("item.deleted", "a", { itemId: kept[1].id }), []);
  assert.deepEqual(
    history.peek("a")?.map((entry) => entry.id),
    [kept[0].id],
  );
  assert.ok(history.kept.size < sizeBefore);

  const pending = history.load("b");
  const list = [item("b", 1, "stay"), item("b", 2, "drop while reading")];
  history.event(event("item.deleted", "b", { itemId: list[1].id }), []);
  asked.at(-1)!.answer(list);
  const landed = await pending;
  assert.deepEqual(
    landed?.map((entry) => entry.id),
    [list[0].id],
  );
});
