import { test } from "node:test";
import assert from "node:assert/strict";
import { createStore } from "solid-js/store";
import { createDeltaBatch, freshChat, landItems, reduceEvent, replacedUndo, withoutUndone, type Live } from "../src/renderer/sync";
import type { EventEnvelope, Item, Thread } from "@haarness/sdk";
test("replayed durable items replace streamed text without duplicating the conversation", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  let eventId = 0;
  const event = (type: string, payload: unknown) =>
    reduceEvent(state, set, {
      eventId: ++eventId,
      type,
      payload,
      threadId: "thread",
      turnId: "turn",
      serverInstanceId: "instance",
    } as EventEnvelope);
  event("turn.text_delta", { delta: "First " });
  event("turn.text_delta", { delta: "reply" });
  assert.equal(state.streams.turn.text, "First reply");
  const item = {
    id: "item",
    threadId: "thread",
    turnId: "turn",
    sequence: 2,
    data: { type: "assistant_message", text: "First reply" },
  };
  event("item.created", item);
  event("item.created", item);
  assert.equal(state.items.length, 1);
  assert.equal(state.streams.turn.text, "");
  event("item.created", {
    ...item,
    id: "user",
    sequence: 1,
    data: { type: "user_message", text: "Request" },
  });
  assert.deepEqual(
    state.items.map((item) => item.id),
    ["user", "item"],
  );
  event("permission.requested", {
    permissionId: "approval",
    threadId: "thread",
  });
  event("permission.requested", {
    permissionId: "approval",
    threadId: "thread",
  });
  assert.equal(state.permissions.length, 1);
  event("permission.resolved", { permissionId: "approval" });
  assert.equal(state.permissions.length, 0);
});

test("a note saved before a call takes the live reply and the live thought it first streamed as", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  let eventId = 0;
  const event = (type: string, payload: unknown) =>
    reduceEvent(state, set, {
      eventId: ++eventId,
      type,
      payload,
      threadId: "thread",
      turnId: "turn",
      serverInstanceId: "instance",
    } as EventEnvelope);
  const saved = (id: string, sequence: number, note: boolean) => ({
    id,
    threadId: "thread",
    turnId: "turn",
    sequence,
    data: { type: "assistant_message", text: "I'll run the tests now.", ...(note ? { note } : {}) },
  });
  event("turn.reasoning_delta", { delta: "Checking the failing test." });
  event("turn.text_delta", { delta: "I'll run the tests now." });
  // An ordinary reply leaves the thought streaming beside it.
  event("item.created", saved("reply", 1, false));
  assert.deepEqual(state.streams.turn, { text: "", reasoning: "Checking the failing test." });
  // A long note streamed as reasoning first; saved, it is reply text.
  event("turn.reasoning_delta", { delta: "\n\nI'll run the tests now." });
  event("turn.text_delta", { delta: "I'll run the tests now." });
  event("item.created", saved("note", 2, true));
  assert.deepEqual(state.streams.turn, { text: "", reasoning: "" });
});
test("a chat created moments ago opens without a history request, unless late or after a reconnect", () => {
  const created = { at: 10_000, stream: 4 };
  assert.equal(freshChat(created, 10_000, 4), true);
  assert.equal(freshChat(created, 12_999, 4), true);
  // The open was superseded and came back later: whatever happened since is loaded.
  assert.equal(freshChat(created, 13_000, 4), false);
  // The event stream reconnected in between and may have missed its first events.
  assert.equal(freshChat(created, 10_500, 5), false);
});

test("a history read keeps what the running turn wrote while it was in flight", () => {
  const item = (id: string, sequence: number, thread = "thread"): Item => ({
    id,
    threadId: thread,
    turnId: "turn",
    sequence,
    createdAt: "2026-10-16T00:00:00Z",
    data: { type: "assistant_message", text: id },
  });
  const event = (type: string, payload: unknown) =>
    ({ eventId: 1, type, payload, serverInstanceId: "instance" }) as EventEnvelope;
  // The read the compaction asked for, and what arrived before it landed:
  // the compaction item it already holds, the turn's next reply, another
  // chat's item and an unrelated event.
  const read = [item("before", 1), item("compaction", 2)];
  const landed = landItems(
    read,
    [
      event("item.created", item("compaction", 2)),
      event("turn.text_delta", { delta: "x" }),
      event("item.created", item("reply", 3)),
      event("item.created", item("elsewhere", 4, "other")),
    ],
    "thread",
  );
  assert.deepEqual(
    landed.map((value) => value.id),
    ["before", "compaction", "reply"],
  );
  // Nothing arrived meanwhile: the read is the history.
  assert.deepEqual(landItems(read, [], "thread"), read);
});

