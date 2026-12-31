import test from "node:test";
import assert from "node:assert/strict";
import {
  createQuickEntryMail,
  quickEntryBounds,
  quickEntryLook,
  quickEntryProjects,
  quickEntryRoom,
  quickEntryScale,
} from "../src/quick-entry";
import { defaults, type Recent } from "../src/shared";

const display = { x: 0, y: 25, width: 1440, height: 875 };

test("Quick Entry opens centered in the upper middle of the display in use", () => {
  assert.deepEqual(quickEntryBounds(display, 1, 111.2), { x: 400, y: 218, width: 640, height: 112 });
  // A second display to the left, higher up: its own middle.
  const left = quickEntryBounds({ x: -1920, y: -200, width: 1920, height: 1080 }, 1, 100);
  assert.deepEqual([left.x, left.y], [-1280, 38]);
  for (const height of [60, 100, 400]) {
    const box = quickEntryBounds(display, 1, height);
    assert.equal(box.y, 218, "it grows downward only");
    assert.ok(box.y >= display.y && box.y < display.y + display.height / 3);
  }
});

test("the text size widens it, and it never leaves the display", () => {
  assert.equal(quickEntryScale(defaults.fontSize), 1);
  const large = quickEntryBounds(display, quickEntryScale(21), 150);
  assert.deepEqual([large.width, large.x], [960, 240]);
  const small = { x: 0, y: 0, width: 800, height: 500 };
  const box = quickEntryBounds(small, quickEntryScale(24), 5_000);
  assert.deepEqual([box.width, box.x], [768, 16]);
  assert.equal(box.height, quickEntryRoom(small));
  assert.ok(box.y + box.height <= small.height);
});

test("its page is told the look of the app and no other setting", () => {
  assert.deepEqual(quickEntryLook({ ...defaults, theme: "light", fontSize: 18 }), {
    theme: "light", palette: "haarness", fontSize: 18, language: "en", sendKey: "enter",
  });
});

const local = (id: string, extra: Partial<Recent> = {}): Recent => ({
  id: "local:" + id,
  label: id.split("/").at(-1)!,
  workspace: id,
  remote: false,
  trust: true,
  ...extra,
});
const checkout = (id: string, root: string, name: string, exists = true) =>
  local(id, {
    project: { id: "p:" + root, name, root, git: true },
    checkout: { name: id.split("/").at(-1)!, kind: id === root ? "directory" : "git_worktree", exists },
  } as unknown as Partial<Recent>);

test("it offers a chat without a folder, then the sidebar's projects in its order and by its names", () => {
  const recent = [
    local("/home/.pengby/chats", { chatHome: true }),
    checkout("/w/app-fix", "/w/app", "app"),
    checkout("/w/app", "/w/app", "app"),
    local("/w/notes"),
    local("/old/notes"),
    local("api", {
      id: "remote-1", label: "api", workspace: "/srv/api", remote: true, url: "https://build.example.test/p/api",
    }),
    checkout("/w/gone", "/w/gone", "gone", false),
  ];
  const values = {
    "ordering:v1": { version: 1, lists: { "list:projects": ["remote-1", "p:/w/app"] } },
    "project-presentation:v1": { version: 1, projects: { "p:/w/app": { name: "The app" } } },
    // The checkout open last belongs to the project, whose own folder a new chat starts in.
    "active-project": "local:/w/app-fix",
  };
  const servers = [{ id: "remote:https://build.example.test", label: "Build box" }];
  const { projects, current } = quickEntryProjects(recent, servers, values);
  assert.deepEqual(projects, [
    { id: "", label: "" },
    { id: "remote-1", label: "api", detail: "Build box", remote: true },
    { id: "local:/w/app", label: "The app" },
    { id: "local:/w/notes", label: "notes", detail: "/w/notes" },
    { id: "local:/old/notes", label: "notes", detail: "/old/notes" },
  ]);
  assert.equal(current, "local:/w/app");
  for (const active of ["local:/home/.pengby/chats", "local:/w/gone", "removed", undefined])
    assert.equal(quickEntryProjects(recent, servers, { ...values, "active-project": active }).current, "");
  assert.deepEqual(quickEntryProjects([], [], {}), { projects: [{ id: "", label: "" }], current: "" });
});

test("a message reaches its window once it listens, and is kept until it is taken", () => {
  const delivered: [number, string][] = [];
  const mail = createQuickEntryMail((window, message) => delivered.push([window, message.id]));
  const message = (id: string) => ({ id, text: "hello " + id, project: "" });
  const ids = (window: number) => mail.listen(window).map((item) => item.id);
  mail.post(1, message("a"));
  assert.deepEqual(delivered, [], "the window is still starting");
  assert.deepEqual(ids(1), ["a"]);
  mail.post(1, message("b"));
  assert.deepEqual(delivered, [[1, "b"]]);
  mail.taken("a");
  // A reload before "b" was taken asks again; what comes meanwhile waits too.
  mail.pause(1);
  mail.post(1, message("c"));
  assert.deepEqual(delivered, [[1, "b"]]);
  assert.deepEqual(ids(1), ["b", "c"]);
  // Another window's messages are not this one's, until it is gone.
  assert.deepEqual(ids(2), []);
  mail.closed(1);
  assert.deepEqual(ids(2), ["b", "c"]);
  mail.taken("b");
  mail.taken("c");
  mail.taken("c");
  assert.deepEqual(ids(2), []);
});
