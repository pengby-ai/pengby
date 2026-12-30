import { test } from "node:test";
import assert from "node:assert/strict";
import { insertDictation } from "../src/renderer/dictation";
import {
  createPolish,
  fitted,
  followSpan,
  polishEdit,
  worthPolishing,
  type DictatedSpan,
  type PolishEdit,
} from "../src/renderer/dictation-polish";

/** The words between the bars were dictated: "Note: |so here we are| end". */
function spoken(marked: string): DictatedSpan {
  const [before, words, after] = marked.split("|");
  return {
    text: before + words + after,
    start: before.length,
    end: before.length + words.length,
  };
}
const applied = (text: string, edit: PolishEdit) =>
  text.slice(0, edit.start) + edit.words + text.slice(edit.end);
const settled = () => new Promise((resolve) => setImmediate(resolve));

/** A message box whose text and caret the polish changes as the app's does. */
function box(span: DictatedSpan, options: { wait?: number } = {}) {
  const state = { text: span.text, caret: span.end, busy: [] as boolean[], composing: false };
  const asked: string[] = [];
  let answer!: (text?: string) => void;
  let refuse!: (error: Error) => void;
  const polish = createPolish({
    ask: (words) => {
      asked.push(words);
      return new Promise((done, failed) => ((answer = done), (refuse = failed)));
    },
    apply: (edit) => {
      state.text = applied(state.text, edit);
      state.caret = edit.place(state.caret);
    },
    busy: (value) => void state.busy.push(value),
    composing: () => state.composing,
    wait: options.wait,
  });
  void polish.begin(span);
  return {
    state,
    asked,
    polish,
    type(text: string, caret: number) {
      state.text = text;
      state.caret = caret;
      polish.edited(text);
    },
    answer: (text?: string) => (answer(text), settled()),
    refuse: () => (refuse(new Error("gone")), settled()),
  };
}

test("where dictated words begin and end in the message box is known", () => {
  for (const [base, start, end, words] of [
    ["", 0, 0, " so here we are "],
    ["Before [replace] after", 7, 16, "hello there"],
    ["Joined", 6, 6, "to it"],
    ["Keep this", 4, 9, ""],
  ] as const) {
    const value = insertDictation(base, start, end, words);
    assert.equal(value.text.slice(value.start, value.caret), words.trim());
  }
});

test("only words with something to put right are sent", () => {
  for (const text of ["", "  ", "yes", "looks good", "x".repeat(6_001)])
    assert.equal(worthPolishing(text), false, JSON.stringify(text.slice(0, 20)));
  for (const text of ["so it is", "internationalization works", "今日は天気がいい", "สวัสดีครับ"])
    assert.equal(worthPolishing(text), true, text);
});

test("exactly the dictated words are replaced", () => {
  const span = spoken("Same words. |same words again|\n\nsame words again");
  const edit = polishEdit(span, "Same words again.")!;
  assert.equal(applied(span.text, edit), "Same words. Same words again.\n\nsame words again");
  assert.equal(polishEdit(span, "same words again"), undefined);
  assert.equal(polishEdit(span, "  "), undefined);
});

test("words dictated inside a sentence stay part of it", () => {
  const cases = [
    // In the middle: neither a capital nor a full stop.
    ["Please |tell their team about it| before noon", "Tell they're team about it.", "tell they're team about it"],
    // At its end: no capital, but the full stop.
    ["Please |tell the team about it|", "Tell the team about it.", "tell the team about it."],
    // After a finished sentence, a line break or a list marker: a new one.
    ["Done! |tell the team about it|", "Tell the team about it.", "Tell the team about it."],
    ["Notes\n|tell the team about it|", "Tell the team about it.", "Tell the team about it."],
    ["- |tell the team about it|", "Tell the team about it.", "Tell the team about it."],
    // "I" is a capital anywhere, and a name the recognizer wrote stays.
    ["Then |i tell the team|", "I tell the team.", "I tell the team."],
    ["With |Anna and the team|", "Anna and the team.", "Anna and the team."],
    // The mark is there already.
    ["|is it ready to go|?", "Is it ready to go?", "Is it ready to go"],
    // The next sentence starts by itself.
    ["|we are ready to go| Next one.", "We are ready to go.", "We are ready to go."],
    ["|is it ready to go| then ship", "Is it ready to go?", "Is it ready to go?"],
  ] as const;
  for (const [marked, polished, expected] of cases)
    assert.equal(fitted(spoken(marked), polished), expected, marked);
});

test("the caret and a selection stay on the text they were on", () => {
  const span = spoken("One two. |their going home hello world| Three.");
  const edit = polishEdit(span, "They're going home. Hello, world.")!;
  const next = applied(span.text, edit);
  assert.equal(next, "One two. They're going home. Hello, world. Three.");
  const at = (word: string, text = span.text) => text.indexOf(word);
  // Before, at both ends, and after.
  assert.equal(edit.place(0), 0);
  assert.equal(edit.place(at("two")), at("two", next));
  assert.equal(edit.place(span.start), span.start);
  assert.equal(edit.place(span.end), next.indexOf(" Three"));
  assert.equal(edit.place(at("Three")), at("Three", next));
  assert.equal(edit.place(span.text.length), next.length);
  // Inside: before and after a word, on its side of the space, and in it.
  assert.equal(edit.place(at("hello")), at("Hello", next));
  assert.equal(edit.place(at("hello") + 5), at("Hello", next) + 5);
  assert.equal(edit.place(at("world")), at("world", next));
  assert.equal(edit.place(at("world") + 2), at("world", next) + 2);
  assert.equal(edit.place(at("going") + 5), at("going", next) + 5);
});

