import assert from "node:assert/strict";
import test from "node:test";
import { INLINE_BYTES, inlineText, mayHoldFiles, namesFor } from "../src/renderer/file-drop";
import { promptWithContext, readContext, sentParts } from "../src/renderer/prompt-context";

const drag = (types: string[], files = 0) => ({ types, files: { length: files } }) as unknown as DataTransfer;

test("a drag that names no types may bring files, one of text does not", () => {
  assert.ok(mayHoldFiles(drag(["Files"])));
  assert.ok(mayHoldFiles(drag([])));
  assert.ok(mayHoldFiles(drag(["text/uri-list"], 1)));
  assert.ok(!mayHoldFiles(drag(["text/plain"])));
  assert.ok(!mayHoldFiles(drag(["text/uri-list", "text/html"])));
});

test("a file without a path goes along as its text when it is text", async () => {
  assert.equal(await inlineText(new File(["Dear team,\n\tä€\u001b[0m"], "note.eml")), "Dear team,\n\tä€\u001b[0m");
  assert.equal(await inlineText(new File([new Uint8Array([0xff, 0xd8, 0xff])], "a.bin")), undefined);
  assert.equal(await inlineText(new File([new Uint8Array([80, 75, 3, 4, 0, 0])], "a.zip")), undefined);
  assert.equal(await inlineText(new File([""], "empty.txt")), undefined);
  assert.equal(await inlineText(new File(["x".repeat(INLINE_BYTES)], "just.txt")).then((text) => text?.length), INLINE_BYTES);
  assert.equal(await inlineText(new File(["x".repeat(INLINE_BYTES + 1)], "over.txt")), undefined);
  assert.equal(await inlineText({ size: 4, arrayBuffer: () => Promise.reject(new Error("a folder")) }), undefined);
});

test("a dropped file's chip keeps its name over a reload and in the message", () => {
  const item = { kind: "paste", id: "1", name: "note.eml", text: "one\ntwo" } as const;
  assert.deepEqual(readContext(JSON.parse(JSON.stringify([item]))), [item]);
  const message = promptWithContext("Reply to this", [item]);
  assert.match(message, /^Reply to this\n\nnote\.eml:\n\n<details>/);
  assert.deepEqual(sentParts(message).map((part) => part.kind), ["text", "paste"]);
});

test("refused files are named, a long list only in part", () => {
  const more = (count: number) => `${count} more`;
  assert.equal(namesFor(["a.zip"], more), "a.zip");
  assert.equal(namesFor(["a", "b", "c", "d", "e"], more), "a, b, c, 2 more");
  assert.ok(namesFor(["x".repeat(200) + ".dmg"], more).length < 60);
});
