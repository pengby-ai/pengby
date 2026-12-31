import assert from "node:assert/strict";
import test from "node:test";
import type { Item } from "@haarness/sdk";
import { asksGoalCriteria, questionAnswer } from "../src/renderer/question-answer";

test("one answer is what was typed, or the choice", () => {
  assert.equal(questionAnswer({}, ["Blue"], " "), "Blue");
  assert.equal(questionAnswer({}, ["Blue"], " Green "), "Green");
  assert.equal(questionAnswer({}, [], ""), "");
});
test("several answers read as a sentence", () => {
  assert.equal(questionAnswer({ multiple: true }, ["Blue", "Red"], "Green"), "Blue, Red, Green");
  assert.equal(questionAnswer({ multiple: true }, [], " "), "");
});
test("a goal's criteria stay apart, commas and all", () => {
  assert.equal(questionAnswer({ multiple: true }, ["Fast, and safe", "Tested"], "", true), '["Fast, and safe","Tested"]');
  assert.equal(questionAnswer({ multiple: true }, [], "", true), "");
});
test("a goal's question is told by the call that asks it", () => {
  const items = [{ data: { type: "tool_call", call_id: "c1", name: "propose_goal_criteria" } }, { data: { type: "tool_call", call_id: "c2", name: "question" } }] as unknown as Item[];
  assert.equal(asksGoalCriteria({ callId: "c1" }, items), true);
  assert.equal(asksGoalCriteria({ callId: "c2" }, items), false);
  assert.equal(asksGoalCriteria({ callId: null }, items), false);
});
