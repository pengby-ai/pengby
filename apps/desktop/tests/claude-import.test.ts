import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, readdir, rm, stat, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { claudeArchive, claudeProjects, createClaudeImport, said, steadyId, titleOf } from "../src/main/claude-import";
import { matchingChats } from "../src/renderer/claude-chats";

const runs = { agent: "build", provider: "house", model: "house-1" };
const at = (minute: number) => new Date(Date.UTC(2026, 4, 1, 9, minute)).toISOString();
type Raw = Record<string, unknown>;
const person = (uuid: string, parentUuid: string | null, content: unknown, extra: Raw = {}): Raw => ({
  type: "user", uuid, parentUuid, timestamp: at(Number(uuid.replace(/\D/g, "")) || 0), cwd: "/work/lighthouse", gitBranch: "main",
  message: { role: "user", content }, ...extra,
});
const reply = (uuid: string, parentUuid: string | null, id: string, ...content: Raw[]): Raw => ({
  type: "assistant", uuid, parentUuid, timestamp: at(Number(uuid.replace(/\D/g, "")) || 0),
  message: { role: "assistant", id, model: "claude-x", content },
});
const words = (text: string) => ({ type: "text", text });
const call = (id: string, name: string, input: Raw) => ({ type: "tool_use", id, name, input });
const result = (id: string, content: unknown, is_error = false) => ({ type: "tool_result", tool_use_id: id, content, is_error });
const shape = (records: Raw[]) =>
  claudeArchive("s1", records, runs).threads[0].items.map((item) => {
    const data = item.data as unknown as Raw;
    return [data.type, data.text ?? data.summary ?? data.output ?? data.name];
  });

