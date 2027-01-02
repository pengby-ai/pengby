import assert from "node:assert/strict";
import { test } from "node:test";
import { Chat } from "../src/chat.ts";
import { Connection } from "../src/connection.ts";
import type { ToView } from "../src/protocol.ts";
import { FakeServer, until, type Request } from "./server.ts";

const CHAT = "chat-1";
let sequence = 0;
const item = (data: Record<string, unknown>, id = `item-${++sequence}`) => ({ id, sequence, threadId: CHAT, turnId: "turn-1", createdAt: "2026-12-31T00:00:00Z", data });
const turn = (status: string, id = "turn-1") => ({ id, threadId: CHAT, status });

interface Lab extends AsyncDisposable {
  chat: Chat;
  server: FakeServer;
  posted: ToView[];
  remembered: { chat?: string };
  /** How often a server was started. */
  starts: number;
  /** Whether a server is found without starting one. */
  found: boolean;
}

async function lab(remembered?: string): Promise<Lab> {
  const server = await new FakeServer("/project").start();
  const posted: ToView[] = [];
  const at = () => ({ url: server.url, token: server.token });
  const connection = new Connection("/project", {
    find: async () => (made.found ? at() : undefined),
    start: async () => {
      made.starts += 1;
      return at();
    },
  });
  const made: Lab = {
    server,
    posted,
    remembered: { chat: remembered },
    starts: 0,
    found: true,
    chat: new Chat(connection, {
      post: (message) => posted.push(message),
      remembered: () => made.remembered.chat,
      remember: (id) => (made.remembered.chat = id),
      retryMs: 10,
    }),
    async [Symbol.asyncDispose]() {
      this.chat.dispose();
      await server[Symbol.asyncDispose]();
    },
  };
  return made;
}

const listening = (one: Lab) => until(() => one.server.streams.size === 1, "the event stream");

test("a chat is read whole and then followed as it is written", async () => {
  await using one = await lab(CHAT);
  const { chat, server, posted } = one;
  server.chat(CHAT, [item({ type: "user_message", text: "Hello" }), item({ type: "user_message", text: "hidden", synthetic: true })]);
  assert.equal(await chat.open(false), true);
  await listening(one);
  assert.deepEqual(chat.state.rows.map((row) => row.kind), ["user"]);
  assert.equal(chat.state.chat?.title, "Chat chat-1");
  assert.equal(posted[0]!.type, "state");

  server.emit("turn.started", CHAT, turn("running"));
  for (const delta of ["Hi ", "there", "."]) server.emit("turn.text_delta", CHAT, { delta });
  server.emit("turn.text_delta", "another-chat", { delta: "not here" });
  await until(() => chat.state.text === "Hi there.");
  assert.ok(chat.state.running);
  await until(() => posted.filter((message) => message.type === "delta").map((message) => message.text).join("") === "Hi there.");

  server.emit("item.created", CHAT, item({ type: "assistant_message", text: "Hi there." }));
  server.emit("item.created", CHAT, item({ type: "tool_call", call_id: "c1", name: "edit", arguments: { path: "src/a.ts" } }));
  await until(() => chat.state.rows.length === 3);
  assert.equal(chat.state.text, "", "the written answer is a row now");
  const diff = { file: "src/a.ts", additions: 1, deletions: 1, status: "modified", before: "a\n", after: "b\n" };
  server.emit("item.created", CHAT, item({ type: "tool_result", call_id: "c1", name: "edit", output: "ok", is_error: false, metadata: { diffs: [diff] } }));
  await until(() => chat.state.rows.at(-1)?.kind === "tool" && (chat.state.rows.at(-1) as { state: string }).state === "done");
  const row = chat.state.rows.at(-1)!;
  assert.deepEqual(row.kind === "tool" && [row.target, row.files[0]!.lines], ["src/a.ts", ["@@ -1,1 +1,1 @@", "-a", "+b"]]);
  assert.equal(chat.change(row.id, "src/a.ts")?.after, "b\n");

  server.emit("item.created", CHAT, item({ type: "tool_call", call_id: "c2", name: "bash", arguments: { command: "sleep 9" } }));
  server.emit("turn.finished", CHAT, turn("interrupted"));
  await until(() => !chat.state.running);
  const last = chat.state.rows.at(-1)!;
  assert.equal(last.kind === "tool" && last.state, "failed", "a step the turn ended under does not spin on");
});

