import test from "node:test";
import assert from "node:assert/strict";
import type { DiffLine } from "../src/renderer/diff";
import {
  CONTEXT_ROWS,
  anchorKey,
  answerNote,
  hunkAround,
  rangeTo,
  readAnchor,
  reviewHistory,
  reviewQuestion,
  targetName,
  type ReviewTurn,
} from "../src/renderer/review-qa";

const rows: DiffLine[] = [
  { kind: "hunk", text: "@@ -1,4 +1,5 @@" },
  { kind: "context", text: "import { port } from './port';", old: 1, line: 1 },
  { kind: "remove", text: "listen(80);", old: 2 },
  { kind: "add", text: "listen(port);", line: 2 },
  { kind: "add", text: "report(port);", line: 3 },
  { kind: "context", text: "done();", old: 3, line: 4 },
  { kind: "hunk", text: "@@ -40,1 +41,2 @@" },
  { kind: "context", text: "// tail", old: 40, line: 41 },
  { kind: "add", text: "close();", line: 42 },
];
const at = (line: number, from = line, side: "original" | "updated" = "updated") => ({
  file: "src/app.ts",
  side,
  line,
  from,
});

test("a card's key names its line and side, and reads back", () => {
  const key = anchorKey(at(3));
  assert.equal(key, '["src/app.ts","updated",3]');
  assert.deepEqual(readAnchor(key), { file: "src/app.ts", side: "updated", line: 3 });
  assert.equal(readAnchor(""), undefined);
  assert.equal(targetName(at(3)), "src/app.ts:3");
  assert.equal(targetName(at(4, 2)), "src/app.ts:2-4");
});

test("a line's hunk stops at the next header, and a line the diff lacks has none", () => {
  assert.deepEqual(hunkAround(rows, "updated", 3), rows.slice(0, 6));
  assert.deepEqual(hunkAround(rows, "original", 40), rows.slice(6));
  assert.deepEqual(hunkAround(rows, "original", 2)[2], rows[2]);
  assert.deepEqual(hunkAround(rows, "updated", 20), []);
});

test("Shift picks the lines between two of one hunk and side, and no others", () => {
  assert.deepEqual(rangeTo(rows, at(2), at(4)), at(4, 2));
  // Upwards the card stays under the last line; inside the range, it gets shorter.
  assert.deepEqual(rangeTo(rows, at(4), at(2)), at(4, 2));
  assert.deepEqual(rangeTo(rows, at(4, 1), at(3)), at(3, 1));
  // Another hunk, side or file starts afresh, as does no open card.
  assert.deepEqual(rangeTo(rows, at(2), at(42)), at(42));
  assert.deepEqual(rangeTo(rows, at(2, 2, "original"), at(3)), at(3));
  assert.deepEqual(rangeTo(rows, { ...at(2), file: "other.ts" }, at(3)), at(3));
  assert.deepEqual(rangeTo(rows, undefined, at(3)), at(3));
});

test("a question carries the file, the lines, what they read and their hunk", () => {
  const sent = reviewQuestion(at(3, 2), rows, "Why report it?");
  assert.match(sent, /lines 2 to 3 of "src\/app\.ts", numbered as in the file after the change/);
  assert.match(sent, /Asked about:\n```diff\n\+listen\(port\);\n\+report\(port\);\n```/);
  assert.match(sent, /The hunk it is in, @@ -1,4 \+1,5 @@:\n```diff\n import[^]*-listen\(80\);\n\+listen/);
  assert.doesNotMatch(sent, /close\(\)/, "another hunk stays out");
  assert.ok(sent.endsWith("Question: Why report it?"));

  const removed = reviewQuestion(at(2, 2, "original"), rows, "Why drop it?");
  assert.match(removed, /line 2 of "src\/app\.ts", numbered as in the file before the change/);
  assert.match(removed, /Asked about:\n```diff\n-listen\(80\);\n```/);

  // A line the diff no longer has is still named; there is nothing to quote.
  const gone = reviewQuestion(at(20), rows, "And this?");
  assert.match(gone, /line 20 of/);
  assert.doesNotMatch(gone, /```/);
});

test("a long hunk is sent around the lines asked about, and says it is a part", () => {
  const long: DiffLine[] = [
    { kind: "hunk", text: "@@ -0,0 +1,900 @@" },
    ...Array.from({ length: 900 }, (_, index) => ({ kind: "add" as const, text: `row ${index + 1};`, line: index + 1 })),
  ];
  const sent = reviewQuestion(at(500), long, "What is this?");
  assert.match(sent, /only the part nearest to it/);
  assert.match(sent, new RegExp(`\\+row ${500 - CONTEXT_ROWS};`));
  assert.match(sent, new RegExp(`\\+row ${500 + CONTEXT_ROWS};`));
  assert.doesNotMatch(sent, new RegExp(`\\+row ${501 + CONTEXT_ROWS};`));

  // Very long lines give way from the far ends; the one asked about stays.
  const wide = long.map((row) => (row.kind === "add" ? { ...row, text: row.text + "x".repeat(2_000) } : row));
  const cut = reviewQuestion(at(500), wide, "What is this?");
  assert.ok(cut.length < 32_000, String(cut.length));
  assert.match(cut, /\+row 500;x/);
});

test("code with fences of its own cannot end the quoted diff early", () => {
  const sent = reviewQuestion(
    at(1),
    [
      { kind: "hunk", text: "@@ -0,0 +1,1 @@" },
      { kind: "add", text: "````md", line: 1 },
    ],
    "Why four?",
  );
  assert.match(sent, /`{5}diff\n\+````md\n`{5}/);
});

test("a follow-up sends what the model read before, finished answers only", () => {
  const turn = (question: string, state: ReviewTurn["state"], answer = "Because."): ReviewTurn => ({
    question,
    sent: `lines and hunk\n${question}`,
    answer,
    state,
  });
  assert.deepEqual(reviewHistory([turn("Why?", "done"), turn("How?", "stopped", "Half"), turn("When?", "error", "")]), [
    { question: "lines and hunk\nWhy?", answer: "Because." },
  ]);
  assert.deepEqual(reviewHistory([]), []);
});

test("an answer goes into the message quoted, under what it was about", () => {
  assert.equal(
    answerNote(at(4, 2), { question: "Why?", answer: "Two reasons:\n\n1. It listens.\n" }),
    "Asked about src/app.ts:2-4 (updated): Why?\n\n> Two reasons:\n>\n> 1. It listens.",
  );
});
