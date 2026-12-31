import assert from "node:assert/strict";
import test from "node:test";
import {
  compactionMode,
  compactionTrigger,
  covers,
  permissionRules,
  readCompaction,
  readConfig,
  removePattern,
  setCompaction,
  setPattern,
  setToolAction,
  toolAction,
} from "../src/renderer/config-rules";
import { changeLayer, inTurn, readLayer } from "../src/renderer/config-layer";

const rules = (text: string) => permissionRules(readConfig(text));

test("a file without rules says nothing, and a file that does not parse is left alone", () => {
  assert.equal(rules("").size, 0);
  assert.equal(rules("{}").size, 0);
  assert.throws(() => readConfig('{"permission": '), /syntax error/);
  assert.throws(() => setToolAction("{", "bash", "ask"), /syntax error/);
});

test("rules read in every form they are written in", () => {
  assert.deepEqual([...rules('{"permission":"Ask"}')], [["*", { all: "ask", patterns: [] }]]);
  const read = rules('{"permission":{"edit":"deny","bash":{"*":"ask","git *":"allow","git push *":"nope"}}}');
  assert.deepEqual(read.get("edit"), { all: "deny", patterns: [] });
  assert.deepEqual(read.get("bash"), { all: "ask", patterns: [{ pattern: "git *", action: "allow" }] });
});

test("what a later catch-all hides is not shown as a rule", () => {
  assert.deepEqual(rules('{"permission":{"bash":{"rm *":"deny","*":"allow"}}}').get("bash"), { all: "allow", patterns: [] });
});

test("the last key that names a tool decides", () => {
  const read = rules('{"permission":{"*":"ask","mcp__docs__*":"allow","read":"allow"}}');
  assert.equal(toolAction(read, "bash"), "ask");
  assert.equal(toolAction(read, "read"), "allow");
  assert.equal(toolAction(read, "mcp__docs__find"), "allow");
  assert.equal(toolAction(rules("{}"), "bash"), undefined);
});

test("setting a tool keeps comments and everything else", () => {
  const text = '{\n  // mine\n  "model": "a/b",\n  "permission": {\n    "edit": "ask" // careful\n  }\n}\n';
  const next = setToolAction(text, "bash", "ask");
  assert.match(next, /\/\/ mine/);
  assert.match(next, /\/\/ careful/);
  assert.deepEqual(readConfig(next), { model: "a/b", permission: { edit: "ask", bash: "ask" } });
});

test("a tool given back to its default leaves no trace", () => {
  assert.deepEqual(readConfig(setToolAction('{"permission":{"bash":"deny"}}', "bash", undefined)), {});
  assert.deepEqual(readConfig(setToolAction("{}", "bash", undefined)), {});
});

test("the rule for everything stands first, whenever it is set", () => {
  const next = setToolAction('{"permission":{"bash":"allow"}}', "*", "ask");
  assert.deepEqual(Object.keys(readConfig(next).permission as object), ["*", "bash"]);
  assert.equal(toolAction(rules(next), "bash"), "allow");
});

test("one action for everything becomes a table once a tool differs", () => {
  assert.deepEqual(readConfig(setToolAction('{"permission":"ask"}', "read", "allow")).permission, { "*": "ask", read: "allow" });
});

test("a pattern joins the tool's own action", () => {
  const next = setPattern('{"permission":{"bash":"ask"}}', "bash", "git status *", "allow");
  assert.deepEqual(rules(next).get("bash"), { all: "ask", patterns: [{ pattern: "git status *", action: "allow" }] });
  assert.deepEqual(Object.keys((readConfig(next).permission as any).bash), ["*", "git status *"]);
  assert.deepEqual(rules(setToolAction(next, "bash", "deny")).get("bash"), {
    all: "deny",
    patterns: [{ pattern: "git status *", action: "allow" }],
  });
});

test("a wider pattern added later does not silence a narrower one", () => {
  let text = setPattern("", "bash", "git push *", "deny");
  text = setPattern(text, "bash", "npm *", "ask");
  text = setPattern(text, "bash", "git *", "allow");
  assert.deepEqual(rules(text).get("bash")!.patterns.map((rule) => rule.pattern), ["git *", "git push *", "npm *"]);
});

test("removing the last pattern leaves the plain action, or nothing", () => {
  const text = setPattern('{"permission":{"bash":"ask"}}', "bash", "ls *", "allow");
  assert.deepEqual(readConfig(removePattern(text, "bash", "ls *")).permission, { bash: "ask" });
  assert.deepEqual(readConfig(removePattern(setPattern("", "edit", "docs/*", "deny"), "edit", "docs/*")), {});
  assert.equal(removePattern(text, "bash", "not there"), text);
});

test("a pattern matches as the server matches it", () => {
  assert.ok(covers("git *", "git push *"));
  assert.ok(!covers("git push *", "git *"));
  assert.ok(covers("src/?.ts", "src/a.ts"));
  assert.ok(covers("a\\*b", "a*b"));
  assert.ok(!covers("a\\*b", "axb"));
  assert.ok(!covers("a.c", "abc"));
});

