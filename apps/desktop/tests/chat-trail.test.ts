import test from "node:test";
import assert from "node:assert/strict";
import { emptyTrail, stepped, visited, type Stop, type Trail } from "../src/renderer/chat-trail";

const stop = (thread: string, connection = "local:/a"): Stop => ({ connection, thread });
const walk = (...threads: string[]) => threads.reduce<Trail>((trail, id) => visited(trail, stop(id)), emptyTrail);
const always = () => true;

test("back and forward walk the chats in the order they were shown", () => {
  let trail = walk("one", "two", "three");
  const back = stepped(trail, -1, stop("three"), always)!;
  assert.equal(back.stop.thread, "two");
  trail = visited(back.trail, back.stop);
  assert.equal(trail.stops.length, 3, "showing the chat gone back to is no new stop");
  assert.equal(stepped(trail, 1, stop("two"), always)!.stop.thread, "three");
  assert.equal(stepped(walk("one"), -1, stop("one"), always), undefined);
  assert.equal(stepped(walk("one"), 1, stop("one"), always), undefined);
});

test("a chat opened after going back replaces what was ahead", () => {
  const back = stepped(walk("one", "two", "three"), -1, stop("three"), always)!;
  const trail = visited(back.trail, stop("four"));
  assert.deepEqual(trail.stops.map((item) => item.thread), ["one", "two", "four"]);
  assert.equal(stepped(trail, 1, stop("four"), always), undefined);
});

test("from a new chat, back leads to the chat shown last", () => {
  assert.equal(stepped(walk("one", "two"), -1, undefined, always)!.stop.thread, "two");
});

test("a chat that is gone is passed over, and the same chat never steps to itself", () => {
  const trail = walk("one", "gone", "one", "three");
  const alive = (item: Stop) => item.thread !== "gone";
  const first = stepped(trail, -1, stop("three"), alive)!;
  assert.equal(first.stop.thread, "one");
  assert.equal(stepped(first.trail, -1, stop("one"), alive), undefined);
});

test("the trail keeps a bounded number of chats", () => {
  const trail = walk(...Array.from({ length: 90 }, (_, index) => "chat-" + index));
  assert.equal(trail.stops.length, 60);
  assert.equal(trail.stops[trail.at].thread, "chat-89");
});

test("the same chat id on another server is another stop", () => {
  const trail = visited(visited(emptyTrail, stop("one")), stop("one", "cloud:b"));
  assert.equal(trail.stops.length, 2);
});
