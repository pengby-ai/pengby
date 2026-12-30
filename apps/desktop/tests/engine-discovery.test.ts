import { test } from "node:test";
import assert from "node:assert/strict";
import type { EngineInfo } from "@haarness/sdk";
import { readAcknowledged, unseenEngines, withAcknowledged } from "../src/renderer/engine-discovery";
import { firstEngine } from "../src/renderer/engines";

const engine = (id: string, more: Partial<EngineInfo> = {}) =>
  ({ id, name: id, available: true, enabled: true, autoEnabled: true, authStatus: "authenticated", ...more }) as EngineInfo;
const ids = (engines: EngineInfo[]) => engines.map((item) => item.id);

test("only an engine that came on by itself, is here and was not seen is news", () => {
  const engines = [
    engine("codex"),
    engine("claude-code"),
    engine("gone", { available: false }),
    engine("chosen", { autoEnabled: false }),
    // From a server that says nothing of it.
    engine("older", { autoEnabled: undefined }),
  ];
  assert.deepEqual(ids(unseenEngines(engines, [])), ["codex", "claude-code"]);
  assert.deepEqual(ids(unseenEngines(engines, ["codex"])), ["claude-code"]);
  assert.deepEqual(ids(unseenEngines(engines, ["codex", "claude-code"])), []);
});

test("what was seen is kept per server, once each, and added to", () => {
  const first = withAcknowledged({}, "local", ["codex"]);
  const both = withAcknowledged(first, "local", ["codex", "claude-code"]);
  assert.deepEqual(both, { local: ["codex", "claude-code"] });
  assert.deepEqual(withAcknowledged(both, "studio", ["codex"]), { local: ["codex", "claude-code"], studio: ["codex"] });
  assert.deepEqual(first, { local: ["codex"] });
});

test("a record that does not read as one counts as nothing seen", () => {
  for (const stored of [null, undefined, "codex", 3, ["codex"]]) assert.deepEqual(readAcknowledged(stored), {});
  assert.deepEqual(readAcknowledged({ local: ["codex", 4, null], studio: "codex" }), { local: ["codex"] });
});

test("a new chat with nothing else to answer it starts on an engine known to be signed in", () => {
  const unsure = engine("unsure", { authStatus: "unknown" });
  const out = engine("out", { authStatus: "signed_out" });
  assert.equal(firstEngine([out, unsure, engine("codex")])?.id, "codex");
  assert.equal(firstEngine([out, unsure])?.id, "unsure");
  assert.equal(firstEngine([out])?.id, "out");
  assert.equal(firstEngine([]), undefined);
});