test("a slash command's message shows what the command expanded to, live and after a read", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  const message = (text: string): Item => ({
    id: "message",
    threadId: "thread",
    turnId: "turn",
    sequence: 1,
    createdAt: "2026-10-16T00:00:00Z",
    data: { type: "user_message", text },
  });
  const event = (type: string, payload: unknown) =>
    ({ eventId: 1, type, payload, serverInstanceId: "instance" }) as EventEnvelope;
  reduceEvent(state, set, event("item.created", message("/review src")));
  reduceEvent(state, set, event("item.updated", message("Review src carefully.")));
  assert.deepEqual(
    state.items.map((item) => item.data.type === "user_message" && item.data.text),
    ["Review src carefully."],
  );
  // Another chat's rewrite leaves this one alone.
  reduceEvent(state, set, event("item.updated", { ...message("elsewhere"), threadId: "other" }));
  assert.equal(state.items.length, 1);
  // A read sent before the rewrite still lands with it.
  const landed = landItems([message("/review src")], [event("item.updated", message("Review src carefully."))], "thread");
  assert.equal(landed[0].data.type === "user_message" && landed[0].data.text, "Review src carefully.");
});

test("steering taken back before the agent read it leaves the open chat, live and after a read", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  const message = (id: string, sequence: number, text = id): Item => ({
    id,
    threadId: "thread",
    turnId: "turn",
    sequence,
    createdAt: "2026-10-16T00:00:00Z",
    data: { type: "user_message", text, queued: true },
  });
  const event = (type: string, payload: unknown) =>
    ({ eventId: 1, type, payload, serverInstanceId: "instance" }) as EventEnvelope;
  const gone = (itemId: string, threadId = "thread") => event("item.deleted", { itemId, threadId, turnId: "turn" });
  const shown = (items: Item[]) => items.map((item) => item.data.type === "user_message" && item.data.text);
  reduceEvent(state, set, event("item.created", message("one", 1)));
  reduceEvent(state, set, event("item.created", message("two", 2)));
  reduceEvent(state, set, event("item.updated", message("two", 2, "two, reworded")));
  assert.deepEqual(shown(state.items), ["one", "two, reworded"]);
  // Another chat's, and one this chat does not hold, change nothing.
  reduceEvent(state, set, gone("one", "other"));
  reduceEvent(state, set, gone("three"));
  assert.deepEqual(shown(state.items), ["one", "two, reworded"]);
  reduceEvent(state, set, gone("one"));
  assert.deepEqual(shown(state.items), ["two, reworded"]);
  // A read the server answered before they left lands without them, and with
  // one that came and went in the meantime neither.
  const landed = landItems(
    [message("one", 1), message("two", 2)],
    [
      gone("one"),
      event("item.updated", message("two", 2, "two, reworded")),
      event("item.created", message("three", 3)),
      gone("three"),
    ],
    "thread",
  );
  assert.deepEqual(shown(landed), ["two, reworded"]);
});

test("a review runs from its reviewing status until any other status or the turn's end", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  let eventId = 0;
  const event = (type: string, payload: unknown) =>
    reduceEvent(state, set, {
      eventId: ++eventId,
      type,
      payload,
      threadId: "thread",
      turnId: "turn",
      serverInstanceId: "instance",
    } as EventEnvelope);
  // Read through a function: an assertion would narrow the store's field.
  const review = () => state.reviews?.turn;
  event("turn.status", { state: "tool", tool: "bash", callId: "call-1" });
  assert.equal(review(), undefined);
  const before = Date.now();
  event("turn.status", { state: "reviewing", tool: "bash", callId: "call-1" });
  assert.equal(review()?.callId, "call-1");
  const at = review()!.at;
  assert.ok(at >= before);
  // A repeated status keeps the time the review started.
  event("turn.status", { state: "reviewing", tool: "bash", callId: "call-1" });
  assert.equal(review()?.at, at);
  event("turn.status", { state: "waiting_permission" });
  assert.equal(review(), undefined);
  event("turn.status", { state: "reviewing", tool: "bash", callId: "call-2" });
  assert.equal(review()?.callId, "call-2");
  event("turn.finished", { id: "turn", status: "completed" });
  assert.equal(review(), undefined);
});