test("the first message starts a server and a chat, with what is attached and shown", async () => {
  await using one = await lab();
  const { chat, server } = one;
  one.found = false;
  assert.equal(await chat.open(false), false);
  assert.equal(one.starts, 0, "looking starts nothing");
  server.routes.set("POST /v1/threads", { id: CHAT, title: "", model: "m" });
  server.routes.set(`POST /v1/threads/${CHAT}/turns`, (request: Request) => ({ ...turn("running"), requestId: request.body.requestId }));
  chat.attach({ id: "1", label: "a.ts#L1", text: "a.ts#L1\n```\nx\n```" });
  chat.attach({ id: "1", label: "a.ts#L1", text: "a.ts#L1\n```\ny\n```" });
  chat.setEditor({ label: "a.ts#L1", text: "Open in the editor: a.ts, with a.ts#L1 selected." });
  assert.equal(chat.state.editor, undefined, "lines that are attached are not told twice");
  chat.setEditor({ label: "b.ts", text: "Open in the editor: b.ts" });
  assert.equal(chat.state.editor, "b.ts");
  await chat.send("Why?");
  assert.equal(one.starts, 1);
  assert.equal(one.remembered.chat, CHAT);
  const [sent] = server.sent("POST", `/v1/threads/${CHAT}/turns`);
  assert.equal(sent!.body.text, "Why?\n\na.ts#L1\n```\ny\n```\n\nOpen in the editor: b.ts");
  assert.ok(chat.state.running);
  assert.deepEqual(chat.state.attachments, []);
  assert.equal(one.posted.at(-1)!.type, "sent");
});

test("steering taken back from another client leaves the view", async () => {
  await using one = await lab(CHAT);
  const { chat, server, posted } = one;
  server.chat(CHAT);
  await chat.open(false);
  await listening(one);
  const steered = item({ type: "user_message", text: "use tabs", queued: true });
  server.emit("item.created", CHAT, steered);
  await until(() => chat.state.rows.length === 1);
  server.emit("item.deleted", "another-chat", { itemId: steered.id, threadId: "another-chat" });
  server.emit("item.deleted", CHAT, { itemId: steered.id, threadId: CHAT, turnId: "turn-1" });
  await until(() => chat.state.rows.length === 0);
  assert.deepEqual(posted.filter((message) => message.type === "gone"), [{ type: "gone", row: steered.id }]);
});

const STEERS = `/v1/threads/${CHAT}/steers`;
const conflict = (message: string) => [409, { error: { code: "conflict", message: `conflict: ${message}` } }];

/** A chat at work, with a message in it that the agent has not read. */
async function steered(more: Record<string, unknown> = {}, capabilities = ["steer-edit.v1"]) {
  const one = await lab(CHAT);
  const message = item({ type: "user_message", text: "use tabs", queued: true });
  one.server.capabilities = capabilities;
  one.server.chat(CHAT, [message], turn("running"), more);
  await one.chat.open(false);
  await listening(one);
  one.posted.length = 0;
  return { one, chat: one.chat, server: one.server, posted: one.posted, message, path: `${STEERS}/${message.id}` };
}
const shownRow = (chat: Chat) => chat.state.rows[0];

