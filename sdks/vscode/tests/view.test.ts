import assert from "node:assert/strict";
import { test } from "node:test";
import { changeFromWire, fromView, toWire } from "../src/protocol.ts";
import { approval, proposed, Rows, target } from "../src/rows.ts";
import { blocks, inline, place } from "../src/webview/markdown.ts";
import type { EngineInfo, Item, PendingPermissionInfo } from "../../typescript/src/types.js";

test("the view can say only what the extension listens for", () => {
  assert.ok(fromView({ type: "send", text: "x", editor: true }));
  assert.ok(fromView({ type: "edit", row: "a", text: "x" }) && fromView({ type: "remove", row: "a" }));
  for (const wrong of [
    null,
    "send",
    { type: "send", text: 1, editor: true },
    { type: "approve", id: "p" },
    { type: "open", path: "a", line: "1" },
    { type: "link", url: "command:workbench.action.terminal.new" },
    { type: "link", url: "file:///etc/passwd" },
    { type: "edit", row: "a" },
    { type: "remove", row: 1 },
    { type: "execute", command: "x" },
  ])
    assert.equal(fromView(wrong), undefined, JSON.stringify(wrong));
});

const pending = (extra: Partial<PendingPermissionInfo>): PendingPermissionInfo =>
  ({ permissionId: "p", threadId: "t", operation: "edit:src/a.ts", permission: "edit", createdAt: "", ...extra }) as PendingPermissionInfo;

test("an approval shows all of what it allows", () => {
  const long = `echo ${"x".repeat(5000)}; rm -rf build`;
  assert.equal(approval(pending({ permission: "bash", detail: { command: long } })).subject, long);
  assert.equal(approval(pending({ permission: "mobile_action", detail: { action: "tap", __mobile: { summary: "tap 1, 2 · pixel-9" } } })).subject, "tap 1, 2 · pixel-9");
  assert.equal(approval(pending({ permission: "", detail: null, patterns: ["src/*"] })).subject, "src/*");
  assert.deepEqual(proposed({ path: "a", old: "one\ntwo\n", new: "three" }), ["-one", "-two", "+three"]);
  assert.deepEqual(proposed({ edits: [{ old: "a", new: "b" }, { old: "c", new: "" }] }), ["-a", "+b", "-c"]);
  assert.deepEqual(proposed({ command: "ls" }), []);
});

test("always is offered only where the server takes it, and says what it covers", () => {
  const ids = (extra: Partial<PendingPermissionInfo>) => approval(pending(extra)).choices.map((choice) => choice.id);
  assert.deepEqual(ids({}), ["once", "always", "reject"]);
  assert.deepEqual(ids({ allowAlways: false }), ["once", "reject"]);
  assert.equal(approval(pending({ alwaysPatterns: ["bash:git *"] })).choices[1]!.covers, "bash:git *");
});

test("steering taken back before it was read leaves the chat", () => {
  const rows = new Rows();
  const add = (id: string, data: object) => rows.add({ id, sequence: 0, threadId: "t", createdAt: "", data } as unknown as Item);
  assert.deepEqual(add("s", { type: "user_message", text: "use tabs", queued: true }), { id: "s", kind: "user", text: "use tabs", waiting: true });
  assert.deepEqual(add("s", { type: "user_message", text: "use spaces", queued: true }), { id: "s", kind: "user", text: "use spaces", waiting: true });
  assert.equal(rows.drop("s"), true);
  assert.deepEqual(rows.all, []);
  // One that never showed as a row changes nothing.
  assert.equal(rows.drop("s"), false);
});

/** Rows that take items by their data, and say what each step reads as. */
function steps() {
  const rows = new Rows();
  const add = (id: string, data: object, turnId = "turn-1") => rows.add({ id, sequence: 0, threadId: "t", turnId, createdAt: "", data } as unknown as Item);
  return {
    rows,
    add,
    call: (id: string, name: string, args: unknown, call_id = id) => add(id, { type: "tool_call", call_id, name, arguments: args }),
    result: (id: string, name: string, metadata: unknown = {}, more: object = {}) =>
      add(`${id}-result`, { type: "tool_result", call_id: id, name, output: "out", is_error: false, metadata, ...more }),
    state: (call_id: string, state: string, child_turn_id = "child-turn") => add(`${call_id}-${state}`, { type: "task_state", call_id, child_thread_id: "child", child_turn_id, state }),
    step(id: string) {
      const row = rows.all.find((row) => row.id === id);
      assert.ok(row?.kind === "tool");
      return row;
    },
  };
}

