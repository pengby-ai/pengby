import assert from "node:assert/strict";
import test from "node:test";
import { createSaves } from "../src/main/saves";

/** Saves of `state`, each held until `finish` is called. */
function held() {
  const disk: string[] = [];
  const writes: { finish: () => void; fail: () => void }[] = [];
  const state = { value: "" };
  const saves = createSaves(async () => {
    const text = state.value;
    await new Promise<void>((finish, reject) => writes.push({ finish, fail: () => reject(new Error("disk full")) }));
    disk.push(text);
  });
  const change = (value: string) => {
    state.value = value;
    return saves.save();
  };
  return { disk, writes, change, saves };
}
const turn = () => new Promise((resolve) => setImmediate(resolve));

test("changes made while a file is written share the one write after it", async () => {
  const { disk, writes, change, saves } = held();
  const first = change("a");
  await turn();
  const rest = [change("ab"), change("abc"), change("abcd")];
  await turn();
  assert.equal(writes.length, 1, "one write at a time");
  let done = 0;
  for (const save of rest) void save.then(() => done++);
  writes[0].finish();
  await first;
  await turn();
  assert.equal(done, 0, "a save is not done before what it asked for is on disk");
  writes[1].finish();
  await Promise.all(rest);
  await saves.settled();
  assert.deepEqual(disk, ["a", "abcd"]);
});

test("a change made once a write has begun gets a write of its own", async () => {
  const { disk, writes, change } = held();
  const first = change("a");
  await turn();
  const second = change("b");
  writes[0].finish();
  await first;
  await turn();
  // The second write has taken its text by now.
  const third = change("c");
  writes[1].finish();
  await second;
  await turn();
  writes[2].finish();
  await third;
  assert.deepEqual(disk, ["a", "b", "c"]);
});

test("a failed write says so to those waiting for it, and the next one goes on", async () => {
  const { disk, writes, change, saves } = held();
  const first = change("a");
  await turn();
  const second = change("b");
  writes[0].fail();
  await assert.rejects(first, /disk full/);
  await turn();
  writes[1].finish();
  await second;
  await saves.settled();
  assert.deepEqual(disk, ["b"]);
});
