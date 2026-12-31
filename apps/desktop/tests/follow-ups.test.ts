import assert from "node:assert/strict";
import test from "node:test";
import type { FollowUp } from "@haarness/sdk";
import { followUpCommand, followUpLists, followUpOpening, withFollowUp } from "../src/renderer/follow-ups";

const item = (number: number, more: Partial<FollowUp> = {}) =>
  ({ id: "id-" + number, key: "FU-" + number, title: "Item " + number, status: "open", createdAt: "", updatedAt: "2026-12-30T10:00:00Z", ...more }) as FollowUp;

test("/followups lists, adds a line, or says how it is used", () => {
  for (const typed of ["/followups", "/followup", "/fu ", "/FollowUps list"]) assert.deepEqual(followUpCommand(typed), { kind: "list" }, typed);
  assert.deepEqual(followUpCommand("/followups add  Paint\nthe pier "), { kind: "add", title: "Paint the pier" });
  assert.deepEqual(followUpCommand("/fu new Paint"), { kind: "add", title: "Paint" });
  for (const typed of ["/followups add", "/followups paint the pier"]) assert.deepEqual(followUpCommand(typed), { kind: "help" }, typed);
  for (const typed of ["followups", "/followupsadd x", "/fullscreen", "see /followups"]) assert.equal(followUpCommand(typed), undefined, typed);
});

test("open ones stand in the order they were noted, the others by when they were settled", () => {
  const lists = followUpLists([
    item(10), item(9),
    item(1, { status: "done", updatedAt: "2026-12-30T08:00:00Z" }),
    item(2, { status: "dismissed", updatedAt: "2026-12-30T09:00:00Z" }),
  ]);
  assert.deepEqual(lists.open.map((entry) => entry.key), ["FU-9", "FU-10"]);
  assert.deepEqual(lists.over.map((entry) => entry.key), ["FU-2", "FU-1"]);
});

test("a change replaces its own entry and a new one is added", () => {
  const items = [item(1), item(2)];
  assert.deepEqual(withFollowUp(items, item(1, { status: "done" })).map((entry) => entry.status), ["done", "open"]);
  assert.deepEqual(withFollowUp(items, item(3)).map((entry) => entry.key), ["FU-1", "FU-2", "FU-3"]);
});

test("its chat opens with the title, the key and the notes", () => {
  assert.equal(followUpOpening(item(3, { notes: "See the log." })), "Item 3 (FU-3)\n\nSee the log.");
  assert.equal(followUpOpening(item(3)), "Item 3 (FU-3)");
});
