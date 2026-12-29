import { test } from "node:test";
import assert from "node:assert/strict";
import type { PermissionOptionInfo } from "@haarness/sdk";
import {
  approvalAnswers,
  engineChanges,
  engineReason,
  engineSubject,
  fitsButton,
  optionReply,
  plainLabel,
} from "../src/renderer/engine-approval";

const option = (id: string, kind: PermissionOptionInfo["kind"]): PermissionOptionInfo => ({ id, label: id, kind });

test("an engine's answers find their places by what they do, not by their order or words", () => {
  const answers = approvalAnswers([
    option("no-never", "reject_always"),
    option("always", "allow_always"),
    option("no", "reject_once"),
    option("edit-first", "other"),
    option("yes", "allow_once"),
  ]);
  assert.equal(answers.allow?.id, "yes");
  assert.equal(answers.decline?.id, "no");
  assert.deepEqual(answers.more.map((item) => item.id), ["no-never", "always", "edit-first"]);
  // With no answer for this request alone, the lasting one takes its place.
  const lasting = approvalAnswers([option("always", "allow_always"), option("never", "reject_always")]);
  assert.deepEqual([lasting.allow?.id, lasting.decline?.id, lasting.more.length], ["always", "never", 0]);
  assert.equal(approvalAnswers([option("other", "other")]).allow, undefined);
});

test("a reply names the answer picked, and says yes or no as it does", () => {
  assert.deepEqual(optionReply(option("a", "allow_once")), { decision: "once", optionId: "a" });
  assert.deepEqual(optionReply(option("b", "allow_always")), { decision: "always", optionId: "b" });
  assert.deepEqual(optionReply(option("c", "reject_once")), { decision: "reject", optionId: "c" });
  assert.deepEqual(optionReply(option("d", "reject_always")), { decision: "reject", optionId: "d" });
  assert.deepEqual(optionReply(option("e", "other")), { decision: "once", optionId: "e" });
});

test("a label hides nothing", () => {
  assert.equal(plainLabel("Allow\u202e ecno"), "Allow[U+202E RLO] ecno");
  // One too long for its button goes where all of it can be read.
  assert.equal(fitsButton("Allow for this session"), true);
  assert.equal(fitsButton("Allow Bash(npm run build:*) for this session"), false);
});

test("a card names the command, every file or the address, else the engine's words and input", () => {
  assert.equal(engineSubject({ command: "cargo test", path: "/p", description: "Run" }), "cargo test");
  assert.equal(engineSubject({ path: "/a", paths: ["/a", "/b"] }), "/a\n/b");
  assert.equal(engineSubject({ url: "https://example.com" }), "https://example.com");
  assert.equal(
    engineSubject({ description: "Look up a ticket", tool: "tickets", input: { id: 7, note: "urgent" } }),
    "Look up a ticket\nid: 7\nnote: urgent",
  );
  assert.equal(engineSubject(null), "");
});

test("the engine's reason shows once, and not when it is said elsewhere on the card", () => {
  assert.equal(engineReason({ command: "ls", reason: "Outside the sandbox" }), "Outside the sandbox");
  assert.equal(engineReason({ command: "ls", reason: "Outside" }, "It asks even in Yolo: Outside"), undefined);
  assert.equal(engineReason({ command: "ls", reason: " ls " }), undefined);
  assert.equal(engineReason({ command: "ls" }), undefined);
});

test("a proposed change shows as a patch, or as its text before and after", () => {
  assert.deepEqual(
    engineChanges({
      diffs: [
        { file: "a.ts", status: "modified", patch: "@@ -1 +1 @@\n-a\n+b" },
        { file: "b.ts", status: "added", after: "new" },
        { file: "c.png", status: "modified", binary: true },
      ],
    }),
    [
      { path: "a.ts", patch: "@@ -1 +1 @@\n-a\n+b" },
      { path: "b.ts", before: "", after: "new" },
    ],
  );
  assert.deepEqual(engineChanges({ command: "ls" }), []);
});
