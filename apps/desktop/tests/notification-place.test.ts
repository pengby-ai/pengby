import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";

// Where notifications sit is declared in overlay.css alone: 16px under the
// lowest of the bars on screen at the window's top, each of which names itself
// as an anchor. These tests work that declaration out for the bars each screen
// has; links.spec.ts measures the same in the app.

const renderer = new URL("../src/renderer/", import.meta.url);
const read = (name: string) => readFileSync(new URL(name, renderer), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const overlay = read("overlay.css");

/** The declarations of every rule outside an at-rule whose selector list holds `selector`. */
function rule(selector: string, css = overlay) {
  const found: Record<string, string> = {};
  for (const [, selectors, body] of css.matchAll(/(?:^|\})\s*([^{}@]+?)\s*\{([^{}]*)(?=\})/g))
    if (selectors.split(/,\s*(?![^(]*\))/).some((item) => item.trim() === selector))
      for (const [, name, value] of body.matchAll(/([\w-]+)\s*:\s*([^;]+);/g)) found[name] = value.replace(/\s+/g, " ").trim();
  return found;
}

const tokens = rule(":root", read("theme.css"));
const theme = Object.fromEntries(
  [...read("theme.css").matchAll(/(--[\w-]+):\s*(\d+)px;/g)].map(([, name, value]) => [name, Number(value)]),
);

type Screen = { width?: number; within?: number; native?: number; bars?: Record<string, number> };

/** A length in px, worked out for a screen: `bars` holds the edge of each bar
 * on it that the declaration asks for, mostly its bottom one. */
