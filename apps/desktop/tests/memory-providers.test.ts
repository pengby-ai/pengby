import assert from "node:assert/strict";
import test from "node:test";
import { memoryProviders } from "../src/renderer/memory-providers";

test("a memory is offered by the person's own extensions that have one", () => {
  const entries = [{ name: "team_notes", source: "a", enabled: true }, { name: "theme", source: "b", enabled: true }, { name: "wiki", source: "c", enabled: false }];
  assert.deepEqual(memoryProviders({ entries }, ["team_notes", "project_one"]), [{ name: "team_notes", on: false, missing: false }]);
  assert.deepEqual(memoryProviders({ entries, memory: { providers: ["wiki", "team_notes"] } }, ["team_notes", "wiki"]), [
    { name: "team_notes", on: true, missing: false },
    // Chosen before its extension was switched off: still there to let go.
    { name: "wiki", on: true, missing: true },
  ]);
  assert.deepEqual(memoryProviders(undefined, ["team_notes"]), []);
});
