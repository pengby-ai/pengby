/** The built view, in a page of the tests' own: what it shows, and what it tells the extension. */

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Row } from "../src/protocol.ts";
import { View } from "./dom.ts";

const chat = { id: "c", title: "Chat" };
const waiting = (id: string, text: string): Row => ({ id, kind: "user", text, waiting: true });

function open(...rows: Row[]): View {
  const view = new View();
  view.show({ chat, rows, running: true, changeable: true });
  view.said.length = 0;
  return view;
}

test("a waiting message is edited where it stands", () => {
  const view = open(waiting("a", "use tabs"), waiting("b", "be quick"));
  view.button("Edit").click();
  const [field] = view.get("log").querySelectorAll("textarea");
  assert.ok(field && view.page.activeElement === field, "the keyboard is in the box");
  assert.equal(field.value, "use tabs");
  field.type(" ");
  assert.ok(view.button("Save").disabled, "a message needs words");
  field.type("use spaces");
  field.press("Enter", { isComposing: true });
  field.press("Enter", { shiftKey: true });
  assert.deepEqual(view.said, []);
  field.press("Enter");
  field.press("Enter");
  assert.deepEqual(view.said, [{ type: "edit", row: "a", text: "use spaces" }], "sent once");
  view.tell({ type: "row", row: waiting("a", "use spaces") });
  view.tell({ type: "changed", row: "a" });
  assert.match(view.rows[0]!, /^use spacesWaiting for its turn/);
  assert.equal(view.rows.length, 2);
  assert.equal(view.page.activeElement, view.get("input"));
});

test("an edit is left with Escape, and sends nothing when nothing changed", () => {
  const view = open(waiting("a", "use tabs"));
  view.button("Edit").click();
  const field = () => view.get("log").querySelectorAll("textarea")[0];
  field()!.type("use spaces");
  field()!.press("Escape");
  assert.match(view.rows[0]!, /^use tabs/);
  view.button("Edit").click();
  assert.equal(field()!.value, "use tabs");
  view.button("Save").click();
  assert.equal(field(), undefined);
  assert.deepEqual(view.said, []);
});

test("what was typed stays when the agent was quicker, and when the message is gone", () => {
  for (const gone of [false, true]) {
    const view = open(waiting("a", "use tabs"));
    view.button("Edit").click();
    const field = view.get("log").querySelectorAll("textarea")[0]!;
    field.type("use spaces");
    view.button("Save").click();
    view.tell(gone ? { type: "gone", row: "a" } : { type: "row", row: { id: "a", kind: "user", text: "use tabs" } });
    view.tell({ type: "changed", row: "a", problem: "This message was already read by the agent." });
    assert.match(view.rows[0]!, /This message was already read by the agent\. Copy your edit to send it again\./);
    assert.throws(() => view.button("Save"), "there is nothing left to save");
    // Also when everything is drawn again, as after a lost connection.
    view.show({ chat, rows: gone ? [] : [{ id: "a", kind: "user", text: "use tabs" }] });
    assert.equal(view.get("log").querySelectorAll("textarea")[0], field);
    assert.equal(field.value, "use spaces");
    assert.equal(view.page.activeElement, field);
    view.button("Cancel").click();
    assert.deepEqual(view.rows, gone ? [] : ["use tabs"]);
  }
});

test("an edit that failed can be saved again", () => {
  const view = open(waiting("a", "use tabs"));
  view.button("Edit").click();
  view.get("log").querySelectorAll("textarea")[0]!.type("use spaces");
  view.button("Save").click();
  assert.ok(view.button("Save").disabled);
  view.tell({ type: "changed", row: "a", problem: "The server is busy" });
  assert.match(view.rows[0]!, /^The server is busy/);
  view.button("Save").click();
  assert.equal(view.said.length, 2);
});

test("an edit belongs to its chat", () => {
  const view = open(waiting("a", "use tabs"));
  view.button("Edit").click();
  view.show({ chat: { id: "other", title: "Other" }, rows: [{ id: "x", kind: "user", text: "hello" }] });
  assert.deepEqual(view.rows, ["hello"]);
  // Its answer comes when another chat is shown.
  view.tell({ type: "changed", row: "a" });
  assert.deepEqual(view.rows, ["hello"]);
  view.show({ chat, rows: [waiting("a", "use spaces")] });
  assert.match(view.rows[0]!, /^use spacesWaiting/);
});

test("a waiting message is removed, and one that could not be says why", () => {
  const view = open(waiting("a", "use tabs"), waiting("b", "be quick"));
  const remove = view.button("Remove");
  remove.click();
  remove.click();
  assert.deepEqual(view.said, [{ type: "remove", row: "a" }], "asked once");
  view.tell({ type: "gone", row: "a" });
  view.tell({ type: "changed", row: "a" });
  assert.equal(view.rows.length, 1);
  assert.ok(view.get("notice").hidden);
  view.button("Remove").click();
  view.tell({ type: "changed", row: "b", problem: "The server is busy" });
  assert.equal(view.get("notice").textContent, "The server is busy");
  assert.ok(!view.button("Remove").disabled);
});

test("only waiting messages offer a change, and only where the server takes one", () => {
  const view = open({ id: "a", kind: "user", text: "read" }, waiting("b", "be quick"));
  assert.equal(view.rows[0], "read");
  const offers = () => view.page.body.classList.contains("changeable");
  assert.ok(offers());
  view.tell({ type: "update", change: { running: false, changeable: false } });
  assert.ok(!offers());
});

test("handed out work says who does it, and that it goes on in the background", () => {
  const view = new View();
  const step = { id: "a", kind: "tool", name: "Delegate", target: "Codex · Check the tests", about: "GPT-5.5 · high", state: "running", output: "", files: [] } as const;
  view.show({ chat: { ...chat, engine: "Claude Code", model: "Opus 5", effort: "Ultracode" }, rows: [{ ...step, files: [], background: true }] });
  assert.equal(view.rows[0], "◌DelegateCodex · Check the testsGPT-5.5 · high · Working in background");
  assert.equal(view.get("about").textContent, "Claude Code · Opus 5 · Ultracode");
  view.tell({ type: "row", row: { ...step, files: [], state: "done" } });
  assert.equal(view.rows[0], "✓DelegateCodex · Check the testsGPT-5.5 · high");
  view.tell({ type: "update", change: { chat } });
  assert.ok(view.get("about").hidden, "nothing is known, and nothing is shown");
});
