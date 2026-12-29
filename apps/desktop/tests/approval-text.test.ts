import { test } from "node:test";
import assert from "node:assert/strict";
import { approvalParts, characterName, longText } from "../src/renderer/approval-text";

const shown = (text: string) => approvalParts(text).map((part) => part.text).join("");

test("a character that hides or reorders text stands under its own name", () => {
  assert.equal(shown("report\u202efdp.sh\u200b"), "report[U+202E RLO]fdp.sh[U+200B ZWSP]");
  assert.equal(shown("a\u0000b\u001b[31mc\r"), "a[U+0000 NUL]b[U+001B ESC][31mc[U+000D CR]");
  assert.equal(shown("\ufeffx\u2066y\u2069"), "[U+FEFF BOM]x[U+2066 LRI]y[U+2069 PDI]");
  // One the charts give no short name still shows its number.
  assert.equal(characterName("\u{e0041}"), "[U+E0041]");
  assert.deepEqual(
    approvalParts("a\u202eb").map((part) => part.named),
    [false, true, false],
  );
});

test("ordinary text, its line breaks, tabs and joined emoji stay as written", () => {
  for (const text of ["cd dist\n\tnpm test", "👩‍💻 نص عربي", "🏴󠁧󠁢󠁥󠁮󠁧󠁿"]) assert.equal(shown(text), text);
});

test("a long command keeps its start and its end, and says what is between", () => {
  const lines = Array.from({ length: 40 }, (_, index) => `echo ${index}`);
  const cut = longText(lines.join("\n"))!;
  assert.ok(cut.head.startsWith("echo 0\n") && cut.head.endsWith("echo 5"));
  assert.ok(cut.tail.startsWith("echo 36") && cut.tail.endsWith("echo 39"));
  assert.equal(cut.lines, 30);
  assert.equal(cut.named, 0);
});

test("a cut never hides that something in it does not show, and splits no character", () => {
  const cut = longText("a".repeat(1500) + "\u202e\u200b" + "😀".repeat(500))!;
  assert.equal(cut.named, 2);
  assert.equal(cut.head.length, 700);
  assert.equal(cut.tail, "😀".repeat(400));
  assert.equal(cut.characters, 2002 - 700 - 400);
});

test("a command that fits is never cut", () => {
  assert.equal(longText("x".repeat(1600)), undefined);
  assert.equal(longText(Array(16).fill("x").join("\n")), undefined);
});
