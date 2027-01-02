import { test } from "node:test";
import assert from "node:assert/strict";

// Floating layers are placed against a window and a document root.
const properties = new Map<string, string>();
Object.assign(globalThis, {
  window: { innerWidth: 1200, innerHeight: 900 },
  document: {
    documentElement: {
      dir: "ltr",
      style: {
        setProperty: (name: string, value: string) => properties.set(name, value),
        removeProperty: (name: string) => properties.delete(name),
      },
    },
  },
});
const { floatingBox, floatingSpan, frameTop, onNativeArea, setNativeArea } = await import("../src/renderer/native-area");
const rect = (left: number, width: number, top = 40, height = 28) =>
  ({ left, right: left + width, top, bottom: top + height, width, height, x: left, y: top }) as DOMRect;

test("layers use the whole window when no browser is drawn", () => {
  setNativeArea(undefined);
  assert.deepEqual(floatingBox(rect(700, 120), 360), { width: 360, left: 700 });
  assert.equal(properties.has("--native-inline-end"), false);
});

test("a picker beside the browser stays clear of it", () => {
  setNativeArea(rect(760, 440, 40, 800));
  assert.equal(properties.get("--native-inline-end"), "440px");
  // The model picker sits near the chat column's end and would run under the page.
  const box = floatingBox(rect(620, 120), 360, 260);
  assert.equal(box.width, 360);
  assert.equal(box.left + box.width <= 760 - 8, true);
  assert.equal(box.left, 760 - 8 - 360);
});

test("a narrow column shrinks the layer before giving up on it", () => {
  setNativeArea(rect(300, 900, 40, 800));
  assert.deepEqual(floatingBox(rect(40, 120), 360, 260), { width: 284, left: 8 });
  // Too narrow even for the minimum: fall back to the window and let the page freeze.
  setNativeArea(rect(200, 1000, 40, 800));
  assert.deepEqual(floatingBox(rect(40, 120), 360, 260), { width: 360, left: 40 });
});

test("anchors over or after the browser use their own side", () => {
  setNativeArea(rect(200, 500, 40, 800));
  assert.deepEqual(floatingSpan(rect(800, 100)), { start: 700, end: 1200 });
  assert.deepEqual(floatingSpan(rect(400, 100)), { start: 0, end: 1200 });
});

test("right-to-left windows measure notifications from the left edge", () => {
  (document.documentElement as { dir: string }).dir = "rtl";
  setNativeArea(rect(0, 440, 40, 800));
  assert.equal(properties.get("--native-inline-end"), "440px");
  (document.documentElement as { dir: string }).dir = "ltr";
});

// Settings is a modal at most 1040x760 in the middle of a larger window: in a
// 1200x900 one, [80, 1120] across and [70, 830] down. Placed against the
// window, a list or menu opened near its edges hung over what it covers.
const settings = { left: 80, right: 1120, top: 70, bottom: 830 };

test("a layer opened in a dialog keeps 8px inside the dialog's box", () => {
  setNativeArea(undefined);
  // A 200px select at the panel's end: its 240px list ends where the select ends, inside.
  assert.deepEqual(floatingBox(rect(896, 200), 240, 240, settings), { width: 240, left: 1096 - 240 });
  assert.deepEqual(floatingBox(rect(1000, 100), 240, 240, settings), { width: 240, left: 1100 - 240 });
  // A control nearer the edge than 8px: the list keeps 8px in.
  assert.deepEqual(floatingBox(rect(1040, 76), 240, 240, settings), { width: 240, left: 1120 - 8 - 240 });
  assert.deepEqual(floatingBox(rect(896, 200), 240, 240), { width: 240, left: 896 });
  // A searchable list shrinks to its minimum before leaving the dialog.
  assert.deepEqual(floatingBox(rect(100, 200), 1100, 260, settings), { width: 1024, left: 88 });
  // A dialog narrower than the layer's minimum: placed against the window, as before.
  assert.deepEqual(floatingBox(rect(500, 120), 360, 260, { left: 450, right: 690, top: 70, bottom: 830 }), { width: 360, left: 500 });
});

test("in a dialog a layer opens below or above its anchor where it fits inside, and a list may shorten to stay there", () => {
  // Room below in the dialog: below, as in the window.
  assert.deepEqual(frameTop(rect(600, 200, 300, 30), 300, 6, settings), { top: 336 });
  // Near the dialog's bottom the window has room below, the dialog only above.
  assert.deepEqual(frameTop(rect(600, 200, 700, 30), 300, 6, settings), { top: 394 });
  // Neither side holds it whole: a list shortens to the larger room, while five rows still show.
  assert.deepEqual(frameTop(rect(600, 200, 420, 30), 420, 6, settings, 200), { top: 456, height: 366 });
  assert.deepEqual(frameTop(rect(600, 200, 700, 30), 700, 6, settings, 200), { top: 70 + 8, height: 616 });
  // Too little room, a menu that cannot scroll, or no dialog: placed against the window.
  assert.equal(frameTop(rect(600, 200, 420, 30), 420, 6, settings), undefined);
  assert.equal(frameTop(rect(600, 200, 100, 30), 300, 6, { left: 0, right: 1200, top: 60, bottom: 260 }, 200), undefined);
  assert.equal(frameTop(rect(600, 200, 300, 30), 300, 6), undefined);
});

test("notifications sit beside the browser only where their whole column fits there", () => {
  const end = () => properties.get("--native-inline-end");
  // 432px beside it: the 400px column and 16px on each side.
  setNativeArea(rect(432, 768, 40, 800));
  assert.equal(end(), "768px");
  // An expanded browser leaves the sidebar alone, or nothing: the window's corner.
  setNativeArea(rect(431, 769, 40, 800));
  assert.equal(end(), undefined);
  setNativeArea(rect(0, 1200, 40, 800));
  assert.equal(end(), undefined);
  // The same right to left, where the browser draws from the left edge.
  (document.documentElement as { dir: string }).dir = "rtl";
  setNativeArea(rect(0, 768, 40, 800));
  assert.equal(end(), "768px");
  setNativeArea(rect(0, 942, 40, 800));
  assert.equal(end(), undefined);
  (document.documentElement as { dir: string }).dir = "ltr";
});

test("another interface direction measures the browser from the window's other side", () => {
  const drawn = rect(700, 500, 40, 800);
  setNativeArea(drawn);
  assert.equal(properties.get("--native-inline-end"), "500px");
  // BrowserPanel reports again once `dir` changes, here before the panel moved.
  (document.documentElement as { dir: string }).dir = "rtl";
  setNativeArea(rect(0, 500, 40, 800));
  assert.equal(properties.get("--native-inline-end"), "500px");
  (document.documentElement as { dir: string }).dir = "ltr";
  setNativeArea(undefined);
  assert.equal(properties.has("--native-inline-end"), false);
});

test("a change in where the browser draws is announced once", () => {
  let calls = 0;
  const stop = onNativeArea(() => calls++);
  setNativeArea(undefined);
  setNativeArea(rect(760, 440, 40, 800));
  setNativeArea(rect(760, 440, 40, 800));
  setNativeArea(undefined);
  stop();
  setNativeArea(rect(760, 440, 40, 800));
  setNativeArea(undefined);
  assert.equal(calls, 2);
});
