import test from "node:test";
import assert from "node:assert/strict";
import { observation, pageText, type PageText } from "../src/observation";

const seen = (text: string, url = "https://shop.test/cart", length = text.length): PageText => ({ url, text, length, loading: false });

test("a click that changes nothing says so without repeating the page", () => {
  const page = seen("Menu\nHome\nCart is empty");
  assert.deepEqual(observation(page, page), { text: "", truncated: false, changed: false });
  // Only the space between lines moved.
  assert.deepEqual(observation(page, seen("Menu\n\n  Home\nCart  is empty\n")), { text: "", truncated: false, changed: false });
  // A jump to a heading of the same page is not a navigation.
  assert.equal(observation(page, seen(page.text, page.url + "#total")).changed, false);
});

test("a click reports the lines it added and removed, however much page surrounds them", () => {
  const chrome = Array.from({ length: 400 }, (_, index) => `Sidebar entry ${index}`).join("\n");
  const result = observation(seen(`${chrome}\n12\nReply\nReply`), seen(`Rate limit exceeded. Wait 8 minutes.\n${chrome}\n13\nReply\nReply\nReply`));
  assert.deepEqual(result, {
    text: "Rate limit exceeded. Wait 8 minutes.\n13\nReply",
    truncated: false,
    changed: true,
    added: ["Rate limit exceeded. Wait 8 minutes.", "13", "Reply"],
    removed: ["12"],
  });
  // The same lines in another order are a change with nothing new to read.
  assert.deepEqual(observation(seen("A\nB"), seen("B\nA")), { text: "", truncated: false, changed: true, added: [] });
});

test("a navigation gives the start of the new page, even at the same address", () => {
  const next = seen("Order placed\n" + "x".repeat(9_000), "https://shop.test/done");
  const moved = observation(seen("Cart"), next);
  assert.deepEqual([moved.navigated, moved.changed, moved.truncated, moved.text.length], [true, true, true, 4_000]);
  assert.ok(moved.text.startsWith("Order placed"));
  assert.equal(observation(seen("Cart"), seen("Cart"), true).navigated, true);
  // Without a look from before, the page's start is all there is to say.
  assert.deepEqual(observation(undefined, seen("Cart")), { text: "Cart", truncated: false });
});

test("long additions are cut and marked, and so is a page too long to compare whole", () => {
  const long = observation(seen("a"), seen("a\n" + Array.from({ length: 300 }, (_, index) => `${index} ${"y".repeat(80)}`).join("\n")));
  assert.equal(long.truncated, true);
  assert.ok(long.text.length < 2_200, String(long.text.length));
  assert.deepEqual(observation(seen("a", undefined, 300_000), seen("a", undefined, 300_000)), { text: "", truncated: true, changed: false });
  // The part past the limit changed: that much is known, and no more.
  assert.deepEqual(observation(seen("a", undefined, 300_000), seen("a", undefined, 300_009)), { text: "", truncated: true, changed: true, added: [] });
});

test("only a whole answer from the page counts as its text", () => {
  assert.equal(pageText({ text: "Thanks", truncated: false }), undefined);
  assert.equal(pageText(null), undefined);
  assert.deepEqual(pageText({ url: "u", text: "ab" }), { url: "u", text: "ab", length: 2, loading: false });
});
