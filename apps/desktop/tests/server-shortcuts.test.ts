import test from "node:test";
import assert from "node:assert/strict";
import { holdsServerKeys, serverShortcut, serverShortcutIndex, steadyOrder } from "../src/renderer/server-shortcuts";

const press = (keys: string, code = "Digit2", graph = false) => ({
  code,
  metaKey: keys.includes("M"),
  ctrlKey: keys.includes("C"),
  altKey: keys.includes("A"),
  shiftKey: keys.includes("S"),
  getModifierState: (key: string) => graph && key === "AltGraph",
});

test("Option, Command and a digit is a server's place, by the key and not what it types", () => {
  assert.equal(serverShortcutIndex(press("AM", "Digit1"), "darwin"), 0);
  assert.equal(serverShortcutIndex(press("AM", "Digit9"), "darwin"), 8);
  for (const code of ["Digit0", "Numpad1", "KeyA", undefined])
    assert.equal(serverShortcutIndex({ ...press("AM"), code }, "darwin"), undefined);
  for (const keys of ["", "A", "M", "AMS", "AMC", "AC"])
    assert.equal(serverShortcutIndex(press(keys), "darwin"), undefined, keys);
});

test("elsewhere it is Ctrl and Alt, and never AltGr, which types characters", () => {
  for (const platform of ["win32", "linux"]) {
    assert.equal(serverShortcutIndex(press("AC"), platform), 1);
    assert.equal(serverShortcutIndex(press("AC", "Digit2", true), platform), undefined);
    assert.equal(holdsServerKeys(press("AC", "AltRight", true), platform), false);
    for (const keys of ["A", "C", "ACS", "ACM", "AM"])
      assert.equal(serverShortcutIndex(press(keys), platform), undefined, keys);
  }
});

test("a place shows its shortcut as the platform writes it, up to the ninth", () => {
  assert.deepEqual(serverShortcut(0, "darwin"), { held: "⌥⌘", key: "1", aria: "Alt+Meta+1" });
  assert.deepEqual(serverShortcut(8, "linux"), { held: "Ctrl+Alt+", key: "9", aria: "Control+Alt+9" });
  assert.equal(serverShortcut(9, "darwin"), undefined);
});

test("computers opened before keep their order, and so their numbers, whatever the account lists first", () => {
  const listed = ["new", "studio", "away", "laptop"].map((id) => ({ id }));
  const ids = (opened: string[]) => steadyOrder(listed, opened).map((item) => item.id);
  assert.deepEqual(ids(["laptop", "studio"]), ["laptop", "studio", "new", "away"]);
  assert.deepEqual(ids([]), ["new", "studio", "away", "laptop"]);
  assert.deepEqual(ids(["gone", "away"]), ["away", "new", "studio", "laptop"]);
});