test("a message the agent has not read is rewritten where it stands", async () => {
  const { one, chat, server, posted, message, path } = await steered();
  await using _ = one;
  assert.equal(chat.state.changeable, true);
  const now = { ...message, data: { ...message.data, text: "use spaces" } };
  server.routes.set(`PATCH ${path}`, now);
  await chat.edit(message.id, "use spaces");
  assert.deepEqual(server.sent("PATCH", path)[0]!.body, { text: "use spaces" }, "its files are left as they are");
  const row = { id: message.id, kind: "user", text: "use spaces", waiting: true };
  assert.deepEqual(posted, [{ type: "row", row }, { type: "changed", row: message.id }]);
  // Changed by another client.
  server.emit("item.updated", CHAT, { ...message, data: { ...message.data, text: "use both" } });
  await until(() => (shownRow(chat) as { text: string }).text === "use both");
  assert.deepEqual(posted.at(-1), { type: "row", row: { ...row, text: "use both" } });
  server.emit("turn.finished", CHAT, turn("completed"));
  await until(() => !chat.state.running);
  assert.deepEqual([chat.state.changeable, shownRow(chat)], [false, { id: message.id, kind: "user", text: "use both" }]);
});

test("a message the agent has not read is taken back", async () => {
  const { one, chat, server, posted, message, path } = await steered();
  await using _ = one;
  server.routes.set(`DELETE ${path}`, { removed: true, itemId: message.id });
  await chat.remove(message.id);
  assert.deepEqual(chat.state.rows, []);
  server.emit("item.deleted", CHAT, { itemId: message.id, threadId: CHAT, turnId: "turn-1" });
  server.emit("turn.finished", CHAT, turn("completed"));
  await until(() => !chat.state.running);
  assert.deepEqual(posted.filter(({ type }) => type === "gone" || type === "changed"), [{ type: "gone", row: message.id }, { type: "changed", row: message.id }]);
});

test("a change that comes too late says why, and shows the message as it is", async () => {
  {
    const { one, chat, server, posted, message, path } = await steered();
    await using _ = one;
    server.routes.set(`PATCH ${path}`, () => conflict("This message was already read by the agent"));
    server.chat(CHAT, [message, item({ type: "queue_consumed", item_id: message.id })], turn("running"));
    await chat.edit(message.id, "use spaces");
    assert.deepEqual(posted, [
      { type: "row", row: { id: message.id, kind: "user", text: "use tabs" } },
      { type: "changed", row: message.id, problem: "This message was already read by the agent." },
    ]);
    await chat.remove(message.id);
    assert.equal(server.sent("DELETE", path).length, 0, "what is known to be read is not asked for again");
    assert.deepEqual(posted.at(-1), { type: "changed", row: message.id, problem: "It is too late to change this message." });
  }
  {
    const { one, chat, server, posted, message, path } = await steered();
    await using _ = one;
    server.routes.set(`DELETE ${path}`, () => conflict("This message was already removed or moved to the queue"));
    server.chat(CHAT, [], turn("running"));
    await chat.remove(message.id);
    assert.deepEqual(posted, [
      { type: "gone", row: message.id },
      { type: "changed", row: message.id, problem: "This message was already removed or moved to the queue." },
    ]);
  }
  {
    // The chat cannot be read again either: the refusal is enough.
    const { one, chat, server, message, path } = await steered();
    await using _ = one;
    server.routes.set(`DELETE ${path}`, () => conflict("This message was already processed"));
    server.routes.set(`GET /v1/threads/${CHAT}/items`, () => [500, { error: { code: "x", message: "broken" } }]);
    await chat.remove(message.id);
    assert.deepEqual(shownRow(chat), { id: message.id, kind: "user", text: "use tabs" });
  }
});

test("a change that failed leaves the message waiting, to try again", async () => {
  const { one, chat, server, posted, message, path } = await steered();
  await using _ = one;
  server.routes.set(`PATCH ${path}`, () => [400, { error: { code: "invalid", message: "The message is empty" } }]);
  await chat.edit(message.id, " ");
  assert.deepEqual(posted, [{ type: "changed", row: message.id, problem: "The message is empty" }]);
  assert.equal(chat.state.rows[0]?.kind === "user" && chat.state.rows[0].waiting, true);
});

