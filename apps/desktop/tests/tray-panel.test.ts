import assert from "node:assert/strict";
import test from "node:test";
import type { PendingPermissionInfo } from "@haarness/sdk";
import { onceReply } from "../src/renderer/engine-approval";
import { quickApproval } from "../src/renderer/quick-approval";
import type { WaitingRequest } from "../src/activity";
import { atWork, PANEL_WIDTH, panelBounds, panelRoom, trayTitle } from "../src/tray-panel";

const area = { x: 0, y: 25, width: 1440, height: 875 };
test("the panel hangs from its icon and stays on the display", () => {
  const under = panelBounds(area, { x: 1000, y: 0, width: 30, height: 24 }, { x: 0, y: 0 }, 1, 300);
  assert.deepEqual(under, { x: 1015 - PANEL_WIDTH / 2, y: 33, width: PANEL_WIDTH, height: 300 });
  const corner = panelBounds(area, { x: 1420, y: 0, width: 20, height: 24 }, { x: 0, y: 0 }, 1, 300);
  assert.equal(corner.x + corner.width, 1440 - 8);
  const taskbar = { x: 0, y: 0, width: 1440, height: 860 };
  const over = panelBounds(taskbar, { x: 1300, y: 862, width: 24, height: 24 }, { x: 0, y: 0 }, 1, 300);
  assert.ok(over.y + over.height <= 860 - 6);
});
test("a tall panel takes the room there is, and a pointer stands in for an icon", () => {
  assert.equal(panelBounds(area, { x: 700, y: 0, width: 20, height: 24 }, { x: 0, y: 0 }, 1, 5000).height, panelRoom(area));
  assert.equal(panelBounds(area, { x: 0, y: 0, width: 0, height: 0 }, { x: 600, y: 30 }, 1, 200).x, 600 - PANEL_WIDTH / 2);
});
test("the words beside the icon count the requests", () => {
  assert.deepEqual([0, 2, 140].map(trayTitle), ["", "!2", "!99+"]);
});

const ask = (over: object) =>
  ({ permissionId: "p", threadId: "t", toolName: "bash", category: "bash", permission: "bash", detail: { command: "npm test" }, patterns: ["npm test"], createdAt: "2026-01-01", ...over }) as unknown as PendingPermissionInfo;
test("a short command can be allowed from the menu bar", () => {
  const quick = quickApproval(ask({}));
  assert.equal(quick.subject, "npm test");
  assert.equal(quick.whole, true);
});
test("what does not fit there is allowed only from its chat", () => {
  assert.equal(quickApproval(ask({ detail: { command: "echo ".repeat(900) } })).whole, false);
  assert.equal(quickApproval(ask({ script: { path: "x.sh", text: "rm -r y" } })).whole, false);
  assert.equal(quickApproval(ask({ hookAsked: true })).whole, false);
  assert.equal(quickApproval(ask({ overrideReason: "It reaches outside the project" })).whole, false);
  assert.equal(quickApproval(ask({ detail: {} })).whole, false);
});
test("a chat that waits is listed by its request, not among those at work", () => {
  const chat = (connection: string, thread: string) => ({ connection, thread, title: thread, project: "harbour" });
  const waiting = [{ ...chat("here", "lights"), id: "1", kind: "approval", createdAt: "" }] as WaitingRequest[];
  assert.deepEqual(
    atWork([chat("here", "lights"), chat("here", "buoys"), chat("there", "lights")], waiting).map((item) => item.connection + "/" + item.thread),
    ["here/buoys", "there/lights"],
  );
});
test("an answer allows once or turns down, in the engine's own words where it has them", () => {
  assert.deepEqual(onceReply({}, true), { decision: "once" });
  assert.deepEqual(onceReply({}, false), { decision: "reject" });
  const options = [
    { id: "always", label: "Always", kind: "allow_always" },
    { id: "yes", label: "Yes", kind: "allow_once" },
    { id: "no", label: "No", kind: "reject_once" },
  ];
  const own = { engineName: "Other", options } as unknown as PendingPermissionInfo;
  assert.equal(onceReply(own, true).optionId, "yes");
  assert.equal(onceReply(own, false).optionId, "no");
});
