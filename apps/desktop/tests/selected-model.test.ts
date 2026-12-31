import test from "node:test";
import assert from "node:assert/strict";
import type { ProviderInfo } from "@haarness/sdk";
import { createModelShare, SELECTED_MODEL } from "../src/renderer/selected-model";

const server = (id: string, extra: { remote?: boolean; capabilities?: string[] } = {}) => ({
  id,
  remote: extra.remote ?? false,
  info: { capabilities: extra.capabilities ?? [SELECTED_MODEL] },
});
const providers = [
  { id: "openai", name: "OpenAI", authenticated: true, models: [{ id: "gpt-a" }, { id: "gpt-b" }] },
  { id: "gemini", name: "Gemini", authenticated: false, models: [{ id: "gemini-a" }] },
] as unknown as ProviderInfo[];
const key = (provider: string, model: string) => ({ provider, model });

/** Servers that keep a model each, and what they were asked. */
function hosts(kept: Record<string, unknown> = {}) {
  const calls: unknown[][] = [];
  const share = createModelShare(async (id, method, args) => {
    calls.push([id, method, ...args]);
    if (method === "setModelPreference") kept[id] = args[0];
    return { preference: kept[id] ?? null };
  });
  return { calls, kept, share };
}

test("a picked model goes to the server it was picked on, the last pick last", async () => {
  const { calls, kept, share } = hosts();
  void share.picked(server("a"), key("openai", "gpt-a"));
  await share.picked(server("a", { remote: true }), key("openai", "gpt-b"));
  assert.equal(calls.length, 2);
  assert.deepEqual(kept.a, key("openai", "gpt-b"));
});

test("a server that keeps no model is not asked", async () => {
  const { calls, share } = hosts();
  await share.picked(server("old", { capabilities: ["rest"] }), key("openai", "gpt-a"));
  await share.picked(null, key("openai", "gpt-a"));
  await share.offer(server("old", { capabilities: [] }), providers, [key("openai", "gpt-a")]);
  assert.deepEqual(calls, []);
});

test("a failure is swallowed, and the next pick still goes", async () => {
  let fail = true;
  const kept: unknown[] = [];
  const share = createModelShare(async (_, __, args) => {
    if (fail) throw new Error("gone");
    kept.push(args[0]);
  });
  await share.picked(server("a"), key("openai", "gpt-a"));
  fail = false;
  await share.picked(server("a"), key("openai", "gpt-b"));
  assert.deepEqual(kept, [key("openai", "gpt-b")]);
});

test("this computer's server is offered the last listed pick once, and keeps one it has", async () => {
  const recent = [key("gemini", "gemini-a"), key("openai", "retired"), key("openai", "gpt-b"), key("openai", "gpt-a")];
  const { calls, kept, share } = hosts({ phone: key("openai", "gpt-a") });
  // The providers' lists are not in yet: asked again once they are.
  await share.offer(server("mine"), [], recent);
  assert.deepEqual(calls, []);
  await share.offer(server("mine"), providers, recent);
  assert.deepEqual(kept.mine, key("openai", "gpt-b"));
  await share.offer(server("mine"), providers, recent);
  assert.equal(calls.length, 2);
  await share.offer(server("phone"), providers, recent);
  assert.deepEqual(kept.phone, key("openai", "gpt-a"));
  await share.offer(server("elsewhere", { remote: true }), providers, recent);
  assert.equal(kept.elsewhere, undefined);
});

test("a project opened meanwhile gets neither the pick nor the offer of the one before", async () => {
  const last = key("openai", "gpt-a");
  for (const act of ["picked", "offer"] as const) {
    const calls: unknown[][] = [];
    let answer!: () => void;
    const slow = new Promise<void>((resolve) => (answer = resolve));
    const share = createModelShare(async (id, method) => {
      calls.push([id, method]);
      await slow;
      return { preference: null };
    });
    // The app's store keeps one object for whichever connection is open, and
    // changes what is in it.
    const open = server("a");
    void share.picked(server("busy"), last);
    const done = act === "picked" ? share.picked(open, last) : share.offer(open, providers, [last]);
    Object.assign(open, server("b"));
    answer();
    await done;
    assert.deepEqual([...new Set(calls.map(([id]) => id))], ["busy", "a"], act);
    assert.deepEqual(calls.at(-1), ["a", "setModelPreference"]);
  }
});