test("an answer that is late does not make a message wait again that was read", async () => {
  const { one, chat, server, message, path } = await steered();
  await using _ = one;
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  server.routes.set(`PATCH ${path}`, () => held.then(() => message));
  const edit = chat.edit(message.id, "use tabs!");
  await until(() => server.sent("PATCH", path).length === 1);
  server.emit("item.created", CHAT, item({ type: "queue_consumed", item_id: message.id }));
  await until(() => shownRow(chat)?.kind === "user" && !(shownRow(chat) as { waiting?: boolean }).waiting);
  release();
  await edit;
  assert.deepEqual(shownRow(chat), { id: message.id, kind: "user", text: "use tabs" });
});

test("steering is fixed on an engine, and on a server that cannot change it", async () => {
  const engine = { type: "external", driverId: "claude", instanceId: "claude-work" };
  for (const [more, capabilities] of [
    [{ engine }, ["steer-edit.v1"]],
    [{}, []],
  ] as const) {
    const { one, chat, server, message, path } = await steered(more, [...capabilities]);
    await using _ = one;
    assert.equal(chat.state.changeable, false);
    await chat.remove(message.id);
    assert.equal(server.sent("DELETE", path).length, 0);
    assert.equal(chat.state.rows.length, 1);
  }
});

test("a chat says what answers in it, by name", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  const engine = { type: "external", driverId: "claude", instanceId: "claude-work" };
  const says = () => [chat.state.chat?.engine, chat.state.chat?.model, chat.state.chat?.effort];
  server.capabilities = ["engines.v1"];
  server.chat(CHAT, [item({ type: "tool_call", call_id: "c1", name: "delegate_harness", arguments: { engine: "codex", description: "Check" } })], turn("running"), { engine, model: "opus-5" });
  let answer = () => {};
  const asked = new Promise<void>((resolve) => (answer = resolve));
  server.routes.set("GET /v1/engines", () =>
    asked.then(() => [
      { id: "claude-work", name: "Claude Code", models: [{ id: "opus-5", name: "Opus 5" }] },
      { id: "codex", name: "Codex" },
    ]),
  );
  server.routes.set("GET /v1/providers", [{ id: "acme", name: "Acme", models: [{ id: "acme/large-4", displayName: "Large 4" }] }]);
  await chat.open(false);
  await listening(one);
  assert.deepEqual(says(), [undefined, undefined, undefined], "the chat is there before the names, and shows no ids meanwhile");
  answer();
  await until(() => chat.state.chat?.engine);
  assert.deepEqual(says(), ["Claude Code", "Opus 5", undefined]);
  assert.equal(chat.state.rows[0]?.kind === "tool" && chat.state.rows[0].target, "Codex · Check");
  const thread = { id: CHAT, title: "Chat", provider: "acme", model: "default" };
  // The engine picks the model itself.
  server.emit("thread.updated", CHAT, { ...thread, engine });
  await until(() => chat.state.chat?.title === "Chat" && !chat.state.chat.model);
  assert.equal(chat.state.chat?.engine, "Claude Code");
  server.emit("thread.updated", CHAT, { ...thread, model: "acme/large-4", ultracode: true });
  await until(() => chat.state.chat?.model);
  assert.deepEqual(says(), [undefined, "Large 4", "Ultracode"]);
  // Of one that no list has, the id is all there is.
  server.emit("thread.updated", CHAT, { ...thread, model: "acme/new-5" });
  await until(() => chat.state.chat?.model === "acme/new-5");
});

test("work in the background outlives its turn, and is told when it ends", async () => {
  await using one = await lab(CHAT);
  const { chat, server, posted } = one;
  server.chat(CHAT, [], turn("running"));
  await chat.open(false);
  await listening(one);
  const state = (state: string) => item({ type: "task_state", call_id: "c1", child_thread_id: "child", child_turn_id: "child-turn", state });
  server.emit("item.created", CHAT, item({ type: "tool_call", call_id: "c1", name: "delegate_harness", arguments: { engine: "codex", description: "Check", background: true } }));
  server.emit("item.created", CHAT, state("background"));
  server.emit("item.created", CHAT, item({ type: "tool_result", call_id: "c1", name: "delegate_harness", output: "It works on.", is_error: false, metadata: { state: "running", background: true, engineName: "Codex" } }));
  server.emit("turn.finished", CHAT, turn("completed"));
  await until(() => posted.some((message) => message.type === "update" && message.change.running === false));
  const row = () => chat.state.rows[0] as { state: string; background?: boolean };
  assert.deepEqual([row().state, row().background], ["running", true]);
  server.emit("item.created", CHAT, state("done"));
  await until(() => row().state === "done");
  const last = posted.findLast((message) => message.type === "row");
  assert.equal(last?.row.kind === "tool" && last.row.state, "done");
});