test("compaction reads its choice from what is written", () => {
  const of = (text: string) => compactionMode(readCompaction(readConfig(text)));
  assert.equal(of("{}"), "automatic");
  assert.equal(of('{"compaction":{"threshold":0.6}}'), "percent");
  assert.equal(of('{"compaction":{"threshold":1,"reserve_output":50000}}'), "tokens");
  assert.equal(of('{"compaction":{"enabled":false}}'), "off");
  assert.equal(readCompaction(readConfig('{"compaction":{"threshold":0.6}}'), readConfig('{"compaction":{"threshold":0.7}}')).threshold, 0.7);
  assert.equal(readCompaction(readConfig('{"compaction":{"threshold":4}}')).threshold, 0.85);
});

test("a compaction choice replaces the one before and keeps the rest", () => {
  let text = setCompaction('{"compaction":{"tail_turns":4}}', "percent", { percent: 60 });
  assert.deepEqual(readConfig(text).compaction, { tail_turns: 4, threshold: 0.6 });
  text = setCompaction(text, "tokens", { tokens: 40_000 });
  assert.deepEqual(readConfig(text).compaction, { tail_turns: 4, threshold: 1, reserve_output: 40_000 });
  text = setCompaction(text, "off");
  assert.equal((readConfig(text).compaction as any).enabled, false);
  text = setCompaction(text, "automatic");
  assert.deepEqual(readConfig(text).compaction, { tail_turns: 4 });
  assert.deepEqual(readConfig(setCompaction(setCompaction("", "percent", { percent: 50 }), "automatic")), {});
});

test("the trigger always leaves the model room to answer", () => {
  const model = { window: 200_000, output: 64_000 };
  assert.equal(compactionTrigger({ enabled: true, threshold: 0.85 }, model), 136_000);
  assert.equal(compactionTrigger({ enabled: true, threshold: 0.5 }, model), 100_000);
  assert.equal(compactionTrigger({ enabled: true, threshold: 1, reserve: 80_000 }, model), 120_000);
  assert.equal(compactionTrigger({ enabled: true, threshold: 1, reserve: 1_000 }, model), 136_000);
  assert.equal(compactionTrigger({ enabled: true, threshold: 1, reserve: 190_000 }, model), 100_000);
  assert.equal(compactionTrigger({ enabled: true, threshold: 0.85 }, { window: 1_000_000 }), 850_000);
});

/** The bridge's two calls, over files kept in memory. */
function bridge(files: Record<string, string>) {
  const known = ["global-json", "global-jsonc", "global-toml", "project-json", "project-jsonc", "project-toml"];
  return async <V>(input: Record<string, unknown>) => {
    const id = String(input.id);
    if (input.action === "configuration") return { files: known.map((id) => ({ id, path: "/" + id, exists: id in files })) } as V;
    if (input.action === "read_configuration") return { id, path: "/" + id, text: files[id] ?? "", revision: files[id] ?? "" } as V;
    if (input.revision !== (files[id] ?? "")) throw new Error("The file changed outside Pengby");
    files[id] = String(input.text);
    return {} as V;
  };
}

test("a key is read and changed in the file that holds it", async () => {
  const files: Record<string, string> = { "project-json": '{"model":"a/b"}', "project-jsonc": '{\n  // mine\n  "permission": {"bash": "ask"}\n}' };
  const native = bridge(files);
  assert.equal((await readLayer(native, "project", "permission")).path, "/project-jsonc");
  await changeLayer(native, "project", "permission", (text) => setToolAction(text, "edit", "deny"));
  assert.equal(files["project-json"], '{"model":"a/b"}');
  assert.match(files["project-jsonc"], /\/\/ mine/);
  assert.equal(rules(files["project-jsonc"]).get("edit")?.all, "deny");
});

test("files that count but are changed by hand are named, those silent on the key are not", async () => {
  const native = bridge({ "project-toml": "x=1" });
  const folder = (files: Record<string, string>) => async (path: string) => files[path];
  const both = await readLayer(native, "project", "compaction", folder({ ".pengby/pengby.json": '{"compaction":{"threshold":0.5}}' }));
  assert.deepEqual(both.others, ["/project-toml", ".pengby/pengby.json"]);
  assert.equal(readCompaction(both.config, both.above).threshold, 0.5);
  const silent = await readLayer(native, "project", "permission", folder({ ".pengby/pengby.json": "{", ".pengby/pengby.jsonc": '{"model":"a/b"}' }));
  assert.deepEqual([silent.others, silent.above], [["/project-toml"], {}]);
});

test("changes made at once are saved one after the other, a failed one in no one's way", async () => {
  const files: Record<string, string> = { "global-json": "{}" };
  const native = bridge(files);
  const turn = inTurn();
  const set = (tool: string) => turn(() => changeLayer(native, "global", "permission", (text) => setToolAction(text, tool, "ask")));
  const refused = turn(() => Promise.reject(new Error("no")));
  await Promise.all([set("bash"), assert.rejects(refused), set("edit"), set("webfetch")]);
  assert.deepEqual([...rules(files["global-json"]).keys()], ["bash", "edit", "webfetch"]);
});
