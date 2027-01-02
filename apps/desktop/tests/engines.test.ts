import { test } from "node:test";
import assert from "node:assert/strict";
import type { EngineInfo, Thread, ThreadCapabilities } from "@haarness/sdk";
import {
  configuredMode,
  delegateEngines,
  directEngines,
  engineEffort,
  engineEfforts,
  engineIdFor,
  engineModelValue,
  engineSwitch,
  installHint,
  keepAnswers,
  limitHolds,
  modelRun,
  monogram,
  NATIVE,
  parseEngineModel,
  readCapabilities,
  readLimit,
  splitArguments,
  threadCapabilities,
  tightestQuota,
} from "../src/renderer/engines";

const engine = (id: string, more: Partial<EngineInfo> = {}): EngineInfo => ({
  id,
  driverId: more.driverId ?? id,
  name: more.name ?? id,
  description: "",
  protocol: "acp",
  builtin: true,
  available: true,
  enabled: true,
  autoDelegate: false,
  directEnabled: true,
  delegateEnabled: true,
  sandboxDescription: "",
  continuationGroup: more.continuationGroup ?? id,
  ...more,
});
const on = (id: string, capabilities?: ThreadCapabilities) =>
  ({
    engine: id ? { type: "external", instanceId: id, driverId: id } : { type: "native" },
    capabilities,
  }) as Pick<Thread, "engine" | "capabilities">;

test("a chat of a server that says nothing of capabilities can do everything Pengby can", () => {
  assert.equal(threadCapabilities({} as Thread, []), NATIVE);
  assert.equal(threadCapabilities(undefined, []), NATIVE);
  assert.equal(threadCapabilities(on(""), []), NATIVE);
});

test("what a server leaves out of a chat's capabilities cannot be done, except waiting in line", () => {
  const read = readCapabilities({ steer: true, approvalModes: ["yolo", "review"] });
  assert.equal(read.steer, true);
  assert.equal(read.queue, true);
  for (const missing of ["btw", "compact", "customAgents", "rollbackConversation", "promoteToThread"] as const)
    assert.equal(read[missing], false, missing);
  // In the order every surface lists them, and never none.
  assert.deepEqual(read.approvalModes, ["review", "yolo"]);
  assert.deepEqual(readCapabilities({}).approvalModes, ["review"]);
});

test("a chat's own capabilities win over its engine's, which stand in when it has none", () => {
  const engines = [engine("one", { capabilities: { btw: true } })];
  assert.equal(threadCapabilities(on("one", { btw: false }), engines).btw, false);
  assert.equal(threadCapabilities(on("one"), engines).btw, true);
  // Its engine gone from the list, nothing is promised.
  assert.equal(threadCapabilities(on("gone"), engines).steer, false);
});

test("only engines that are on, installed and allowed the use are offered for it", () => {
  const engines = [
    engine("both"),
    engine("off", { enabled: false }),
    engine("absent", { available: false }),
    engine("delegate", { directEnabled: false }),
    engine("direct", { delegateEnabled: false }),
  ];
  assert.deepEqual(directEngines(engines).map((item) => item.id), ["both", "direct"]);
  assert.deepEqual(delegateEngines(engines).map((item) => item.id), ["both", "delegate"]);
});

test("a chat changes model in place, goes on with an account of the same group, and hands off otherwise", () => {
  const engines = [
    engine("one", { continuationGroup: "shared" }),
    engine("one-work", { continuationGroup: "shared" }),
    engine("two"),
  ];
  assert.equal(engineSwitch(on("one"), "one", engines), "model");
  assert.equal(engineSwitch(on("one"), "one-work", engines), "continue");
  assert.equal(engineSwitch(on("one"), "two", engines), "handoff");
  assert.equal(engineSwitch(on("one"), "", engines), "handoff");
  assert.equal(engineSwitch(on(""), "one", engines), "handoff");
  assert.equal(engineSwitch(on(""), "", engines), "model");
  // Two engines the server no longer lists share no group.
  assert.equal(engineSwitch(on("gone"), "lost", engines), "handoff");
});

test("an engine's model reads back from its picker value, slashes and all", () => {
  const value = engineModelValue("open-one", "vendor/model-1");
  assert.deepEqual(parseEngineModel(value), { engine: "open-one", model: "vendor/model-1" });
  assert.equal(parseEngineModel("openai/gpt-5"), undefined);
  assert.equal(parseEngineModel("engine:one/"), undefined);
});

test("a limit holds for its engine's chat until it resets", () => {
  const limit = readLimit({
    payload: { engineId: "one", engineName: "One", message: "Used up", resetAt: "2030-01-01T10:00:00Z", window: "5 h" },
    turnId: "turn",
  } as never)!;
  assert.deepEqual(limit, {
    engineId: "one",
    engineName: "One",
    message: "Used up",
    resetAt: "2030-01-01T10:00:00Z",
    window: "5 h",
    turnId: "turn",
  });
  const before = Date.parse("2030-01-01T09:00:00Z");
  assert.equal(limitHolds(limit, on("one"), before), true);
  assert.equal(limitHolds(limit, on("one"), before + 2 * 3600_000), false);
  assert.equal(limitHolds(limit, on("two"), before), false);
  assert.equal(limitHolds({ ...limit, resetAt: undefined }, on("one"), before + 1e12), true);
  assert.equal(readLimit({ payload: { engineId: "one" } } as never), undefined);
});

