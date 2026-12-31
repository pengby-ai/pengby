import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compose,
  countProblems,
  editorText,
  fenced,
  problemsText,
  reference,
  selectedLines,
  selectionAttachment,
  type Problem,
} from "../src/context.ts";

test("a reference names a file and its lines", () => {
  assert.equal(reference("src/file.ts", 10, 42), "src/file.ts#L10-L42");
  assert.equal(reference("src/file.ts", 42, 10), "src/file.ts#L10-L42");
  assert.equal(reference("src/file.ts", 7), "src/file.ts#L7");
});

test("a selection of whole lines does not take the line its end rests on", () => {
  assert.deepEqual(selectedLines({ line: 9 }, { line: 42, character: 0 }), [10, 42]);
  assert.deepEqual(selectedLines({ line: 9 }, { line: 41, character: 3 }), [10, 42]);
  assert.deepEqual(selectedLines({ line: 9 }, { line: 9, character: 0 }), [10, 10]);
});

test("selected code goes with its place and language", () => {
  const attachment = selectionAttachment({ path: "src/a.ts", startLine: 1, endLine: 2, language: "typescript", text: "let a;\nlet b;\n" });
  assert.equal(attachment.label, "src/a.ts#L1-L2");
  assert.equal(attachment.text, "src/a.ts#L1-L2\n```typescript\nlet a;\nlet b;\n```");
});

test("no fence inside the code closes the one around it", () => {
  assert.equal(fenced("```js\nx\n```", "markdown"), "````markdown\n```js\nx\n```\n````");
  assert.equal(fenced("x", "a`\nb"), "```ab\nx\n```");
});

test("a very long selection is cut and says so", () => {
  const { text } = selectionAttachment({ path: "a", startLine: 1, endLine: 1, language: "", text: "x".repeat(150_000) });
  assert.ok(text.length < 101_000);
  assert.match(text, /50000 more characters left out/);
});

const problem = (severity: Problem["severity"], line: number, message: string, extra: Partial<Problem> = {}): Problem => ({
  severity,
  line,
  column: 3,
  message,
  ...extra,
});

test("problems are listed errors first, one line each", () => {
  const problems = [
    problem("warning", 2, "Unused", { source: "eslint", code: "no-unused-vars" }),
    problem("error", 9, "Type 'x'\n  is not assignable", { source: "ts", code: "2322" }),
    problem("error", 4, "Missing"),
  ];
  assert.equal(
    problemsText("src/a.ts", problems),
    [
      "Problems the editor reports in src/a.ts:",
      "- error src/a.ts:4:3: Missing",
      "- error src/a.ts:9:3: Type 'x' is not assignable (ts 2322)",
      "- warning src/a.ts:2:3: Unused (eslint no-unused-vars)",
    ].join("\n"),
  );
  assert.equal(countProblems(problems), "2 errors, 1 warning");
  assert.equal(problemsText("src/a.ts", []), undefined);
});

test("a file full of problems is cut to the worst", () => {
  const problems = [...Array(80).keys()].map((line) => problem(line === 79 ? "error" : "warning", line + 1, "x"));
  const lines = problemsText("a", problems)!.split("\n");
  assert.equal(lines.length, 52);
  assert.match(lines[1]!, /^- error a:80/);
  assert.equal(lines.at(-1), "- … and 30 more");
});

test("a message carries what is attached and what the editor shows", () => {
  const attachment = { id: "1", label: "a", text: "a#L1\n```\nx\n```" };
  assert.equal(compose(" Why? ", [attachment], editorText({ path: "b.ts", lines: [3, 5] })), "Why?\n\na#L1\n```\nx\n```\n\nOpen in the editor: b.ts, with b.ts#L3-L5 selected.");
  assert.equal(compose("Why?", []), "Why?");
});
