import { test } from "node:test";
import assert from "node:assert/strict";
import { sessionKey } from "../src/projects";
import { STOP_RETRY_MS, createStops } from "../src/renderer/stopping";

/** Stops under a clock the test moves, and requests it answers. */
function bench() {
  let time = 1_000;
  let timers: { at: number; run: () => void }[] = [];
  const stops = createStops({
    now: () => time,
    after: (ms, run) => {
      const timer = { at: time + ms, run };
      timers.push(timer);
      return () => void (timers = timers.filter((item) => item !== timer));
    },
  });
  const sent: { key: string; answer: () => void; fail: (error: Error) => void }[] = [];
  return {
    stops,
    sent,
    timers: () => timers.length,
    press: (key: string) =>
      stops.stop(
        key,
        () => new Promise<void>((answer, fail) => sent.push({ key, answer, fail })),
      ),
    /** Moves the clock; `late` leaves the timers due waiting. */
    pass(ms: number, late = false) {
      time += ms;
      if (late) return;
      for (const timer of timers.filter((item) => item.at <= time)) {
        timers = timers.filter((item) => item !== timer);
        timer.run();
      }
    },
  };
}
const a = sessionKey("local", "chat-a");
const b = sessionKey("local", "chat-b");

test("pressing Stop again while it is on its way sends nothing more", async () => {
  const { stops, sent, press, timers } = bench();
  const first = press(a);
  await Promise.all([press(a), press(a), press(a)]);
  assert.equal(sent.length, 1);
  assert.equal(stops.stopping(a), true);
  sent[0].answer();
  await first;
  assert.equal(stops.stopping(a), false);
  assert.equal(timers(), 0);
  void press(a);
  assert.equal(sent.length, 2);
});

test("a chat being stopped holds up no other, here or on another computer", async () => {
  const { stops, sent, press } = bench();
  const elsewhere = sessionKey("studio", "chat-a");
  void press(a);
  assert.deepEqual([stops.stopping(a), stops.stopping(b), stops.stopping(elsewhere)], [true, false, false]);
  const second = press(b);
  void press(elsewhere);
  assert.deepEqual(sent.map((item) => item.key), [a, b, elsewhere]);
  sent[1].answer();
  await second;
  assert.deepEqual([stops.stopping(a), stops.stopping(b), stops.stopping(elsewhere)], [true, false, true]);
});

test("a Stop without an answer can be sent again after five seconds", async () => {
  const { stops, sent, press, pass } = bench();
  const stalled = press(a);
  pass(STOP_RETRY_MS - 1);
  await press(a);
  assert.equal(sent.length, 1);
  pass(1);
  assert.equal(stops.stopping(a), false);
  const retry = press(a);
  assert.equal(sent.length, 2);
  // The stalled one answering at last leaves the retry on its way.
  sent[0].answer();
  await stalled;
  assert.equal(stops.stopping(a), true);
  // Its own five seconds count from when it was sent.
  pass(STOP_RETRY_MS - 1);
  assert.equal(stops.stopping(a), true);
  sent[1].answer();
  await retry;
  assert.equal(stops.stopping(a), false);
});

test("a timer that comes late does not hold the chat longer", () => {
  const { stops, sent, press, pass } = bench();
  void press(a);
  pass(STOP_RETRY_MS, true);
  assert.equal(stops.stopping(a), false);
  void press(a);
  assert.equal(sent.length, 2);
  assert.equal(stops.stopping(a), true);
});

test("the end of the chat's turn frees it at once", async () => {
  const { stops, sent, press, timers } = bench();
  const first = press(a);
  void press(b);
  stops.ended(a);
  assert.deepEqual([stops.stopping(a), stops.stopping(b)], [false, true]);
  assert.equal(timers(), 1);
  // The next turn's Stop, while the first is still being answered.
  void press(a);
  assert.equal(sent.length, 3);
  sent[0].answer();
  await first;
  assert.equal(stops.stopping(a), true);
  // A chat with no Stop on its way is left as it is.
  stops.ended(sessionKey("local", "chat-c"));
  assert.deepEqual([stops.stopping(a), stops.stopping(b)], [true, true]);
});

test("a refused Stop says why and can be sent again at once", async () => {
  const { stops, sent, press, timers } = bench();
  const refused = press(a);
  sent[0].fail(new Error("offline"));
  await assert.rejects(refused, /offline/);
  assert.equal(stops.stopping(a), false);
  assert.equal(timers(), 0);
  void press(a);
  assert.equal(sent.length, 2);
});
