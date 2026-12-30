import { test } from "node:test";
import assert from "node:assert/strict";
import { errorsKey, reloadFailure, settingsFileName } from "../src/renderer/config-errors";

test("a failed reload names each broken settings file", () => {
  const errors = [{ path: "/work/pengby.json", message: "invalid JSON: Expected colon on line 2 column 11" }];
  assert.deepEqual(reloadFailure({ error: "one sentence", errors }), errors);
  // An older server sends the sentence alone, and nothing breaks without one.
  assert.deepEqual(reloadFailure({ error: "one sentence" }), [{ message: "one sentence" }]);
  assert.deepEqual(reloadFailure({ error: "one sentence", errors: [null, {}] }), [{ message: "one sentence" }]);
  assert.deepEqual(reloadFailure(undefined), [{ message: "" }]);
});

test("a notice put away returns only for another problem", () => {
  const first = [{ path: "/work/pengby.json", message: "line 2" }];
  assert.equal(errorsKey([]), "");
  assert.equal(errorsKey(first), errorsKey([{ ...first[0] }]));
  assert.notEqual(errorsKey(first), errorsKey([{ ...first[0], message: "line 3" }]));
  assert.notEqual(errorsKey(first), errorsKey([{ ...first[0], path: "/home/pengby.json" }]));
});

test("a settings file goes by its own name", () => {
  assert.equal(settingsFileName("/work/.pengby/pengby.json"), "pengby.json");
  assert.equal(settingsFileName("C:\\Users\\sam\\haarness.jsonc"), "haarness.jsonc");
});
