import assert from "node:assert/strict";
import test from "node:test";
import { haarnessFailure, projectProblem } from "../src/core/ui";

// Chrome updates the extension on its own: it may be newer than the bridge it talks to.
test("a bridge from when Pengby was Haarness is understood as today's is", () => {
  for (const [said, shown] of [
    ["This Haarness server is not connected.", "This project is not connected."],
    ["Haarness did not answer in time", "Pengby did not answer."],
    ["Haarness is not reachable", "Pengby is not reachable."],
  ] as const) {
    assert.deepEqual(haarnessFailure(said), { ok: false, error: shown });
  }
  assert.equal(
    projectProblem("restart this project's Haarness server"),
    "Restart this project's Pengby server.",
  );
  assert.equal(
    projectProblem("this project's Haarness server does not accept Chrome; restart it without --anonymous"),
    "This project's Pengby server does not accept Chrome. Restart it without --anonymous.",
  );
  // What it has no words for is shown as it came.
  assert.equal(projectProblem("Haarness: port 4096 is closed"), "Haarness: port 4096 is closed");
});