test("a pause on computer use's strip is followed by chat and ends with the server's word or the turn", () => {
  const [state, set] = createStore<Live>({ selected: "other", threads: [], items: [], turns: [], streams: {}, permissions: [], questions: [], elicitations: [], planReviews: [] });
  let eventId = 0;
  const event = (type: string, payload: unknown, threadId = "thread") =>
    reduceEvent(state, set, { eventId: ++eventId, type, payload, threadId, turnId: "turn", serverInstanceId: "instance" } as EventEnvelope);
  const paused = () => state.computerPaused;
  event("computer_use.updated", { paused: true });
  assert.equal(paused(), "thread", "kept while another chat is open");
  event("computer_use.updated", { paused: false }, "elsewhere");
  assert.equal(paused(), "thread", "another chat's end is not this one's");
  event("computer_use.updated", { paused: false });
  assert.equal(paused(), undefined);
  event("computer_use.updated", { paused: true });
  event("turn.finished", { id: "turn", status: "completed" }, "elsewhere");
  assert.equal(paused(), "thread");
  event("turn.finished", { id: "turn", status: "interrupted" });
  assert.equal(paused(), undefined);
});

test("requests announced again are each updated where they stand in the queue", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  let eventId = 0;
  const event = (type: string, payload: unknown) =>
    reduceEvent(state, set, {
      eventId: ++eventId,
      type,
      payload,
      threadId: "thread",
      turnId: "turn",
      serverInstanceId: "instance",
    } as EventEnvelope);
  for (const id of ["first", "second", "third"])
    event("permission.requested", { permissionId: id, threadId: "thread" });
  // Auto turns on: every waiting card says the reviewer is deciding it.
  for (const id of ["third", "first", "second"])
    event("permission.requested", { permissionId: id, threadId: "thread", review: { status: "reviewing" } });
  const order = () => state.permissions.map((item) => item.permissionId);
  const statuses = () => state.permissions.map((item) => item.review?.status);
  assert.deepEqual(order(), ["first", "second", "third"]);
  assert.deepEqual(statuses(), ["reviewing", "reviewing", "reviewing"]);
  // The reviewer leaves two to the person and allows one.
  event("permission.requested", { permissionId: "second", threadId: "thread", review: { status: "asked", rationale: "Two." } });
  event("permission.resolved", { permissionId: "third" });
  event("permission.requested", { permissionId: "first", threadId: "thread", review: { status: "asked", rationale: "One." } });
  assert.deepEqual(order(), ["first", "second"]);
  assert.deepEqual(
    state.permissions.map((item) => item.review?.rationale),
    ["One.", "Two."],
  );
});

test("command reports keep each command whole and never take it back to running", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  let eventId = 0;
  const event = (type: string, payload: unknown) =>
    reduceEvent(state, set, {
      eventId: ++eventId,
      type,
      payload,
      threadId: "thread",
      turnId: "turn",
      serverInstanceId: "instance",
    } as EventEnvelope);
  const command = {
    id: "c1",
    threadId: "thread",
    rootThreadId: "thread",
    turnId: "turn",
    callId: "call",
    command: "npm test",
    background: false,
    state: "running",
    startedAt: "2026-10-29T10:00:00Z",
    movesAt: "2026-10-29T10:01:00Z",
    outputBytes: 0,
    deliversNotice: false,
  };
  event("command.updated", command);
  assert.equal(state.shellCommands?.c1.movesAt, "2026-10-29T10:01:00Z");
  // Moved: the report leaves its move time out, and the store does too.
  const { movesAt: _moved, ...rest } = command;
  event("command.updated", { ...rest, background: true, movedBy: "limit", backgroundAt: "2026-10-29T10:01:00Z" });
  assert.equal(state.shellCommands?.c1.background, true);
  assert.equal(state.shellCommands?.c1.movesAt, undefined);
  event("command.output", { id: "c1", size: 120 });
  event("command.output", { id: "c1", size: 480 });
  assert.equal(state.commandOutput?.c1, 480);
  event("command.updated", { ...rest, background: true, state: "stopped", endedBy: "person" });
  event("command.updated", { ...rest, background: true, state: "running" });
  assert.equal(state.shellCommands?.c1.state, "stopped");
});
test("a message sent after an undo drops the undone turns at once; a Redo keeps the turns it restores", () => {
  const thread = { id: "chat", revert: { sequence: 2, snapshotId: "backup" } } as Thread;
  const event = (turnId: string | null, revert: unknown = null) =>
    ({ type: "thread.updated", threadId: "chat", turnId, payload: { id: "chat", revert }, eventId: 1, createdAt: "", schemaVersion: "1", serverInstanceId: "s" }) as EventEnvelope;
  // The new turn clears the undo.
  const undo = replacedUndo(event("new"), [thread], "chat");
  assert.equal(undo?.sequence, 2);
  const item = (sequence: number, turnId: string) => ({ id: String(sequence), threadId: "chat", turnId, sequence, createdAt: "", data: { type: "user_message", text: "x" } }) as Item;
  assert.deepEqual(
    withoutUndone([item(1, "old"), item(2, "old"), item(3, "undone"), item(4, "undone"), item(5, "new")], undo!, "new").map((value) => value.id),
    ["1", "2", "5"],
  );
  // A Redo clears it with no turn: nothing is dropped.
  assert.equal(replacedUndo(event(null), [thread], "chat"), undefined);
  // Another chat, an undo still pending, or a chat with none: nothing either.
  assert.equal(replacedUndo(event("new"), [thread], "other"), undefined);
  assert.equal(replacedUndo(event("new", { sequence: 1, snapshotId: "b" }), [thread], "chat"), undefined);
  assert.equal(replacedUndo(event("new"), [{ id: "chat" } as Thread], "chat"), undefined);
});