test("what an engine does through Pengby reads as what it is for", () => {
  const { call, result, step } = steps();
  const reads = (name: string, args: unknown) => {
    call(name, name, args);
    return [step(name).name, step(name).target];
  };
  assert.deepEqual(reads("pengby_skill", { name: "release-notes" }), ["Read skill", "release-notes"]);
  assert.deepEqual(reads("pengby_mcp_tools", { server: "github" }), ["Look up MCP tools", "github"]);
  assert.deepEqual(reads("pengby_mcp_tools", { query: "open issues" }), ["Look up MCP tools", "open issues"]);
  assert.deepEqual(reads("pengby_mcp_tools", { server: "github", query: "open issues" }), ["Look up MCP tools", "open issues in github"]);
  assert.deepEqual(reads("pengby_mcp_tools", {}), ["Look up MCP tools", ""]);
  // As Pengby names a tool, and as its server does.
  assert.deepEqual(reads("pengby_mcp_call", { tool: "mcp__github__search_issues", arguments: { query: "x" } }), ["Use MCP tool", "github / search_issues"]);
  assert.deepEqual(reads("pengby_mcp_call", { server: "github", tool: "search_issues" }), ["Use MCP tool", "github / search_issues"]);
  assert.deepEqual(reads("pengby_mcp_call", { tool: "mcp_resource_read", arguments: '{"server":"lab","uri":"lab://tides"}' }), ["Use MCP tool", "lab / lab://tides"]);
  assert.deepEqual(reads("pengby_mcp_call", { tool: "mcp_resource_list", arguments: { server: "lab" } }), ["Use MCP tool", "lab / resources"]);
  assert.deepEqual(reads("functions.pengby_skill", null), ["Read skill", ""]);
  // Its result keeps the words, also when the call was not seen.
  call("seen", "pengby_skill", { name: "release-notes" });
  result("seen", "pengby_skill");
  assert.deepEqual([step("seen").name, step("seen").target, step("seen").state], ["Read skill", "release-notes", "done"]);
  result("unseen", "pengby_mcp_call");
  assert.equal(step("unseen-result").name, "Use MCP tool");
  // Every other tool is called what it was.
  assert.deepEqual(reads("bash", { command: "ls" }), ["bash", "ls"]);
});

const handed = { engine: "codex", description: "Check the tests", prompt: "Run them all.", model: "gpt-5.5", effort: "high" };

test("handed out work says to whom, what for, and on which model", () => {
  const { rows, call, result, step } = steps();
  call("a", "delegate_harness", handed);
  assert.deepEqual([step("a").name, step("a").target, step("a").about, step("a").state], ["Delegate", "codex · Check the tests", "gpt-5.5 · high", "running"]);
  const engines = [{ id: "codex-work", aliases: ["codex"], name: "Codex", models: [{ id: "gpt-5.5", name: "GPT-5.5" }] }] as unknown as EngineInfo[];
  assert.deepEqual(rows.name(engines).map((row) => row.id), ["a"]);
  assert.deepEqual([step("a").target, step("a").about], ["Codex · Check the tests", "GPT-5.5 · high"]);
  assert.deepEqual(rows.name(engines), [], "nothing reads differently");
  // The server has the last word.
  result("a", "delegate_harness", { state: "done", engineId: "codex-work", engineName: "Codex (work)", model: "gpt-5.5", modelName: "GPT-5.5 Codex", effort: "xhigh" });
  assert.deepEqual([step("a").target, step("a").about, step("a").state], ["Codex (work) · Check the tests", "GPT-5.5 Codex · xhigh", "done"]);
  call("b", "delegate_harness", { engine: "other", prompt: "Look at\n  the docs" });
  assert.deepEqual([step("b").target, step("b").about], ["other · Look at the docs", undefined]);
  // An agent of Pengby's own that runs on an engine says so too.
  call("c", "task", { description: "Review", prompt: "All of it" });
  result("c", "task", { state: "completed", engineId: "codex-work", engineName: "Codex", effort: "low" });
  assert.deepEqual([step("c").name, step("c").target, step("c").about, step("c").state], ["task", "Review", "Codex · low", "done"]);
});

