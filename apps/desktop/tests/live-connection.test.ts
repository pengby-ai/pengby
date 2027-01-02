import assert from "node:assert/strict";
import { mkdtemp, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import type { ServerInfo } from "@haarness/sdk";
import { createFollowUps, programStamp, stillServing, type OpenServer } from "../src/main/live-connection";

const info = (changes: Partial<ServerInfo> = {}) =>
  ({
    name: "pengby",
    schemaVersion: "1",
    serverInstanceId: "run-1",
    pid: 4100,
    workspace: "/work/alpha",
    projectTrusted: true,
    eventCursor: 7,
    ...changes,
  }) as ServerInfo;
const open = { trust: true, info: info(), program: "build-1" };
const wanted = { trust: true, program: "build-1" };
const alive = () => true;

test("a connection whose server still runs is used with what the server says now", async () => {
  const now = info({ eventCursor: 42 });
  assert.equal(await stillServing(open, wanted, async () => now, alive), now);
});

test("another trust, another build, an older server or a doubt goes the long way without asking", async () => {
  let asked = 0;
  const ask = async () => (asked++, info());
  for (const [server, want] of [
    [open, { ...wanted, trust: false }],
    [open, { ...wanted, program: "build-2" }],
    [{ ...open, upgradePending: true }, wanted],
    [{ ...open, program: undefined }, wanted],
    [{ ...open, info: info({ pid: undefined }) }, wanted],
  ] satisfies [OpenServer, typeof wanted][])
    assert.equal(await stillServing(server, want, ask, alive), undefined);
  assert.equal(asked, 0);
});

test("a port whose server ended is never sent its token", async () => {
  let asked = 0;
  const gone = await stillServing(open, wanted, async () => (asked++, info()), (pid) => pid !== 4100);
  assert.equal(gone, undefined);
  assert.equal(asked, 0);
});

test("anything else answering there is not the project's server", async () => {
  for (const other of [
    { name: "something-else" },
    { schemaVersion: "2" },
    { serverInstanceId: "run-2" },
    { pid: 4200 },
    { workspace: "/work/beta" },
    // Its configuration was turned off by another window or the CLI.
    { projectTrusted: false },
  ])
    assert.equal(await stillServing(open, wanted, async () => info(other as Partial<ServerInfo>), alive), undefined);
  assert.equal(
    await stillServing(open, wanted, () => Promise.reject(new Error("timed out")), alive),
    undefined,
  );
});

test("a program put in the place of another is another one", async () => {
  const folder = await mkdtemp(join(tmpdir(), "live-connection-"));
  try {
    const path = join(folder, "program");
    await writeFile(path, "one");
    const first = await programStamp(path);
    assert.equal(await programStamp(path), first);
    await writeFile(path + ".new", "two");
    await rename(path + ".new", path);
    assert.notEqual(await programStamp(path), first);
  } finally {
    await rm(folder, { recursive: true, force: true });
  }
});

/** Follow-ups on a clock of the test's own, and what ran by then. */
function timed(every: number) {
  let time = 1_000;
  let timers = 0;
  const waiting = new Map<number, { run: () => void; at: number }>();
  const ran: string[] = [];
  const followUps = createFollowUps({
    run: async (id) => void ran.push(id),
    after: 1_500,
    every,
    now: () => time,
    schedule: (run, ms) => {
      waiting.set(++timers, { run, at: time + ms });
      return timers as unknown as ReturnType<typeof setTimeout>;
    },
    cancel: (timer) => void waiting.delete(timer as unknown as number),
  });
  const pass = (ms: number) => {
    time += ms;
    for (const [id, timer] of [...waiting])
      if (timer.at <= time) {
        waiting.delete(id);
        timer.run();
      }
  };
  return { followUps, ran, pass };
}

test("a run of switches is followed up once, and not again for a while", () => {
  const { followUps, ran, pass } = timed(60_000);
  followUps.later("alpha");
  pass(1_000);
  followUps.later("beta");
  followUps.later("alpha");
  pass(1_000);
  assert.equal(ran.length, 0, "still being switched");
  pass(600);
  assert.deepEqual([...ran].sort(), ["alpha", "beta"]);
  followUps.later("alpha");
  pass(30_000);
  assert.equal(ran.length, 2);
  assert.deepEqual(followUps.waiting, ["alpha"]);
  pass(30_000);
  assert.equal(ran.length, 3, "the latest switch is still followed up");
  assert.deepEqual(followUps.waiting, []);
});

test("the list of worktrees is read after every opening, however soon the next", () => {
  const { followUps, ran, pass } = timed(0);
  for (let opening = 1; opening <= 3; opening++) {
    followUps.later("");
    pass(1_500);
    assert.equal(ran.length, opening);
  }
});