test("an engine's limit stays with its chat until a later turn gets through", () => {
  const [state, set] = createStore<Live>({
    selected: "thread",
    threads: [],
    items: [],
    turns: [],
    streams: {},
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
  });
  let eventId = 0;
  const event = (type: string, turnId: string, payload: unknown, threadId = "thread") =>
    reduceEvent(state, set, { eventId: ++eventId, type, payload, threadId, turnId, serverInstanceId: "instance" } as EventEnvelope);
  const limit = { engineId: "codex", engineName: "Codex", message: "Weekly limit reached.", resetAt: "2027-01-04T09:00:00Z", window: "weekly" };
  event("engine.limit", "one", limit);
  assert.equal(state.limits?.thread.message, "Weekly limit reached.");
  assert.equal(state.limits?.thread.resetAt, "2027-01-04T09:00:00Z");
  // The turn that ran into it says nothing new, and neither does one that failed.
  event("turn.finished", "one", { id: "one", status: "completed" });
  event("turn.finished", "two", { id: "two", status: "failed" });
  assert.ok(state.limits?.thread);
  event("turn.finished", "other", { id: "other", status: "completed" }, "elsewhere");
  assert.ok(state.limits?.thread);
  event("turn.finished", "three", { id: "three", status: "completed" });
  assert.equal(state.limits?.thread, undefined);
  // Said without a word of what it is, it is nothing to show.
  event("engine.limit", "four", { engineId: "codex" });
  assert.equal(state.limits?.thread, undefined);
});

test("streamed words are drawn once a frame, in order, and before any event that follows them", () => {
  const applied: EventEnvelope[][] = [];
  let frame: (() => void) | undefined;
  let frames = 0;
  const batch = createDeltaBatch(
    (events) => applied.push(events),
    (flush) => {
      frames++;
      frame = flush;
      return () => (frame = undefined);
    },
  );
  const event = (type: string, delta: string, turnId = "turn") =>
    ({ type, turnId, threadId: "thread", payload: { delta } }) as unknown as EventEnvelope;
  const shown = () => applied.map((events) => events.map((item) => [item.type, item.turnId, (item.payload as { delta: string }).delta]));
  for (const word of ["One ", "two ", "three"]) assert.equal(batch.add(event("turn.text_delta", word)), true);
  batch.add(event("turn.reasoning_delta", "hm"));
  batch.add(event("turn.text_delta", "other", "second"));
  assert.deepEqual(shown(), []);
  assert.equal(frames, 1);
  frame!();
  assert.deepEqual(shown(), [[
    ["turn.text_delta", "turn", "One two three"],
    ["turn.reasoning_delta", "turn", "hm"],
    ["turn.text_delta", "second", "other"],
  ]]);
  // Any other event is the caller's, once the words before it are in.
  batch.add(event("turn.text_delta", " four"));
  assert.equal(batch.add(event("item.created", "")), false);
  batch.flush();
  assert.equal(shown().length, 2);
  assert.equal(frame, undefined);
  batch.flush();
  assert.equal(shown().length, 2);
  // A chat left behind takes its waiting words with it.
  batch.add(event("turn.text_delta", "gone"));
  batch.drop();
  batch.flush();
  assert.equal(shown().length, 2);
});