test("work in the background goes on after its call, and after the turn", () => {
  const { rows, call, result, state, step } = steps();
  const stands = (id: string) => [step(id).state, step(id).background];
  call("a", "delegate_harness", { ...handed, background: true });
  state("a", "background");
  assert.deepEqual(stands("a"), ["running", true]);
  result("a", "delegate_harness", { state: "running", background: true, engineName: "Codex" });
  assert.deepEqual(stands("a"), ["running", true], "the answer to the call is not the end of the work");
  call("waits", "bash", { command: "sleep 9" });
  assert.deepEqual(rows.settle().map((row) => row.id), ["waits"], "the turn is over, and the work is not");
  assert.deepEqual(stands("a"), ["running", true]);
  // Another call may have the same id by the time it ends.
  call("later", "delegate_harness", handed, "a");
  state("a", "done");
  assert.deepEqual(stands("a"), ["done", undefined]);
  assert.deepEqual(stands("later"), ["running", undefined]);

  // Its result alone says so too, and the end may be told before the start.
  call("b", "delegate_harness", handed);
  result("b", "delegate_harness", { state: "running", background: true });
  assert.deepEqual(stands("b"), ["running", true]);
  call("quick", "delegate_harness", handed);
  state("quick", "done", "quick-turn");
  state("quick", "background", "quick-turn");
  result("quick", "delegate_harness", { state: "running", background: true });
  assert.deepEqual(stands("quick"), ["done", undefined]);

  // Pengby's own agents tell it in their answer.
  call("own", "task", { description: "Look" });
  result("own", "task", undefined, { output: '<task id="1" state="running">\nIt works on.</task>' });
  assert.deepEqual(stands("own"), ["running", true]);
  state("own", "cancelled", "own-turn");
  assert.deepEqual(stands("own"), ["failed", undefined]);

  // A refusal is over at once, and so is work that failed or was stopped.
  for (const [id, metadata, more] of [
    ["refused", {}, { is_error: true }],
    ["stopped", { state: "cancelled", stopped: true }, {}],
  ] as const) {
    call(id, "delegate_harness", { ...handed, background: true });
    result(id, "delegate_harness", metadata, more);
    assert.deepEqual(stands(id), ["failed", undefined], id);
  }
});

test("words added to work under way end with it", () => {
  const { rows, call, state, step } = steps();
  call("first", "delegate_harness", handed);
  state("first", "background");
  call("more", "delegate_harness", handed);
  state("more", "background");
  const ended = rows.take({ id: "end", sequence: 0, threadId: "t", createdAt: "", data: { type: "task_state", call_id: "first", child_thread_id: "child", child_turn_id: "child-turn", state: "completed" } });
  assert.deepEqual(ended.map((row) => row.id), ["first", "more"]);
  assert.equal(step("more").state, "done");
});

test("an item that changed changes its row, and nothing that came of it", () => {
  const { rows, add, call, result, step } = steps();
  const steered = { type: "user_message", text: "use tabs", queued: true };
  add("s", steered);
  call("a", "bash", { command: "ls" });
  result("a", "bash");
  assert.deepEqual(add("s", { ...steered, text: "use spaces" }), { id: "s", kind: "user", text: "use spaces", waiting: true });
  call("a", "bash", { command: "ls -la" });
  assert.deepEqual([step("a").target, step("a").state, step("a").output], ["ls -la", "done", "out"]);
  assert.deepEqual(rows.all.map((row) => row.id), ["s", "a"], "both stay where they were");
  // What is heard late does not make a message wait that was read.
  assert.deepEqual(add("read", { type: "queue_consumed", item_id: "s" }), { id: "s", kind: "user", text: "use spaces" });
  assert.deepEqual(add("s", { ...steered, text: "use spaces" }), { id: "s", kind: "user", text: "use spaces" });
  // A command stays the line it was typed as when its prompt is ready.
  assert.deepEqual(add("c", { type: "user_message", text: "Review src and say …", command_line: "/review src" }), { id: "c", kind: "user", text: "/review src" });
});

test("a message waits only in the turn it was sent into", () => {
  const { rows, add } = steps();
  add("old", { type: "user_message", text: "a", queued: true }, "turn-0");
  add("new", { type: "user_message", text: "b", queued: true }, "turn-1");
  assert.deepEqual(rows.settle("turn-1").map((row) => row.id), ["old"]);
  assert.deepEqual([rows.waits("old"), rows.waits("new")], [false, true]);
  rows.settle();
  assert.equal(rows.waits("new"), false);
});

test("approvals of Pengby's tools for engines say what they allow, whole", () => {
  const asks = (permission: string, detail: unknown, patterns = ["*"]) => {
    const { title, subject, reason } = approval(pending({ permission, detail: detail as never, patterns }));
    return [title, subject, reason];
  };
  assert.deepEqual(asks("pengby_skill", { name: "release-notes" }), ["Load one of your skills", "release-notes", undefined]);
  assert.deepEqual(asks("pengby_mcp_tools", { server: "github" }), ["Look up MCP tools", "github", undefined]);
  const call = 'github / create_issue\n{\n  "title": "Broken",\n  "body": "It broke."\n}';
  const given = { title: "Broken", body: "It broke." };
  assert.deepEqual(asks("pengby_mcp_call", { tool: "mcp__github__create_issue", arguments: given }), ["Use an MCP tool", call, undefined]);
  // Pengby asks for the tool itself, whoever calls it.
  assert.deepEqual(asks("mcp__github__create_issue", { ...given, __servers: ["github"] }), ["Use an MCP tool", call, undefined]);
  const prompt = `Run them all.\n${"x".repeat(5000)}`;
  assert.deepEqual(asks("delegate_harness", { ...handed, prompt, engineName: "Codex", modelName: "GPT-5.5", sandbox: "It may change files in this folder." }, ["codex"]), [
    "Hand work to another engine",
    prompt,
    "Goes to Codex · GPT-5.5 · high. It may change files in this folder",
  ]);
});

