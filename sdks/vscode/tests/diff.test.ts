import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { unified } from "../src/diff.ts";
import { changedFile } from "../src/rows.ts";

const text = (lines: (string | number)[]) => lines.map((line) => `${line}\n`).join("");
const numbers = (count: number) => Array.from({ length: count }, (_, index) => `line ${index + 1}`);

test("a change is shown with the lines around it", () => {
  const old = numbers(10);
  const now = old.with(4, "changed");
  assert.deepEqual(unified(text(old), text(now)), [
    "@@ -2,7 +2,7 @@",
    " line 2",
    " line 3",
    " line 4",
    "-line 5",
    "+changed",
    " line 6",
    " line 7",
    " line 8",
  ]);
  assert.deepEqual(unified("", "a\nb\n"), ["@@ -0,0 +1,2 @@", "+a", "+b"]);
  assert.deepEqual(unified("a\n", ""), ["@@ -1,1 +0,0 @@", "-a"]);
  assert.deepEqual(unified("same\n", "same\n"), []);
});

test("applying the lines to the old file gives the new one", (t) => {
  const folder = mkdtempSync(join(tmpdir(), "pengby-diff-"));
  t.after(() => rmSync(folder, { recursive: true }));
  // The same numbers on every run.
  let seed = 7;
  const random = (below: number) => (seed = (seed * 48271) % 2147483647) % below;
  for (let round = 0; round < 25; round += 1) {
    const old = Array.from({ length: 1 + random(40) }, () => `w${random(6)}`);
    const now = old.flatMap((line) => (random(5) ? [line] : random(2) ? [] : [`n${random(6)}`, line]));
    const file = join(folder, "file");
    writeFileSync(file, text(old));
    const lines = unified(text(old), text(now));
    if (lines.length) {
      writeFileSync(join(folder, "patch"), text(["--- a/file", "+++ b/file", ...lines]));
      execFileSync("git", ["apply", "--unidiff-zero", "patch"], { cwd: folder });
    }
    assert.equal(execFileSync("cat", [file], { encoding: "utf8" }), text(now), lines.join("\n"));
  }
});

test("a rewritten large file is shown whole, and quickly", () => {
  const started = Date.now();
  const lines = unified(text(numbers(5000)), text(numbers(5000).map((line) => `new ${line}`)));
  assert.equal(lines.length, 10_001);
  assert.ok(Date.now() - started < 1000);
});

test("a tool's change without a patch still shows its lines", () => {
  const change = { file: "a.ts", status: "modified" as const, additions: 1, deletions: 1 };
  assert.deepEqual(changedFile({ ...change, before: "a\n", after: "b\n" }).lines, ["@@ -1,1 +1,1 @@", "-a", "+b"]);
  assert.deepEqual(changedFile({ ...change, patch: "--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b\n" }).lines, ["@@ -1 +1 @@", "-a", "+b"]);
  assert.deepEqual(changedFile({ ...change, truncated: true }), { file: "a.ts", additions: 1, deletions: 1, lines: [], cut: true });
});
