import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";
import {
  cloudModelMaker,
  isModelRunner,
  isRouterConnection,
  providerBrand,
  providerBrands,
} from "../src/provider-brands";

test("provider identity uses explicit aliases without misbranding compatible gateways", () => {
  assert.equal(providerBrand("anthropic"), "anthropic");
  assert.equal(providerBrand("gemini"), "gemini");
  assert.equal(providerBrand("google-vertex"), "vertexai");
  assert.equal(providerBrand("together"), providerBrand("togetherai"));
  assert.equal(providerBrand("fireworks-ai"), providerBrand("fireworks"));
  assert.equal(providerBrand("openrouter"), "openrouter");
  for (const value of [
    undefined,
    "",
    "openai-compatible",
    "company-openai-proxy",
    "https://anthropic.com",
    "constructor",
    "__proto__",
  ])
    assert.equal(providerBrand(value), undefined);
});

test("a Pengby Cloud model shows its maker's mark, and never a gateway's", () => {
  // Every maker of the Pass's models has one.
  for (const [model, brand] of [
    ["deepseek/deepseek-v4.1-flash", "deepseek"],
    ["z-ai/glm-5.3", "zai"],
    ["moonshotai/kimi-k3", "moonshot"],
    ["minimax/minimax-m3", "minimax"],
    ["openai/gpt-6-luna", "openai"],
    ["anthropic/claude-haiku-5.5", "anthropic"],
    ["qwen/qwen4-coder", "qwen"],
    ["xiaomi/mimo-v3", "xiaomi"],
    ["tencent/hunyuan-4", "tencent"],
    ["meta/muse-ember-1.1", "meta"],
    ["stepfun/step-4", "stepfun"],
    ["x-ai/grok-5-fast", "xai"],
    ["google/gemini-3.8-flash", "gemini"],
  ])
    assert.equal(providerBrand(cloudModelMaker(model)), brand, model);
  for (const model of ["openrouter/auto", "OpenRouter/auto", "acme/tern-1", "constructor/x", "gpt-6-luna", "openai/", "/x", ""])
    assert.equal(cloudModelMaker(model), "haarness", model);
});

test("a connected Pengby Router is told apart from Pengby Cloud and other providers", () => {
  for (const id of ["router", "router_2", "router_12", " Router "])
    assert.equal(isRouterConnection(id), true, id);
  for (const id of [
    undefined,
    "",
    "haarness",
    "haarness-cloud",
    "openrouter",
    "router-proxy",
    "router_",
    "router_two",
    "my_router",
  ])
    assert.equal(isRouterConnection(id), false, String(id));
});

test("Pengby Model Runner has a mark of Pengby's own, not another local runtime's", () => {
  for (const id of ["pengby-runner", " Pengby-Runner "]) assert.equal(isModelRunner(id), true, id);
  for (const id of [undefined, null, "", "ollama", "lmstudio", "pengby", "pengby-runner-proxy", "router"])
    assert.equal(isModelRunner(id), false, String(id));
  // It is neither a company's logo nor a router.
  assert.equal(providerBrand("pengby-runner"), undefined);
  assert.equal(isRouterConnection("pengby-runner"), false);
});

test("every registered brand ships a passive, locally attributed SVG", () => {
  const root = new URL("../src/assets/providers/", import.meta.url);
  const sources = JSON.parse(
    readFileSync(new URL("sources.json", root), "utf8"),
  ) as { file: string; source: string }[];
  for (const slug of new Set(Object.values(providerBrands))) {
    const file = new URL(slug + ".svg", root);
    assert.ok(existsSync(file), slug);
    const svg = readFileSync(file, "utf8");
    assert.match(svg, /viewBox=/);
    assert.doesNotMatch(
      svg,
      /<(?:script|foreignObject|image)\b|\bon\w+\s*=|(?:href|src)=["']https?:/i,
    );
    assert.ok(
      sources.some(
        (source) =>
          source.file === slug + ".svg" &&
          source.source.includes("raw.githubusercontent.com"),
      ),
    );
  }
});