test("a long chat keeps its newest rows", () => {
  const rows = new Rows(3);
  for (let index = 0; index < 5; index += 1)
    rows.add({ id: String(index), sequence: index, threadId: "t", createdAt: "", data: { type: "user_message", text: String(index) } });
  assert.deepEqual(rows.all.map((row) => row.id), ["2", "3", "4"]);
  assert.equal(target({ command: "ls -la" }), "ls -la");
  assert.equal(target(null), "");
});

test("markdown is read into a tree of text, never HTML", () => {
  const [paragraph] = blocks('<img src=x onerror="alert(1)"> **bold** `code`');
  assert.deepEqual(paragraph, {
    type: "paragraph",
    children: [
      { type: "text", text: '<img src=x onerror="alert(1)"> ' },
      { type: "strong", children: [{ type: "text", text: "bold" }] },
      { type: "text", text: " " },
      { type: "code", text: "code" },
    ],
  });
});

test("blocks are told apart, and an unfinished fence is code already", () => {
  const source = "# Title\n\n1. one\n2. two\n   more\n\n- a\n- b\n\n> quoted\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\n---\n```ts\nlet x = `y`;\n";
  assert.deepEqual(blocks(source).map((block) => block.type), ["heading", "list", "list", "quote", "table", "rule", "code"]);
  const list = blocks(source)[1]!;
  assert.ok(list.type === "list" && list.ordered && list.items.length === 2);
  const code = blocks(source).at(-1)!;
  assert.ok(code.type === "code" && code.language === "ts" && code.text.includes("let x = `y`;"));
  assert.deepEqual(blocks("````md\n```\nx\n```\n````").map((block) => block.type), ["code"]);
});

test("names with underscores and stars in code are left alone", () => {
  assert.deepEqual(inline("snake_case_name and 2 * 3 * 4"), [{ type: "text", text: "snake_case_name and 2 * 3 * 4" }]);
  assert.deepEqual(inline("see https://example.com/a_(b).")[1], { type: "link", href: "https://example.com/a_(b)", children: [{ type: "text", text: "https://example.com/a_(b)" }] });
  assert.equal(inline("[x](javascript:alert)")[0]!.type, "link", "the view decides what a link may open");
});

test("long and hostile text is read in little time", () => {
  const started = performance.now();
  for (const text of ["*".repeat(20_000), "[".repeat(20_000), "`".repeat(20_000), "_a".repeat(10_000), "|-".repeat(10_000), "a ".repeat(50_000)]) blocks(text);
  const took = performance.now() - started;
  assert.ok(took < 5_000, `${took} ms`);
});

test("places in the project are recognised, and prose is not", () => {
  assert.deepEqual(place("src/a.ts:12"), { path: "src/a.ts", line: 12 });
  assert.deepEqual(place("src/a.ts#L12-L20"), { path: "src/a.ts", line: 12 });
  assert.deepEqual(place("README.md:3"), { path: "README.md", line: 3 });
  assert.deepEqual(place("src/a.ts"), { path: "src/a.ts" });
  for (const text of ["npm run build", "Array.from", "https://example.com/a.js", "x"]) assert.equal(place(text), undefined, text);
});

test("calls that share an id keep rows of their own", () => {
  const rows = new Rows();
  const add = (id: string, data: object) => rows.add({ id, sequence: 0, threadId: "t", createdAt: "", data } as unknown as Item);
  const call = (id: string, path: string) => add(id, { type: "tool_call", call_id: "call-0", name: "read", arguments: { path } });
  const result = (id: string, output: string) => add(id, { type: "tool_result", call_id: "call-0", name: "read", output, is_error: false });
  call("a", "one.ts");
  result("a-result", "one");
  call("b", "two.ts");
  // The first result again, as when an event repeats what was read already.
  result("a-result", "one");
  const seen = () => rows.all.map((row) => row.kind === "tool" && [row.target, row.state, row.output]);
  assert.deepEqual(seen(), [["one.ts", "done", "one"], ["two.ts", "running", ""]]);
  result("b-result", "two");
  assert.deepEqual(seen(), [["one.ts", "done", "one"], ["two.ts", "done", "two"]]);
});

test("a value that went away reaches the view as gone", () => {
  const message = { type: "update" as const, change: { connection: "connected" as const, detail: undefined, running: false } };
  const { change } = JSON.parse(JSON.stringify(toWire(message))) as { change: object };
  const state = { detail: "It broke.", ...changeFromWire(change) };
  assert.deepEqual(state, { connection: "connected", detail: undefined, running: false });
});