test("the allowance named is the one nearest its end", () => {
  const quotas = [
    { id: "a", label: "Week", usedPercent: 20 },
    { id: "b", label: "5 hours", usedPercent: 71 },
  ];
  assert.equal(tightestQuota(engine("one", { quotas }))?.id, "b");
  assert.equal(tightestQuota(engine("one")), undefined);
});

test("a monogram takes two words' initials, or one letter", () => {
  assert.equal(monogram("Claude Code"), "CC");
  assert.equal(monogram("Codex"), "C");
  assert.equal(monogram("fx"), "F");
  assert.equal(monogram("GitHub Copilot CLI"), "GC");
  assert.equal(monogram(""), "?");
});

test("a default mode the engine reported for itself is not taken for one the person set", () => {
  const modes = [
    { id: "ask", name: "Ask", approvalMode: "review" as const },
    { id: "all", name: "All", approvalMode: "yolo" as const },
    { id: "own", name: "Its own" },
  ];
  // Before the engine is asked, only a setting can be there.
  assert.equal(configuredMode(engine("one", { defaultMode: "own" })), "own");
  assert.equal(configuredMode(engine("one", { defaultMode: "ask", modes })), "");
  assert.equal(configuredMode(engine("one", { defaultMode: "own", modes })), "");
  assert.equal(configuredMode(engine("one", { defaultMode: "all", modes })), "all");
  // What this window set itself is known for sure.
  assert.equal(configuredMode(engine("one", { defaultMode: "ask", modes }), "ask"), "ask");
  assert.equal(configuredMode(engine("one", { defaultMode: "all", modes }), ""), "");
});

test("an engine's own default effort counts only where the chat's model takes it", () => {
  const models = [
    { id: "large", name: "Large", reasoningEfforts: ["low", "high", "xhigh"] },
    { id: "small", name: "Small", reasoningEfforts: ["low", "high"] },
    { id: "plain", name: "Plain" },
  ];
  const set = engine("one", { models, model: "large", defaultModel: "large", effort: "xhigh" });
  assert.equal(engineEffort(set, "large"), "xhigh");
  assert.equal(engineEffort(set, "small"), undefined);
  assert.equal(engineEffort(set, "plain"), undefined);
  // What the engine picks itself is not told once a model is set.
  assert.equal(modelRun(set, "default"), "default");
  assert.equal(engineEffort(set, "default"), undefined);
  const free = engine("one", { models, defaultModel: "small", effort: "high" });
  assert.equal(modelRun(free, "default"), "small");
  assert.equal(engineEffort(free, "default"), "high");
  // Before it has told its models, what is set is all there is to go by.
  assert.equal(engineEffort(engine("one", { effort: "high" }), "default"), "high");
  assert.equal(engineEffort(engine("one", { models }), "large"), undefined);
  assert.equal(engineEffort(undefined, "large"), undefined);

  assert.deepEqual(engineEfforts(free, "small"), ["low", "high"]);
  assert.deepEqual(engineEfforts(free, "plain"), []);
  assert.deepEqual(engineEfforts(free), ["low", "high", "xhigh"]);
});

test("an engine keeps its last answers until it is asked again, unless it is another program or account", () => {
  const models = [{ id: "m", name: "M" }];
  const quotas = [{ id: "q", label: "Week", usedPercent: 5 }];
  const before = engine("one", { models, quotas, authStatus: "authenticated", binary: "/bin/one" });
  const listed = engine("one", { binary: "/bin/one", autoDelegate: true });
  const kept = keepAnswers(before, listed);
  assert.deepEqual([kept.models, kept.quotas, kept.authStatus, kept.autoDelegate], [models, quotas, "authenticated", true]);
  assert.equal(keepAnswers(before, { ...listed, configDir: "/other" }).models, undefined);
  assert.equal(keepAnswers(before, { ...listed, available: false }).models, undefined);
  assert.equal(keepAnswers(undefined, listed), listed);
  const asked = engine("one", { models: [{ id: "n", name: "N" }], binary: "/bin/one" });
  assert.equal(keepAnswers(before, asked), asked);
});

test("an install hint gives its command, its page, or its words", () => {
  assert.deepEqual(installHint("Install it with: npm install -g @scope/tool"), {
    command: "npm install -g @scope/tool",
    copy: "npm install -g @scope/tool",
  });
  assert.deepEqual(installHint("See https://example.com/docs to install it."), {
    url: "https://example.com/docs",
    copy: "https://example.com/docs",
  });
  assert.deepEqual(installHint("Get it from https://example.com."), {
    url: "https://example.com",
    copy: "https://example.com",
  });
  assert.equal(installHint("Install the tool and run `tool acp`.").copy, "Install the tool and run `tool acp`.");
});

test("a name becomes an id the server takes, and never one in use", () => {
  assert.equal(engineIdFor("Claude Work", []), "claude-work");
  assert.equal(engineIdFor("Équipe 2", []), "equipe-2");
  assert.equal(engineIdFor("Work", ["work", "work-2"]), "work-3");
  assert.equal(engineIdFor("Native", []), "native-2");
  assert.equal(engineIdFor("日本", []), "engine");
  assert.match(engineIdFor("x".repeat(200), []), /^x{1,64}$/);
});

test("arguments typed on one line split as a shell would, quotes and all", () => {
  assert.deepEqual(splitArguments("  acp --flag 'two words'  "), ["acp", "--flag", "two words"]);
  assert.deepEqual(splitArguments('--a "b \\"c\\"" d\\ e'), ["--a", 'b "c"', "d e"]);
  assert.deepEqual(splitArguments("''"), [""]);
  assert.deepEqual(splitArguments("   "), []);
});
