import assert from "node:assert/strict";
import test, { after, before } from "node:test";
import { fileURLToPath } from "node:url";
import type * as T from "@haarness/sdk";
import { createServer, type ViteDevServer } from "vite";
import solid from "vite-plugin-solid";
import type { ModelOption } from "../src/renderer/provider-model-options";

// The picker's rows, built as the app builds them, so that a row's marks are
// the ones it draws. The picker itself is opened in e2e/cloud-pass.spec.ts.
let vite: ViteDevServer;
let options: (providers: T.ProviderInfo[]) => ModelOption[];
let withUnlisted: (options: ModelOption[], providers: T.ProviderInfo[], value: string) => ModelOption[];
/** The mark an icon draws: a maker's, or Pengby Cloud's own `generic` one. */
let mark: (icon?: ModelOption["icon"]) => string | undefined;

before(async () => {
  vite = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("..", import.meta.url)),
    logLevel: "error",
    appType: "custom",
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
    ssr: { noExternal: ["lucide-solid"] },
    plugins: [solid({ ssr: true, solid: { hydratable: false } })],
  });
  const module = await vite.ssrLoadModule("/src/renderer/provider-model-options.tsx");
  const { renderToString } = await vite.ssrLoadModule("solid-js/web");
  options = module.providerModelOptions;
  withUnlisted = module.withUnlistedModel;
  mark = (icon) => icon && /data-provider-icon="([^"]+)"/.exec(renderToString(icon))?.[1];
});
after(() => vite.close());

const model = (id: string, more: Partial<T.ModelInfo> = {}): T.ModelInfo => ({
  id, displayName: id, images: false, reasoning: false, tools: true, reasoningEfforts: [], ...more,
});
const included = (id: string, passRank?: number, more: Partial<T.ModelInfo> = {}) =>
  model(id, { includedInPlan: true, passModel: true, passRank, zdr: true, region: "us_eu", ...more });
const extra = (id: string) => model(id, { includedInPlan: false });
const provider = (id: string, name: string, models: T.ModelInfo[]): T.ProviderInfo => ({ id, name, authenticated: true, models });
const cloud = (...models: T.ModelInfo[]) => provider("haarness", "Pengby Cloud", models);
const openai = provider("openai", "OpenAI", [model("gpt-6-astra")]);
const read = (rows: ModelOption[]) => rows.map((row) => [row.value, row.group, row.tag]);

test("on a Pass, the models it includes come first in its order, the rest as Extra usage", () => {
  const rows = options([
    openai,
    cloud(
      // Recommended, so first, though another ranks higher.
      included("z-ai/glm-5.3", 2),
      extra("anthropic/claude-opus-5.6"),
      included("qwen/qwen4-coder"),
      included("deepseek/deepseek-v4-pro", 5, { region: "global" }),
      included("deepseek/deepseek-v4.1-flash", 1),
      extra("openai/gpt-6.1-sol"),
    ),
  ]);
  const pass = "Included in your Pass", rest = "Pengby Cloud · Extra usage";
  assert.deepEqual(read(rows), [
    ["openai/gpt-6-astra", "OpenAI", undefined],
    ["haarness/z-ai/glm-5.3", pass, "Included"],
    ["haarness/deepseek/deepseek-v4.1-flash", pass, "Included"],
    ["haarness/deepseek/deepseek-v4-pro", pass, "Included"],
    ["haarness/qwen/qwen4-coder", pass, "Included"],
    ["haarness/anthropic/claude-opus-5.6", rest, "Extra usage"],
    ["haarness/openai/gpt-6.1-sol", rest, "Extra usage"],
  ]);
  assert.deepEqual(rows.map((row) => row.hint), [undefined, undefined, undefined, "Global region", undefined, undefined, undefined]);
  // Each row and the closed picker show the maker; the groups are Cloud's.
  assert.deepEqual(rows.map((row) => mark(row.icon)), [undefined, "zai", "deepseek", "deepseek", "qwen", "anthropic", "openai"]);
  assert.deepEqual(rows.map((row) => mark(row.triggerIcon)), ["openai", "zai", "deepseek", "deepseek", "qwen", "anthropic", "openai"]);
  assert.deepEqual([...new Set(rows.slice(1).map((row) => mark(row.groupIcon)))], ["generic"]);
});

test("a first model the Pass leaves out does not lead its group", () => {
  const rows = options([cloud(extra("openai/gpt-6.1-sol"), included("z-ai/glm-5.3", 2), included("minimax/minimax-m3", 1))]);
  assert.deepEqual(rows.map((row) => row.value), [
    "haarness/minimax/minimax-m3",
    "haarness/z-ai/glm-5.3",
    "haarness/openai/gpt-6.1-sol",
  ]);
});

test("away from a Pass, Cloud's models are one group in the server's order", () => {
  // A plan that pays for all of them has nothing to say of each.
  const all = options([cloud(included("z-ai/glm-5.3", 2), model("openai/gpt-6.1-sol", { includedInPlan: true }), included("minimax/minimax-m3", 1))]);
  assert.deepEqual(read(all), [
    ["haarness/z-ai/glm-5.3", "Pengby Cloud", undefined],
    ["haarness/openai/gpt-6.1-sol", "Pengby Cloud", undefined],
    ["haarness/minimax/minimax-m3", "Pengby Cloud", undefined],
  ]);
  // Without a plan, a quiet word on those a Pass would include. An unpaid
  // account's list may say no model is covered, or nothing of it.
  for (const includedInPlan of [undefined, false]) {
    const free = options([cloud(included("xiaomi/mimo-v3", 1, { includedInPlan }), model("openai/gpt-6.1-sol", { includedInPlan }))]);
    assert.deepEqual(read(free), [
      ["haarness/xiaomi/mimo-v3", "Pengby Cloud", "Pass"],
      ["haarness/openai/gpt-6.1-sol", "Pengby Cloud", undefined],
    ]);
    assert.deepEqual(free.map((row) => mark(row.icon)), ["xiaomi", "openai"]);
  }
});

test("a Cloud model never shows a gateway's mark; a provider of the person's own keeps its own", () => {
  const rows = options([
    cloud(model("openrouter/auto"), model("acme/tern-1")),
    provider("openrouter", "OpenRouter", [model("z-ai/glm-5.3")]),
  ]);
  assert.deepEqual(rows.map((row) => [mark(row.icon), mark(row.triggerIcon), mark(row.groupIcon)]), [
    ["generic", "generic", "generic"],
    ["generic", "generic", "generic"],
    [undefined, "openrouter", "openrouter"],
  ]);
});

test("a chat's model that Cloud no longer lists leads Cloud's rows, also on a Pass", () => {
  const providers = [openai, cloud(included("z-ai/glm-5.3", 2), extra("openai/gpt-6.1-sol"))];
  const rows = withUnlisted(options(providers), providers, "haarness/stepfun/step-3");
  assert.deepEqual(read(rows).slice(0, 3), [
    ["openai/gpt-6-astra", "OpenAI", undefined],
    ["haarness/stepfun/step-3", "Pengby Cloud", undefined],
    ["haarness/z-ai/glm-5.3", "Included in your Pass", "Included"],
  ]);
  assert.equal(rows[1].hint, "no longer listed");
  assert.equal(mark(rows[1].triggerIcon), "stepfun");
});