test("a change to an earlier answer leaves the one being written", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  const answer = item({ type: "assistant_message", text: "First." });
  server.chat(CHAT, [answer], turn("running"));
  await chat.open(false);
  await listening(one);
  server.emit("turn.text_delta", CHAT, { delta: "Second" });
  server.emit("item.updated", CHAT, { ...answer, data: { ...answer.data, text: "First!" } });
  await until(() => (chat.state.rows[0] as { text: string }).text === "First!");
  assert.equal(chat.state.text, "Second");
});

test("a message sent while the agent works steers it, also when another client was first", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  server.chat(CHAT);
  server.routes.set(`POST /v1/threads/${CHAT}/turns`, () => [409, { error: { code: "conflict", message: "a turn is active" } }]);
  server.routes.set(`POST /v1/threads/${CHAT}/input`, { queued: true });
  await chat.open(false);
  await listening(one);
  await chat.send("one", false);
  server.emit("turn.started", CHAT, turn("running"));
  await until(() => chat.state.running);
  await chat.send("two", false);
  const [tried] = server.sent("POST", `/v1/threads/${CHAT}/turns`);
  const steered = server.sent("POST", `/v1/threads/${CHAT}/input`);
  assert.deepEqual(steered.map(({ body }) => [body.text, body.delivery]), [["one", "steer"], ["two", "steer"]]);
  assert.equal(steered[0]!.body.requestId, tried!.body.requestId, "one message has one id");
  server.routes.set("POST /v1/turns/turn-1/interrupt", turn("interrupted"));
  await chat.stop();
  assert.equal(server.sent("POST", "/v1/turns/turn-1/interrupt").length, 1);
});

test("a message that did not go is kept with what was attached", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  server.chat(CHAT);
  server.routes.set(`POST /v1/threads/${CHAT}/turns`, () => [500, { error: { code: "x", message: "no model is set up" } }]);
  await chat.open(false);
  chat.attach({ id: "1", label: "a", text: "a" });
  await assert.rejects(chat.send("Why?"), /no model is set up/);
  assert.equal(chat.state.attachments.length, 1);
  assert.ok(!one.posted.some((message) => message.type === "sent"));
});

test("approvals of the chat and its agents are shown and answered with what was offered", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  server.chat(CHAT, [], turn("running"));
  const pending = (permissionId: string, threadId: string, extra = {}) => ({
    permissionId,
    threadId,
    rootThreadId: threadId,
    operation: "bash:git push",
    permission: "bash",
    detail: { command: "git push" },
    createdAt: "2026-12-31T00:00:00Z",
    ...extra,
  });
  server.routes.set("GET /v1/permissions", [pending("p1", CHAT), pending("p2", "another-chat")]);
  server.routes.set("POST /v1/permissions/p1", [204, undefined]);
  server.routes.set("POST /v1/permissions/p3", [204, undefined]);
  await chat.open(false);
  await listening(one);
  assert.deepEqual(chat.state.approvals.map(({ id, title, subject }) => [id, title, subject]), [["p1", "Run a command", "git push"]]);

  await chat.approve("p1", "always_repository");
  await chat.approve("p2", "once");
  assert.equal(server.requests.filter(({ method, path }) => method === "POST" && path.startsWith("/v1/permissions")).length, 0, "only an offered choice of a shown approval is sent");
  await chat.approve("p1", "once");
  assert.deepEqual(server.sent("POST", "/v1/permissions/p1")[0]!.body, { decision: "once" });

  server.emit("permission.requested", "child", pending("p3", "child", { options: [{ id: "yes-1", kind: "allow_once", label: "Yes" }, { id: "no-1", kind: "reject_once", label: "No" }] }), { rootThreadId: CHAT });
  await until(() => chat.state.approvals.length === 1);
  await chat.approve("p3", "option:no-1");
  assert.deepEqual(server.sent("POST", "/v1/permissions/p3")[0]!.body, { decision: "reject", optionId: "no-1" });

  server.emit("permission.requested", CHAT, pending("p4", CHAT));
  await until(() => chat.state.approvals.length === 1);
  server.emit("permission.resolved", CHAT, { permissionId: "p4", allowed: true });
  await until(() => chat.state.approvals.length === 0, "an answer from elsewhere");

  server.emit("permission.requested", CHAT, pending("p5", CHAT));
  await until(() => chat.state.approvals.length === 1);
  await chat.approve("p5", "once");
  assert.equal(chat.state.approvals.length, 0, "one that is gone is not left on screen");
});

