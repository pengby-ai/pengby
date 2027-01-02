import assert from "node:assert/strict";
import { test } from "node:test";
import { changeFromWire, fromView, toWire } from "../src/protocol.ts";
import { approval, proposed, Rows, target } from "../src/rows.ts";
import { blocks, inline, place } from "../src/webview/markdown.ts";
import type { Item, PendingPermissionInfo } from "../../typescript/src/types.js";

test("the view can say only what the extension listens for", () => {
  assert.ok(fromView({ type: "send", text: "x", editor: true }));
  for (const wrong of [
    null,
    "send",
    { type: "send", text: 1, editor: true },
    { type: "approve", id: "p" },
    { type: "open", path: "a", line: "1" },
    { type: "link", url: "command:workbench.action.terminal.new" },
    { type: "link", url: "file:///etc/passwd" },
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
