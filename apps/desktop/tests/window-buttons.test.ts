import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { windowButtons } from "../src/main/window-buttons";

const theme = readFileSync(new URL("../src/renderer/theme.css", import.meta.url), "utf8");
const token = (name: string) => Number(new RegExp(`--${name}: (\\d+)px;`).exec(theme)![1]);

test("macOS's window buttons sit on the title bar's centre line on every macOS", () => {
  // 14 points tall since macOS 26 (Darwin 25), 16 before.
  for (const [darwin, height] of [[27, 14], [25, 14], [24, 16], [22, 16]])
    assert.equal(windowButtons(darwin).y + height / 2, token("titlebar") / 2, `Darwin ${darwin}`);
});

test("the sidebar button starts clear of the last window button", () => {
  // Three buttons, 23 points apart, the last one 14 wide.
  const end = windowButtons(27).x + 2 * 23 + 14;
  assert.equal(end, 76);
  assert.ok(token("window-buttons") - end >= 12);
});
