import test, { after, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";

/**
 * `connectCloud` as the main process runs it. Only its surroundings are
 * replaced: Electron, and the runtime that would start the account bridge.
 */
type Request = { action: string; id?: string };
const bridge = {
  apiUrl: "",
  account: "acct-1",
  asked: [] as Request[],
  answer({ action, id }: Request) {
    if (action === "status") return { loggedIn: true, selectedAccountId: bridge.account, apiUrl: bridge.apiUrl };
    if (action === "workspace") return { id, title: "API work" };
    if (action === "workspace-attach")
      return { gatewayUrl: "https://gateway.example/ws/" + id, ticket: "ticket", expiresAt: "2999-01-01T00:00:00Z" };
    throw new Error("Unexpected request: " + action);
  },
};
const connections = new Map<string, unknown>();
Object.assign(globalThis, {
  cloudWorkspaceRuntime: {
    connections,
    invoke: async (_workspace: string, _trust: boolean, _args: string[], input: Request) => {
      bridge.asked.push(input);
      return { output: "", value: bridge.answer(input) };
    },
  },
});
const stub = (source: string) => "data:text/javascript," + encodeURIComponent(source);
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "electron")
      return { url: stub("export const app = { getPath: () => '/' }, shell = {};"), format: "module", shortCircuit: true };
    if (specifier === "./runtime" && context.parentURL?.includes("/src/main/account."))
      return {
        url: stub(
          "export const { connections, invoke } = globalThis.cloudWorkspaceRuntime; export const executable = async () => '', environment = () => ({});",
        ),
        format: "module",
        shortCircuit: true,
      };
    return next(specifier, context);
  },
});
const { connectCloud } = await import("../src/main/account");
hooks.deregister();

const real = globalThis.fetch;
const reached: string[] = [];
globalThis.fetch = async (input) => {
  reached.push(String(input instanceof Request ? input.url : input));
  return new Response(JSON.stringify({ name: "haarness", schemaVersion: "1", workspace: "/workspace", capabilities: [] }), {
    headers: { "Content-Type": "application/json" },
  });
};
after(() => {
  globalThis.fetch = real;
});
beforeEach(() => {
  bridge.account = "acct-1";
  bridge.asked = [];
  reached.length = 0;
  connections.clear();
});

const saved = (cloudApiUrl: string) => ({
  id: `cloud:${cloudApiUrl}:acct-1:w1`,
  cloudAccount: "acct-1",
  cloudApiUrl,
});

test("a Cloud workspace saved at either of production's addresses opens again at the other", async () => {
  for (const [now, before] of [
    ["https://pengby.com/", "https://haarness.ai/"],
    ["https://pengby.com/", "https://haarness.ai"],
    ["https://haarness.ai/", "https://pengby.com/"],
    ["https://pengby.com/", "https://pengby.com/"],
    ["https://cloud.example/", "https://cloud.example/"],
    ["http://127.0.0.1:18080/", "http://127.0.0.1:18080/"],
  ]) {
    bridge.apiUrl = now;
    const view = await connectCloud("w1", saved(before));
    // Its chats' drafts and layout are kept under the ID it was saved with;
    // the address it is saved with again is the one in use.
    assert.equal(view.id, saved(before).id);
    assert.equal(view.cloudApiUrl, now);
    assert.equal(view.cloudAccount, "acct-1");
    assert.equal(view.cloudWorkspace, "w1");
    assert.equal(view.label, "API work");
    assert.ok(connections.has(view.id));
    assert.ok(reached.pop()!.startsWith("https://gateway.example/ws/w1"));
  }
});

test("a Cloud workspace of another Cloud or another account is not looked for in this one", async () => {
  const refused = async (now: string, before: string) => {
    bridge.apiUrl = now;
    bridge.asked = [];
    await assert.rejects(connectCloud("w1", saved(before)), /Switch to this workspace’s Pengby account/, `${before} at ${now}`);
    assert.deepEqual(bridge.asked, [{ action: "status" }]);
  };
  for (const other of [
    "https://cloud.example",
    "https://staging.haarness.ai",
    "https://haarness.ai:8443",
    "https://pengby.com.example",
    "http://127.0.0.1:18080",
  ])
    for (const production of ["https://pengby.com/", "https://haarness.ai/"]) {
      await refused(production, other);
      await refused(other + "/", production);
    }
  bridge.account = "acct-2";
  await refused("https://pengby.com/", "https://haarness.ai/");
  await refused("https://pengby.com/", "https://pengby.com/");
  assert.deepEqual(reached, []);
  assert.equal(connections.size, 0);
});

test("a Cloud workspace opened for the first time is named by the address and account in use", async () => {
  bridge.apiUrl = "https://pengby.com/";
  const view = await connectCloud("w2");
  assert.equal(view.id, "cloud:https://pengby.com/:acct-1:w2");
  assert.equal(view.cloudApiUrl, "https://pengby.com/");
});