test("writing before or after the words moves them; touching them gives them up", () => {
  const span = spoken("One |so here we are| end");
  const words = (next: string) => {
    const found = followSpan(span, next);
    return found && [found.start, next.slice(found.start, found.end)];
  };
  assert.deepEqual(words("One so here we are end"), [4, "so here we are"]);
  assert.deepEqual(words("One more so here we are end"), [9, "so here we are"]);
  assert.deepEqual(words("so here we are end"), [0, "so here we are"]);
  assert.deepEqual(words("One so here we are the end"), [4, "so here we are"]);
  assert.deepEqual(words("One so here we are, end"), [4, "so here we are"]);
  assert.deepEqual(words("One so here we are"), [4, "so here we are"]);
  for (const next of [
    "One so here you are end",
    "One so here we end",
    "One so here we ar end",
    "",
    "Another message from the history",
  ])
    assert.equal(words(next), undefined, JSON.stringify(next));
});

test("a word written against the words holds them back only while it touches them", async () => {
  const written = box(spoken("|so here we are again|"));
  for (const start of ["H", "Hi", "Hi!", "Hi! "])
    written.type(start + "so here we are again", start.length);
  await written.answer("So here we are again.");
  assert.equal(written.state.text, "Hi! So here we are again.");
  assert.equal(written.state.caret, 4);
  for (const [text, caret] of [["also here we are again", 2], ["so here we are against", 22]] as const) {
    const joined = box(spoken("|so here we are again|"));
    joined.type(text, caret);
    await joined.answer("So here we are again.");
    assert.equal(joined.state.text, text);
    assert.equal(joined.state.caret, caret);
  }
});

test("an edit before and one after the words still lets them be tidied, and keeps the caret", async () => {
  const before = box(spoken("|so here we are again|"));
  assert.deepEqual(before.state.busy, [true]);
  before.type("Hi! so here we are again", 4);
  await before.answer("So here we are again.");
  assert.equal(before.state.text, "Hi! So here we are again.");
  assert.equal(before.state.caret, 4);
  assert.deepEqual(before.state.busy, [true, false]);

  const after = box(spoken("|so here we are again|"));
  after.type("so here we are again ", 21);
  after.type("so here we are again and more", 29);
  await after.answer("So here we are again.");
  assert.equal(after.state.text, "So here we are again and more");
  assert.equal(after.state.caret, 29);
  assert.deepEqual(after.asked, ["so here we are again"]);
});

test("an answer that comes after an edit of the words, or after they were sent, changes nothing", async () => {
  const edited = box(spoken("|so here we are again|"));
  edited.type("so here you are again", 11);
  assert.deepEqual(edited.state.busy, [true, false]);
  await edited.answer("So here we are again.");
  assert.equal(edited.state.text, "so here you are again");
  assert.equal(edited.state.caret, 11);

  // Sent: the box is empty, then has the next message in it.
  const sent = box(spoken("|so here we are again|"));
  sent.polish.drop();
  sent.type("", 0);
  sent.type("so here we are again", 20);
  await sent.answer("So here we are again.");
  assert.equal(sent.state.text, "so here we are again");
  assert.deepEqual(sent.state.busy, [true, false]);
});

test("newer dictation takes over from the words before it", async () => {
  const seen = box(spoken("|so here we are again|"));
  void seen.polish.begin(spoken("so here we are again |and one more thing|"));
  seen.state.text = "so here we are again and one more thing";
  assert.deepEqual(seen.asked, ["so here we are again", "and one more thing"]);
  await seen.answer("And one more thing.");
  assert.equal(seen.state.text, "so here we are again and one more thing.");
});

test("a failure, no answer in time and text being composed leave the words as they were heard", async () => {
  const failed = box(spoken("|so here we are again|"));
  await failed.refuse();
  assert.equal(failed.state.text, "so here we are again");
  assert.deepEqual(failed.state.busy, [true, false]);

  const nothing = box(spoken("|so here we are again|"));
  await nothing.answer(undefined);
  assert.equal(nothing.state.text, "so here we are again");

  const late = box(spoken("|so here we are again|"), { wait: 5 });
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(late.state.busy, [true, false]);
  await late.answer("So here we are again.");
  assert.equal(late.state.text, "so here we are again");

  const composing = box(spoken("|so here we are again|"));
  composing.state.composing = true;
  await composing.answer("So here we are again.");
  assert.equal(composing.state.text, "so here we are again");

  const short = box(spoken("|looks good|"));
  assert.deepEqual([short.asked, short.state.busy], [[], []]);
});