test("a chat keeps its messages, thinking and tools in order, a turn for each message", () => {
  const archive = claudeArchive("s1", [
    person("u1", null, "Light the lamp"),
    reply("a2", "u1", "m1", { type: "thinking", thinking: "Find the switch" }),
    reply("a3", "a2", "m1", call("c1", "Bash", { command: "ls" })),
    person("u4", "a3", [result("c1", [words("lamp.ts")])]),
    reply("a5", "u4", "m2", words("It is lit.")),
    person("u6", "a5", "Thanks"),
  ], runs, new Date(at(30)));
  const [{ thread, turns, items }] = archive.threads;
  assert.equal(thread.title, "Light the lamp");
  assert.equal(thread.model, "house-1");
  assert.deepEqual(items.map((item) => item.data.type), ["user_message", "reasoning", "tool_call", "tool_result", "assistant_message", "user_message"]);
  assert.deepEqual(items.map((item) => item.sequence), [1, 2, 3, 4, 5, 6]);
  assert.equal(turns.length, 2);
  assert.ok(items.slice(0, 5).every((item) => item.turnId === turns[0].id));
  assert.equal((items[2].data as unknown as Raw).name, "bash");
  assert.equal(thread.createdAt, at(1));
  assert.equal(thread.updatedAt, at(6));
  assert.ok(items.every((item) => /^[0-9a-f]{8}-[0-9a-f]{4}-8[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(item.id)));
  assert.equal(new Set(items.map((item) => item.id)).size, items.length);
});

test("the branch the chat ended on is the one brought over", () => {
  assert.deepEqual(shape([
    person("u1", null, "First"),
    reply("a2", "u1", "m1", words("One")),
    person("u3", "a2", "Dropped"),
    reply("a4", "u3", "m2", words("Dropped reply")),
    person("u5", "a2", "Asked again"),
    reply("a6", "u5", "m3", words("Two")),
  ]), [["user_message", "First"], ["assistant_message", "One"], ["user_message", "Asked again"], ["assistant_message", "Two"]]);
});

test("tools run side by side keep every call and every result", () => {
  assert.deepEqual(shape([
    person("u1", null, "Look at both"),
    reply("a2", "u1", "m1", call("c1", "Read", { file_path: "a" })),
    reply("a3", "a2", "m1", call("c2", "Read", { file_path: "b" })),
    person("u4", "a2", [result("c1", "A")]),
    person("u5", "a3", [result("c2", "B")]),
    reply("a6", "u5", "m2", words("Done")),
  ]), [
    ["user_message", "Look at both"], ["tool_call", "read"], ["tool_call", "read"],
    ["tool_result", "A"], ["tool_result", "B"], ["assistant_message", "Done"],
  ]);
});

test("a call that was cut off gets a result, so a model can be sent the chat", () => {
  assert.deepEqual(shape([
    person("u1", null, "Run it"),
    reply("a2", "u1", "m1", call("c1", "Bash", { command: "sleep 9" })),
    person("u3", "a2", "[Request interrupted by user]"),
    person("u4", "u3", "Never mind"),
  ]), [["user_message", "Run it"], ["tool_call", "bash"], ["tool_result", "No result was recorded."], ["user_message", "Never mind"]]);
});

test("a summary stands where Claude Code made one, with what came before it", () => {
  assert.deepEqual(shape([
    person("u1", null, "Long ago"),
    reply("a2", "u1", "m1", words("Old reply")),
    { type: "system", subtype: "compact_boundary", uuid: "b3", parentUuid: null, logicalParentUuid: "a2", timestamp: at(3) },
    person("u4", "b3", "What happened so far", { isCompactSummary: true }),
    person("u5", "u4", "Go on"),
  ]), [["user_message", "Long ago"], ["assistant_message", "Old reply"], ["compaction", "What happened so far"], ["user_message", "Go on"]]);
});

test("notes no person wrote stay out of sight, and commands read as typed", () => {
  assert.deepEqual(said("<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>src</command-args>"), {
    text: "/review src", command: "/review src",
  });
  assert.deepEqual(said("<bash-input>ls -la</bash-input>"), { text: "!ls -la", command: "!ls -la" });
  assert.equal(said("<task-notification>done</task-notification>")?.hidden, true);
  assert.equal(said("The skill's own words", true)?.hidden, true);
  assert.equal(said("<system-reminder>be brief</system-reminder>"), undefined);
  assert.deepEqual(said("Hello <system-reminder>x</system-reminder>"), { text: "Hello" });
});

test("pictures come along as attachments; other records and errors do not", () => {
  const archive = claudeArchive("s1", [
    { type: "queue-operation", content: "x" },
    person("u1", null, [words("See this"), { type: "image", source: { type: "base64", media_type: "image/png", data: "AAAA" } }]),
    { ...reply("a2", "u1", "m1", words("API Error")), isApiErrorMessage: true },
    { ...person("u3", "a2", "A subagent's"), isSidechain: true },
  ], runs);
  const { items } = archive.threads[0];
  assert.equal(items.length, 1);
  assert.deepEqual((items[0].data as unknown as Raw).attachments, ["data:image/png;base64,AAAA"]);
});

test("without a model chosen here, the chat keeps the one it had", () => {
  const { thread } = claudeArchive("s1", [person("u1", null, "Hi"), reply("a2", "u1", "m1", words("Hello"))], { agent: "build" }).threads[0];
  assert.deepEqual([thread.provider, thread.model], ["anthropic", "claude-x"]);
});

test("a chat with nothing said is refused", () => {
  assert.throws(() => claudeArchive("s1", [{ type: "last-prompt" }], runs), /no messages/);
});

test("the same chat always has the same ids, and one that grew keeps those it had", () => {
  const start = [person("u1", null, "Hi"), reply("a2", "u1", "m1", words("Hello"))];
  const ids = (records: Raw[]) => claudeArchive("s1", records, runs).threads[0].items.map((item) => [item.id, item.sequence]);
  assert.deepEqual(ids([...start, person("u3", "a2", "More")]).slice(0, 2), ids(start));
  assert.notEqual(steadyId("s1", "chat"), steadyId("s2", "chat"));
});

test("a title is one line, cut at a word", () => {
  assert.equal(titleOf("  Fix\nthe  lamp "), "Fix the lamp");
  const long = titleOf("word ".repeat(40));
  assert.ok(long.length <= 91 && long.endsWith("word…"));
});

test("Claude Code's folder is found where it keeps its own", () => {
  assert.equal(claudeProjects({}, "/home/ada"), join("/home/ada", ".claude", "projects"));
  assert.equal(claudeProjects({ CLAUDE_CONFIG_DIR: "/elsewhere" }, "/home/ada"), join("/elsewhere", "projects"));
});

test("the list reads names, folders and times, and changes nothing", async (context) => {
  const root = await mkdtemp(join(tmpdir(), "pengby-claude-"));
  context.after(() => rm(root, { recursive: true, force: true }));
  const project = join(root, "-work-lighthouse");
  await mkdir(join(project, "s1", "subagents"), { recursive: true });
  const lines = (records: Raw[]) => records.map((record) => JSON.stringify(record)).join("\n") + "\n";
  await writeFile(join(project, "s1.jsonl"), lines([person("u1", null, "<command-name>/clear</command-name>"), person("u2", "u1", "Light the lamp")]) + '{"half');
  await writeFile(join(project, "s2.jsonl"), lines([
    person("u1", null, "Paint it", { cwd: "/work/harbour", gitBranch: "paint" }),
    { type: "attachment", filler: "x".repeat(300_000) },
    { type: "custom-title", customTitle: "Harbour colours" },
  ]));
  await writeFile(join(project, "agent-9.jsonl"), lines([person("u1", null, "A subagent")]));
  await writeFile(join(project, "empty.jsonl"), "");
  await symlink(join(project, "s1.jsonl"), join(project, "linked.jsonl"));
  const before = await Promise.all((await readdir(project)).map(async (name) => [name, (await stat(join(project, name))).mtimeMs]));
  const source = createClaudeImport(root);
  const chats = await source.list((folder) => folder === "/work/lighthouse");
  assert.deepEqual(chats.map((chat) => [chat.title, chat.project, chat.branch, chat.here]).sort(), [
    ["Harbour colours", "harbour", "paint", false],
    ["Light the lamp", "lighthouse", "main", true],
  ]);
  const lamp = chats.find((chat) => chat.here)!;
  const archive = await source.read(lamp.id, runs);
  assert.equal(archive.rootThreadId, lamp.thread);
  await assert.rejects(source.read("/etc/passwd", runs), /not found/);
  assert.deepEqual(await Promise.all((await readdir(project)).map(async (name) => [name, (await stat(join(project, name))).mtimeMs])), before);
  assert.deepEqual(matchingChats(chats, "HARBOUR paint").map((chat) => chat.title), ["Harbour colours"]);
  assert.equal(matchingChats(chats, " ").length, 2);
});

test("without Claude Code there is an empty list", async () => {
  assert.deepEqual(await createClaudeImport(join(tmpdir(), "pengby-not-there")).list(() => true), []);
});

test("nothing in the import can write", async () => {
  const source = await readFile(new URL("../src/main/claude-import.ts", import.meta.url), "utf8");
  assert.doesNotMatch(source, /writeFile|appendFile|createWriteStream|rename\(|unlink|\brm\(|mkdir|utimes|"(?:w|a|r\+)"/);
});
