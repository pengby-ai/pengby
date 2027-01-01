import test from "node:test";
import assert from "node:assert/strict";
import { IOS_APP_QR, MOBILE_APPS, openStore } from "../src/renderer/mobile-apps";
import { qrFrame, qrPath } from "../src/renderer/remote-control";
import { searchEntries, type SearchEntry } from "../src/renderer/search";
import { settingsControls, settingsKeywords, settingsTitles } from "../src/renderer/settings-catalog";

const store = "https://apps.apple.com/app/pengby/id6824975500";

/** What the code's SVG shows, module by module: the light square with every
 * run of `qrPath` filled in, so the drawing is read and not only the rows. */
function drawn(rows: string[]) {
  const { start, side } = qrFrame(rows);
  const grid = Array.from({ length: side }, () => Array<number>(side).fill(0));
  const runs = qrPath(rows);
  assert.equal(runs.replace(/M\d+ \d+h\d+v1h-\d+z/g, ""), "");
  for (const [, x, y, width, back] of runs.matchAll(/M(\d+) (\d+)h(\d+)v1h-(\d+)z/g)) {
    assert.equal(width, back);
    for (let at = 0; at < +width; at++) grid[+y - start][+x + at - start] = 1;
  }
  return { grid, quiet: -start };
}

/** Reads a version 3, level L code (29 modules, one block of 55 data and 15
 * check bytes) the way a scanner does: patterns, format, mask, check bytes,
 * then its parts. Any damage fails it: nothing here is corrected. */
function read(code: number[][]) {
  const size = 29;
  assert.equal(code.length, size);
  const finder = ["1111111", "1000001", "1011101", "1011101", "1011101", "1000001", "1111111"];
  for (const [top, left] of [[0, 0], [0, size - 7], [size - 7, 0]])
    assert.deepEqual(code.slice(top, top + 7).map((row) => row.slice(left, left + 7).join("")), finder);
  for (let at = 8; at < size - 8; at++) {
    assert.equal(code[6][at], 1 - (at % 2), "timing row");
    assert.equal(code[at][6], 1 - (at % 2), "timing column");
  }
  // Both copies of the format say one thing: level L, and the mask.
  const first = [0, 1, 2, 3, 4, 5, 7, 8].map((x) => code[8][x]).concat([7, 5, 4, 3, 2, 1, 0].map((y) => code[y][8]));
  const second = [1, 2, 3, 4, 5, 6, 7].map((up) => code[size - up][8]).concat([8, 7, 6, 5, 4, 3, 2, 1].map((back) => code[8][size - back]));
  assert.deepEqual(first, second);
  const format = parseInt(first.join(""), 2) ^ 0x5412;
  let rest = format;
  for (let bit = 14; bit >= 10; bit--) if (rest & (1 << bit)) rest ^= 0x537 << (bit - 10);
  assert.equal(rest, 0, "the format's own check bits");
  assert.equal(format >> 13, 1, "level L");
  const masks: ((y: number, x: number) => boolean)[] = [
    (y, x) => (y + x) % 2 === 0,
    (y) => y % 2 === 0,
    (_, x) => x % 3 === 0,
    (y, x) => (y + x) % 3 === 0,
    (y, x) => (Math.floor(y / 2) + Math.floor(x / 3)) % 2 === 0,
    (y, x) => ((y * x) % 2) + ((y * x) % 3) === 0,
    (y, x) => (((y * x) % 2) + ((y * x) % 3)) % 2 === 0,
    (y, x) => (((y + x) % 2) + ((y * x) % 3)) % 2 === 0,
  ];
  const mask = masks[(format >> 10) & 7];
  const fixed = (y: number, x: number) =>
    y === 6 || x === 6 || (y < 9 && (x < 9 || x >= size - 8)) || (y >= size - 8 && x < 9) ||
    (y >= 20 && y <= 24 && x >= 20 && x <= 24);
  const bits: number[] = [];
  let up = true;
  for (let right = size - 1; right > 0; right -= 2, up = !up) {
    if (right === 6) right--;
    for (let step = 0; step < size; step++) {
      const y = up ? size - 1 - step : step;
      for (const x of [right, right - 1]) if (!fixed(y, x)) bits.push(code[y][x] ^ Number(mask(y, x)));
    }
  }
  const bytes = Array.from({ length: 70 }, (_, at) => parseInt(bits.slice(at * 8, at * 8 + 8).join(""), 2));
  const times = (a: number, b: number) => {
    let product = 0;
    for (; b; b >>= 1, a = (a << 1) ^ (a & 128 ? 0x11d : 0)) if (b & 1) product ^= a;
    return product;
  };
  for (let root = 1, power = 0; power < 15; power++, root = times(root, 2))
    assert.equal(bytes.reduce((sum, byte) => times(sum, root) ^ byte, 0), 0, `check byte ${power}`);
  const data = bytes.slice(0, 55).map((byte) => byte.toString(2).padStart(8, "0")).join("");
  let at = 0;
  const take = (count: number) => parseInt(data.slice(at, (at += count)), 2);
  let text = "";
  // Parts as text bytes, or digits packed three to ten bits, until the end mark.
  for (let kind = take(4); kind; kind = take(4)) {
    assert.ok(kind === 4 || kind === 1, `a part of kind ${kind}`);
    if (kind === 4) text += Buffer.from(Array.from({ length: take(8) }, () => take(8))).toString("utf8");
    else for (let left = take(10); left > 0; left -= 3) text += String(take([4, 7, 10][Math.min(left, 3) - 1])).padStart(Math.min(left, 3), "0");
  }
  return text;
}

