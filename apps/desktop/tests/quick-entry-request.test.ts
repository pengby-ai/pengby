import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { quickEntryRequest } from "../src/main/quick-entry-request";

const png = { name: "dot.png", data: "data:image/png;name=dot.png;base64,iVBORw0KGgo=" };
const submit = (value: Record<string, unknown>) =>
  quickEntryRequest.safeParse({ action: "submit", value: { id: randomUUID(), text: "", project: "", ...value } });
const refused = (value: Record<string, unknown>) => {
  try {
    return !submit(value).success;
  } catch {
    return true;
  }
};

test("Quick Entry sends words alone, files alone, or both", () => {
  // As the page sends it: no `attachments` at all.
  const words = submit({ text: "hello" });
  assert.ok(words.success && words.data.action === "submit");
  assert.equal(words.data.value.text, "hello");
  assert.equal(words.data.value.attachments, undefined);
  for (const text of ["", "look"]) {
    const files = submit({ text, attachments: [png] });
    assert.ok(files.success && files.data.action === "submit");
    assert.deepEqual(files.data.value.attachments, [png]);
  }
  const notes = [{ name: "notes.txt", text: "one" }];
  const read = submit({ texts: notes });
  assert.ok(read.success && read.data.action === "submit");
  assert.deepEqual(read.data.value.texts, notes);
});

test("an empty message, and files no message takes, are refused", () => {
  assert.ok(refused({}));
  assert.ok(refused({ text: "  ", attachments: [] }));
  for (const attachments of [
    "files",
    [{ name: "page.html", data: "data:text/html;base64,PGI+" }],
    [{ name: "dot.png", data: "https://example.com/dot.png" }],
    [{ name: "dot.png", data: "data:image/png;base64,<b>" }],
    [{ name: "n".repeat(5000), data: png.data }],
    Array(21).fill(png),
    [{ name: "big.pdf", data: "data:application/pdf;base64," + "A".repeat(28 * 1024 * 1024) }],
  ])
    assert.ok(refused({ text: "look", attachments }));
  for (const texts of [
    [{ name: "empty.txt", text: "" }],
    [{ name: "long.txt", text: "a".repeat(1024 * 1024 + 1) }],
    Array(21).fill({ name: "notes.txt", text: "one" }),
  ])
    assert.ok(refused({ text: "look", texts }));
});

test("the page asks for nothing but its own few requests", () => {
  assert.ok(!quickEntryRequest.safeParse({ action: "openPath", value: "/etc" }).success);
  const voice = (value: unknown) => quickEntryRequest.safeParse({ action: "voice", value }).success;
  assert.ok(voice({ action: "start", id: randomUUID(), locale: "en-US" }));
  assert.ok(voice({ action: "stop", id: randomUUID(), locale: undefined }));
  assert.ok(!voice({ action: "start", id: "one" }));
});