test("a question is asked and answered", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  server.chat(CHAT, [], turn("running"));
  server.routes.set("POST /v1/questions/q1", [204, undefined]);
  await chat.open(false);
  await listening(one);
  server.emit("question.requested", CHAT, { questionId: "q1", prompt: "Which?", choices: ["A", "B"], multiple: false, custom: false });
  await until(() => chat.state.questions.length === 1);
  assert.deepEqual(chat.state.questions[0], { id: "q1", prompt: "Which?", choices: ["A", "B"], multiple: false, custom: false });
  await chat.answer("q1", "B");
  assert.deepEqual(server.sent("POST", "/v1/questions/q1")[0]!.body, { answer: "B" });
  assert.equal(chat.state.questions.length, 0);
});

test("missed events are made up for by reading the chat again", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  server.chat(CHAT);
  await chat.open(false);
  await listening(one);
  server.chat(CHAT, [item({ type: "user_message", text: "from elsewhere" })]);
  server.resync();
  await until(() => chat.state.rows.length === 1);
  await listening(one);
  server.emit("item.created", CHAT, item({ type: "assistant_message", text: "after" }));
  await until(() => chat.state.rows.length === 2);
});

test("a server that went away is found again when it is back, and not started by itself", async () => {
  await using one = await lab(CHAT);
  const { chat, server } = one;
  server.chat(CHAT);
  await chat.open(false);
  await listening(one);
  one.found = false;
  await server.stop();
  await until(() => chat.connection.state === "disconnected");
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(one.starts, 0);
  await using back = await new FakeServer("/project").start();
  back.chat(CHAT, [item({ type: "user_message", text: "still here" })]);
  Object.defineProperty(server, "url", { get: () => back.url });
  one.found = true;
  await until(() => chat.connection.state === "connected" && chat.state.rows.length === 1);
});

test("a chat that was deleted leaves an empty page", async () => {
  await using one = await lab("deleted");
  await one.chat.open(false);
  assert.equal(one.chat.id, undefined);
  assert.equal(one.remembered.chat, undefined);
  one.server.routes.set("GET /v1/threads", [{ id: "a", title: "A" }, { id: "b", parentId: "a", isSubagent: true }, { id: "c", archived: true }]);
  assert.deepEqual((await one.chat.chats()).map((thread) => thread.id), ["a"]);
});

test("a forked chat is listed beside the one it came from, and a subagent's thread is not", async () => {
  await using one = await lab();
  one.server.routes.set("GET /v1/threads", [
    { id: "root", isSubagent: false },
    { id: "fork", parentId: "root", isSubagent: false },
    { id: "older-fork", parentId: "root" },
    { id: "subagent", parentId: "root", isSubagent: true },
    { id: "archived-fork", parentId: "root", isSubagent: false, archived: true },
  ]);
  assert.deepEqual((await one.chat.chats()).map((thread) => thread.id), ["root", "fork", "older-fork"]);
});

test("calls that come together start one server", async () => {
  await using one = await lab();
  one.found = false;
  await Promise.all([one.chat.open(false), one.chat.open(true), one.chat.open(true)]);
  assert.equal(one.starts, 1);
});
