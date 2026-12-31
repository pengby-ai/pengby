import assert from "node:assert/strict";
import test from "node:test";
import { completeFence, opensFence } from "../src/renderer/fence-complete";

/** The box after Enter at `|`, the caret as `|` again. */
function enter(text: string) {
  const at = text.indexOf("|");
  const value = text.replace("|", "");
  const edit = completeFence(value, at, at);
  if (!edit) return undefined;
  const next = value.slice(0, edit.from) + edit.insert + value.slice(edit.to);
  return next.slice(0, edit.caret) + "|" + next.slice(edit.caret);
}

test("Enter after an opening fence closes it and stays inside", () => {
  assert.equal(enter("```|"), "```\n|\n```");
  assert.equal(enter("Look:\n```ts|"), "Look:\n```ts\n|\n```");
  assert.equal(enter("~~~~sh|"), "~~~~sh\n|\n~~~~");
  assert.equal(enter("  ```c++|\nafter"), "  ```c++\n  |\n  ```\nafter");
});

test("a fence that is closed, closes one, or is not one stays plain text", () => {
  assert.equal(enter("```|\ncode\n```"), undefined);
  assert.equal(enter("```ts\ncode\n```|"), undefined);
  assert.equal(enter("```ts\nlet a = `x`\n```md|"), undefined);
  assert.equal(enter("``|"), undefined);
  assert.equal(enter("text ```|"), undefined);
  assert.equal(enter("```two words|"), undefined);
  assert.equal(enter("```ts| more"), undefined);
  assert.equal(enter("    ```|"), undefined);
});

test("a block further down does not count as this one's end", () => {
  assert.equal(enter("```|\n\n```js\nx\n```"), "```\n|\n```\n\n```js\nx\n```");
});

test("a selection is replaced by a new line as before", () => {
  assert.equal(opensFence("```ts", 3, 5), false);
});
