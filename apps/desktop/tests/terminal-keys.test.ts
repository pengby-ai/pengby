import test from "node:test";
import assert from "node:assert/strict";
import { clearsTerminal, opensTerminalFind, optionKeys } from "../src/renderer/terminal-keys";

const press = (code: string, altKey = true) => ({ type: "keydown", code, altKey });
const release = (code: string) => ({ type: "keyup", code, altKey: false });

test("Option sends Meta only as chosen, and Left Option keeps the right one for characters", () => {
  const keys = optionKeys();
  // Off (the default): Option types what the layout composes.
  keys.meta(press("AltLeft"), "off");
  assert.equal(keys.meta(press("KeyB"), "off"), false);
  keys.meta(release("AltLeft"), "off");

  // Left Option: the left key is Meta, the right one still types ∫ or @.
  keys.meta(press("AltLeft"), "left");
  assert.equal(keys.meta(press("KeyB"), "left"), true);
  keys.meta(release("AltLeft"), "left");
  keys.meta(press("AltRight"), "left");
  assert.equal(keys.meta(press("KeyL"), "left"), false);
  // Both held: the left one wins.
  keys.meta(press("AltLeft"), "left");
  assert.equal(keys.meta(press("KeyL"), "left"), true);
  keys.meta(release("AltLeft"), "left");
  keys.meta(release("AltRight"), "left");

  // Both Option keys.
  keys.meta(press("AltRight"), "both");
  assert.equal(keys.meta(press("KeyB"), "both"), true);
});

test("an Option release missed in the background does not stick", () => {
  const keys = optionKeys();
  keys.meta(press("AltRight"), "left");
  // Back in the window with the left key now: the stale right key is gone.
  assert.equal(keys.meta(press("KeyX", false), "left"), true);
  keys.meta(press("AltRight"), "left");
  keys.reset();
  assert.equal(keys.meta(press("KeyB"), "left"), true);
});

test("⌘K clears the terminal on macOS only, and no other chord does", () => {
  const key = (init: Partial<Record<"metaKey" | "ctrlKey" | "altKey" | "shiftKey", boolean>>, name = "k", code = "KeyK") => ({
    key: name,
    code,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    ...init,
  });
  assert.equal(clearsTerminal(key({ metaKey: true }), "darwin"), true);
  // A layout whose K key writes another letter still has ⌘K there.
  assert.equal(clearsTerminal(key({ metaKey: true }, "л"), "darwin"), true);
  // Ctrl+K is the shell's (it cuts the line after the cursor); other chords
  // with K are left to the shell and the menus.
  for (const init of [{ ctrlKey: true }, { metaKey: true, shiftKey: true }, { metaKey: true, altKey: true }, { metaKey: true, ctrlKey: true }, {}])
    assert.equal(clearsTerminal(key(init), "darwin"), false, JSON.stringify(init));
  assert.equal(clearsTerminal(key({ metaKey: true }, "j", "KeyJ"), "darwin"), false);
  // Off macOS no key clears it: the menu's Clear does.
  for (const platform of ["linux", "win32"]) {
    assert.equal(clearsTerminal(key({ ctrlKey: true }), platform), false);
    assert.equal(clearsTerminal(key({ metaKey: true }), platform), false);
  }
});

test("⌘F finds in the terminal on macOS, and elsewhere Ctrl+F does unless a full-screen program reads it", () => {
  const key = (over: object) => ({ key: "f", code: "KeyF", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...over });
  for (const fullScreen of [false, true]) {
    assert.equal(opensTerminalFind(key({ metaKey: true }), "darwin", fullScreen), true);
    // Ctrl+F on a Mac moves the shell's cursor.
    assert.equal(opensTerminalFind(key({ ctrlKey: true }), "darwin", fullScreen), false);
    assert.equal(opensTerminalFind(key({ ctrlKey: true, shiftKey: true, key: "F" }), "linux", fullScreen), true);
  }
  assert.equal(opensTerminalFind(key({ ctrlKey: true }), "linux", false), true);
  assert.equal(opensTerminalFind(key({ ctrlKey: true }), "win32", true), false);
  assert.equal(opensTerminalFind(key({ metaKey: true, altKey: true }), "darwin", false), false);
  assert.equal(opensTerminalFind(key({}), "linux", false), false);
});
