import assert from "node:assert/strict";
import test from "node:test";
import type { McpServerInfo } from "@haarness/sdk";
import { canRest, keepsRunning, noteResting, restingState, setKeepRunning } from "../src/renderer/mcp-rest";

const server = (more: Partial<McpServerInfo> = {}) => ({ name: "tides", transport: "stdio", keepAlive: false, ...more }) as McpServerInfo;
const saves = (answer: () => Promise<unknown>) => {
  const calls: unknown[][] = [];
  (globalThis as { window?: unknown }).window = { haarness: { native: (...values: unknown[]) => (calls.push(values), answer()) } };
  return calls;
};

test("only a program on the computer rests, on a Pengby that says so", () => {
  assert.ok(canRest(server()));
  assert.ok(!canRest(server({ transport: "http" })));
  assert.ok(!canRest(server({ keepAlive: undefined })));
  assert.equal(restingState(server({ process: "idle" })), "Resting");
  assert.equal(restingState(server({ process: "running" })), "Running");
  assert.equal(restingState(server()), undefined);
});

test("keeping a server running shows at once and holds until the server agrees", async () => {
  const calls = saves(async () => ({}));
  await setKeepRunning("one", "tides", true);
  assert.deepEqual(calls, [["one", { action: "asset", kind: "mcp", input: { action: "edit", name: "tides", keepAlive: true } }]]);
  assert.equal(keepsRunning("one", server()), true, "the server has not read its settings again yet");
  assert.equal(keepsRunning("two", server()), false, "another project has its own");
  noteResting("one", [server()]);
  assert.equal(keepsRunning("one", server()), true);
  noteResting("one", [server({ keepAlive: true })]);
  assert.equal(keepsRunning("one", server()), false, "from here on the server's word counts");
});

test("a choice that was not saved goes back", async () => {
  saves(async () => Promise.reject(new Error("read-only")));
  await assert.rejects(setKeepRunning("one", "tides", true), /read-only/);
  assert.equal(keepsRunning("one", server()), false);
});
