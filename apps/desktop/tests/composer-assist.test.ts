import assert from "node:assert/strict";
import test from "node:test";
import type { Item } from "@haarness/sdk";
import { enhanceable, keepMentions, mentionsIn } from "../src/renderer/draft-enhance";
import { nextPrompt } from "../src/renderer/ghost-text";

test("a rewritten draft keeps every file and agent it named", () => {
  assert.deepEqual(mentionsIn('Ask @explore about (@src/a.ts), "@src/b.ts". Mail me@home.org'), ["@explore", "@src/a.ts", "@src/b.ts"]);
  assert.equal(keepMentions("fix @src/a.ts", "Fix the sort in @src/a.ts."), "Fix the sort in @src/a.ts.");
  assert.equal(keepMentions("ask @explore to fix @src/a.ts", " Fix the sort. "), "Fix the sort.\n\n@explore @src/a.ts");
  assert.equal(keepMentions("fix @src/a.ts", "Fix @src/a.tsx."), "Fix @src/a.tsx.\n\n@src/a.ts", "a longer name is another file");
});

test("only words are rewritten, not a command or a shell line", () => {
  for (const draft of ["sort ships", "修复登录"]) assert.ok(enhanceable(draft), draft);
  for (const draft of ["", "   ", "/review", " !ls", "123"]) assert.ok(!enhanceable(draft), draft);
});

let sequence = 0;
const item = (data: object, turnId: string | undefined = "turn") => ({ id: "i" + ++sequence, turnId, data }) as unknown as Item;
const asked = item({ type: "user_message", text: "Go" });
const said = (text: string) => item({ type: "assistant_message", text });
const used = (name: string, args: object, id = name, failed = false) => [
  item({ type: "tool_call", name, call_id: id, arguments: args }),
  item({ type: "tool_result", call_id: id, output: "", is_error: failed }),
];
const report = (...steps: string[]) => used("present", { kind: "report", title: "Done", summary: "All done.", next_steps: steps });

test("the report's first next step is offered", () => {
  assert.deepEqual(nextPrompt([asked, ...report("Add a  test", "Ship it"), said("Done.")]), { turn: "turn", text: "Add a test" });
  assert.equal(nextPrompt([asked, ...report(), said("Done.")]), undefined, "a report without one leaves the box alone");
  assert.equal(nextPrompt([asked, ...report("x".repeat(161))]), undefined, "a long one is read in the report");
});

test("after changes nothing has tested, the tests are offered", () => {
  const edit = used("edit", { path: "a.ts" });
  assert.deepEqual(nextPrompt([asked, ...edit, said("Changed it.")]), { turn: "turn", text: "Run the tests and fix what fails", hint: true });
  assert.equal(nextPrompt([asked, ...edit, ...used("bash", { command: "npm test" }), said("Passed.")]), undefined);
  assert.equal(nextPrompt([asked, ...edit, said("Shall I go on?")]), undefined, "a question wants its own answer");
  assert.equal(nextPrompt([asked, ...used("edit", { path: "a.ts" }, "e", true), said("Could not.")]), undefined);
});

test("nothing is offered for an earlier turn, after an error or before one began", () => {
  assert.equal(nextPrompt([]), undefined);
  assert.equal(nextPrompt([asked]), undefined);
  assert.equal(nextPrompt([asked, ...report("Add a test"), item({ type: "user_message", text: "Thanks" }), said("Any time.")]), undefined);
  assert.equal(nextPrompt([asked, ...report("Add a test"), item({ type: "error", message: "Lost" })]), undefined);
});