function length(value: string, { width = 1440, within = width, native = 0, bars = {} }: Screen = {}) {
  const anchors = Object.fromEntries(
    Object.entries(bars).map(([selector, bottom]) => {
      const name = rule(selector)["anchor-name"];
      assert.ok(name, `${selector} is not an anchor`);
      return [name, bottom];
    }),
  );
  const script = value
    .replace(/anchor\((--[\w-]+) (?:bottom|start), 0px\)/g, (_, name) => String(anchors[name] ?? 0))
    .replace(/var\(--native-inline-end, 0px\)/g, String(native))
    .replace(/var\((--[\w-]+)\)/g, (_, name) => String(theme[name]))
    .replace(/100vw/g, String(width))
    .replace(/100%/g, String(within))
    .replace(/(\d)px/g, "$1")
    .replace(/\bcalc\(/g, "(")
    .replace(/\b(min|max)\(/g, "Math.$1(");
  assert.match(script, /^(?:Math\.(?:min|max)|[\d\s.,()+*/-])+$/, script);
  return new Function(`return ${script}`)() as number;
}

const column = rule(".notifications");
const top = (bars: Record<string, number> = {}) => length(column.top, { bars });
// The title bar is 46px, with a hairline under it, and the bars below it 36px.
const BAR = 46 + 1 + 36;

test("with the title bar alone, an empty new chat's notifications sit right under it", () => {
  assert.equal(theme["--titlebar"], 46);
  assert.equal(tokens["--titlebar"], "46px");
  assert.equal(top(), 46 + 16);
  assert.equal(length(column["inset-inline-end"]), 16);
});

test("notifications sit under the chat's bar, and under its search or its history row while one shows", () => {
  assert.equal(top({ ".session-bar": BAR }), BAR + 16);
  assert.equal(top({ ".session-bar": BAR, ".conversation-find": BAR + 47 }), BAR + 47 + 16);
  // So do the rows that redo an undone turn or restore an archived chat.
  assert.equal(top({ ".session-bar": BAR, ".conversation-history-notice": BAR + 42 }), BAR + 42 + 16);
});

test("notifications sit under the side chat's tabs, the side panel's tabs and the panel's own controls", () => {
  assert.equal(top({ ".session-bar": BAR, ".side-chat-header": BAR }), BAR + 16);
  assert.equal(top({ ".session-bar": BAR, ".dock-tabs": BAR }), BAR + 16);
  // An expanded side panel over an empty chat has no chat bar beside it.
  assert.equal(top({ ".dock-tabs": BAR }), BAR + 16);
  for (const controls of [".panel-toolbar", ".pull-line", ".swarm-stop-all", ".follow-up-add", ".conversation-context > header"])
    assert.equal(top({ ".dock-tabs": BAR, [controls]: BAR + 36 }), BAR + 36 + 16, controls);
  // A toolbar that wraps onto a second row is cleared whole.
  assert.equal(top({ ".dock-tabs": BAR, ".panel-toolbar": BAR + 68 }), BAR + 68 + 16);
});

test("beside the browser, notifications move in from it and its own rows do not lower them", () => {
  const native = 530;
  assert.equal(length(column["inset-inline-end"], { native }), 530 + 16);
  assert.equal(length(column["max-width"], { native }), 400);
  assert.deepEqual(rule(".browser-toolbar"), {});
  // Expanded or laid over the chat it leaves no room beside it, so its rows count.
  for (const over of [".dock-expanded", ".dock-over"]) assert.match(overlay, new RegExp(`\\.workbench:is\\([^)]*\\${over}[^)]*\\) \\.browser-toolbar`));
  assert.equal(top({ ".dock-tabs": BAR, ".workbench:is(.dock-expanded, .dock-over) .browser-toolbar": BAR + 76 }), BAR + 76 + 16);
});

test("only bars at the window's top place notifications: never the message box or the terminal", () => {
  const used = new Set([...overlay.matchAll(/anchor\((--[\w-]+)/g)].map(([, name]) => name));
  const files = readdirSync(renderer, { recursive: true }).map(String);
  const named = new Map<string, string>();
  for (const file of files.filter((name) => name.endsWith(".css")))
    for (const [, selectors, name] of read(file).matchAll(/([^{}]+)\{[^{}]*anchor-name:\s*(--[\w-]+)/g))
      named.set(name, (named.get(name) ?? "") + selectors);
  // Every anchor is used, and every one used is named.
  assert.deepEqual([...used].sort(), [...named.keys()].sort());
  assert.doesNotMatch([...named.values()].join(), /composer|terminal/);
  // A bar renamed in the markup would no longer be cleared, without a word.
  const markup = files.filter((name) => name.endsWith(".tsx")).map(read).join("\n");
  for (const [, name] of [...named.values()].join().matchAll(/\.([\w-]+)/g))
    assert.match(markup, new RegExp(`["'\`\\s]${name}["'\`\\s]`), name);
  // Nor does anything else move them: one position, with no transition of its own.
  assert.equal(column.bottom, "var(--s4)");
  assert.equal(column.transition, undefined);
});

test("right to left, notifications take the top left: no physical side is named", () => {
  for (const place of [column, rule("dialog .notifications")]) {
    assert.ok(place["inset-inline-end"]);
    for (const side of ["left", "right", "inset", "inset-inline"]) assert.equal(place[side], undefined, side);
  }
  assert.doesNotMatch(overlay, /\[dir="rtl"\][^{]*\.(?:notifications|toast)\b/);
});

test("in Settings, notifications sit in the dialog's title row, beside its close button and off the pane's controls", () => {
  const dialog = rule("dialog .notifications");
  assert.equal(dialog.position, "absolute");
  // A 36px toast, centred in a row 65px tall on the close button's own middle (20px and half of 28px).
  assert.equal(length(dialog.top) + 36 / 2, 20 + 28 / 2);
  // The close button's near side is 46px in from the dialog's end; they stop 8px short of it.
  assert.match(dialog["inset-inline-end"], /anchor\(--settings-close start/);
  assert.equal(length(dialog["inset-inline-end"], { bars: { ".settings-main > header > .icon-button": 46 } }), 46 + 8);
  // A dialog at its full 1040px, in a 900px window, and in one zoomed far in.
  assert.equal(length(dialog["max-width"], { within: 1040 }), 400);
  assert.equal(length(dialog["max-width"], { within: 868 }), 400);
  assert.equal(length(dialog["max-width"], { within: 320 }), 240);
  // The header and the close button are one row (Settings.tsx), and only Settings has notifications of its own.
  assert.match(read("Settings.tsx"), /<div class="settings-main">\s*<header>[\s\S]*?icon="close"[\s\S]*?<\/header>/);
});

test("notifications keep inside a narrow window, and a tall settings notice shortens", () => {
  assert.equal(length(column["max-width"], { width: 1440 }), 400);
  assert.equal(length(column["max-width"], { width: 900 }), 400);
  assert.equal(length(column["max-width"], { width: 380 }), 348);
  assert.equal(column["flex-direction"], "column");
  const notice = rule(".notifications > .config-notice");
  assert.equal(notice["flex-shrink"], "1");
  assert.equal(notice.overflow, "auto");
});

test("clicks pass through a toast and the empty column, never through a notice with buttons", () => {
  assert.equal(column["pointer-events"], "none");
  assert.equal(rule(".notifications > *")["pointer-events"], "auto");
  assert.equal(rule(".notifications > .toast")["pointer-events"], "none");
  for (const notice of [".error-banner", ".notifications > .config-notice"])
    assert.equal(rule(notice)["pointer-events"], undefined, notice);
});

test("notifications come down into place, and not at all with reduced motion", () => {
  assert.match(rule(".notifications > *").animation, /^fade-down /);
  const base = read("base.css");
  assert.match(base, /@keyframes fade-down \{\s*from \{\s*opacity: 0;\s*transform: translateY\(-4px\);/);
  assert.match(base, /prefers-reduced-motion: reduce\) \{[^}]*animation: none !important/);
});