test("the code beside the iPhone app is its App Store page, with room around it", () => {
  assert.equal(MOBILE_APPS.ios.url, store);
  const { grid, quiet } = drawn(IOS_APP_QR);
  assert.equal(quiet, 4);
  assert.equal(grid.length, 37);
  const inside = (at: number) => at >= quiet && at < grid.length - quiet;
  grid.forEach((row, y) => row.forEach((module, x) => {
    if (!inside(y) || !inside(x)) assert.equal(module, 0, `light at ${x}, ${y}`);
  }));
  const code = grid.slice(quiet, -quiet).map((row) => row.slice(quiet, -quiet));
  assert.equal(read(code), store);
  // One wrong module is noticed, so the reading above proves every one.
  const damaged = code.map((row) => [...row]);
  damaged[14][14] ^= 1;
  assert.throws(() => read(damaged), /check byte/);
});

test("a store button opens that store's page, and an app still to come opens nothing", async () => {
  const opened: string[] = [];
  const global = globalThis as { window?: unknown };
  const saved = global.window;
  global.window = { haarness: { openExternal: async (url: string) => void opened.push(url) } };
  try {
    await openStore(MOBILE_APPS.ios);
    assert.deepEqual(opened, ["https://apps.apple.com/app/pengby/id6824975500"]);
    await openStore({ platform: "Android", store: "Google Play", url: null });
    assert.equal(opened.length, 1);
  } finally {
    global.window = saved;
  }
});

test("Settings search leads to the iPhone app by what people call it", () => {
  const row = (section: string, name: string, keywords: string): SearchEntry =>
    ({ key: `${section}:${name}`, name, group: "Settings", icon: "settings", keywords: `${name} ${keywords}`, detail: `Settings › ${settingsTitles[section]}`, action() {} });
  const settings = [
    ...Object.entries(settingsTitles).map(([section, title]) => row(section, title, settingsKeywords[section])),
    ...settingsControls.map(([section, title, keywords]) => row(section, title, keywords)),
  ];
  const found = (query: string) => searchEntries(settings, query).map(({ key }) => key);
  for (const query of ["iphone", "ios", "ipad", "android", "app store", "qr", "scan", "Pengby for iPhone"])
    assert.equal(found(query)[0], "remote:Pengby for iPhone", query);
  // These are about reaching the computer as much as about the app.
  for (const query of ["mobile", "phone"]) {
    assert.match(found(query)[0], /^remote:/, query);
    assert.ok(found(query).includes("remote:Pengby for iPhone"), query);
  }
});
