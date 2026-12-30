import test from "node:test";
import assert from "node:assert/strict";
import { atEmptyItem, continueList } from "../src/renderer/list-continue";

/** The text and caret (`|`) a new line at the caret of `before` leaves, or undefined for a plain one. */
function typed(before: string) {
  const start = before.indexOf("|");
  const end = before.lastIndexOf("|");
  const value = before.replaceAll("|", "");
  const edit = continueList(value, start, end > start ? end - 1 : start);
  if (!edit) return undefined;
  const text = value.slice(0, edit.from) + edit.insert + value.slice(edit.to);
  return text.slice(0, edit.caret) + "|" + text.slice(edit.caret);
}

test("a new line in a list item starts the next one with the same marker and indent", () => {
  assert.equal(typed("- one|"), "- one\n- |");
  assert.equal(typed("* one|"), "* one\n* |");
  assert.equal(typed("+ one|"), "+ one\n+ |");
  assert.equal(typed("1. one|"), "1. one\n2. |");
  assert.equal(typed("9) nine|"), "9) nine\n10) |");
  assert.equal(typed("Then:\n  - nested|"), "Then:\n  - nested\n  - |");
  // A task goes on as one that is still to do.
  assert.equal(typed("- [x] done|"), "- [x] done\n- [ ] |");
  // What follows the caret goes to the new item, without the space before it.
  assert.equal(typed("- one| two"), "- one\n- |two");
  assert.equal(typed("- one |gone| two"), "- one \n- |two");
});

test("the numbers after a new item follow on, as far as the list goes", () => {
  assert.equal(typed("1. a|\n2. b\n3. c"), "1. a\n2. |\n3. b\n4. c");
  // What an item holds stays as it is, and so does a list of its own.
  assert.equal(typed("1. a|\n2. b\n   1. deep\n   more\n3. c"), "1. a\n2. |\n3. b\n   1. deep\n   more\n4. c");
  // A blank line, other text or another kind of list ends it.
  assert.equal(typed("1. a|\n2. b\n\n1. new"), "1. a\n2. |\n3. b\n\n1. new");
  assert.equal(typed("1. a|\ntext\n2. b"), "1. a\n2. |\ntext\n2. b");
  assert.equal(typed("1. a|\n2) b"), "1. a\n2. |\n2) b");
  // An insert into numbers already wrong puts them right.
  assert.equal(typed("1. a|\n1. b\n1. c"), "1. a\n2. |\n3. b\n4. c");
});

test("a new line on an item with nothing in it ends the list", () => {
  assert.equal(typed("- one\n- |"), "- one\n|");
  assert.equal(typed("1. one\n2. |\n3. three"), "1. one\n|\n3. three");
  assert.equal(typed("- [ ] |"), "|");
  assert.ok(atEmptyItem("- one\n- ", 8, 8));
  assert.ok(!atEmptyItem("- one", 5, 5));
  assert.ok(!atEmptyItem("-", 1, 1));
  assert.ok(!atEmptyItem("- ", 0, 2));
});

test("anywhere else a new line is only a new line", () => {
  for (const text of [
    "plain|",
    "|- one", // Before the marker.
    "-| one",
    "- one\n|",
    "-one|",
    "1.5 is a number|",
    "--flag|",
    "- - -|", // A rule across the page.
    "* * *|",
    "```sh\n- not a list|\n```",
  ])
    assert.equal(typed(text), undefined, text);
  assert.equal(typed("```\ncode\n```\n- list|"), "```\ncode\n```\n- list\n- |");
});
