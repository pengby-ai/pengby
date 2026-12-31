import assert from "node:assert/strict";
import test from "node:test";
import type { SessionArchive } from "@haarness/sdk";
import { chatMarkdown, exportName, fenced, sizeText } from "../src/renderer/chat-export";

const words = {
  you: "You", agent: "Pengby", plan: "Plan", summary: "Summarized",
  exported: (date: string) => "On " + date,
  tool: (name: string) => "Tool " + name,
  failed: (name: string) => name + " failed",
  attachments: (count: number) => count + " files",
  subagent: (title: string) => "Subagent " + title,
};
const chat = (id: string, title: string, data: object[]) => ({
  thread: { id, title },
  turns: [],
  items: data.map((item, index) => ({ id: id + index, sequence: index + 1, data: item })),
});
const archive = (...threads: object[]) => ({ rootThreadId: "r", threads }) as unknown as SessionArchive;
const said = (text: string, more = {}) => ({ type: "user_message", text, ...more });
const wrote = (text: string) => ({ type: "assistant_message", text });

test("a chat reads as headings for who spoke, once for each turn to speak", () => {
  const text = chatMarkdown(archive(chat("r", "The  lamp", [said("Light it"), wrote("Looking."), wrote("Lit."), said("Thanks", { attachments: ["a"] })])), words, { tools: false, date: "May 1" });
  assert.equal(text, "# The lamp\n\n_On May 1_\n\n## You\n\nLight it\n\n## Pengby\n\nLooking.\n\nLit.\n\n## You\n\nThanks\n\n_1 files_\n");
});
test("a message sent while a turn ran is the person's too; the server's own are left out", () => {
  const text = chatMarkdown(archive(chat("r", "x", [said("Go"), said("And this", { queued: true }), said("hidden", { synthetic: true })])), words, { tools: false, date: "" });
  assert.match(text, /And this/);
  assert.doesNotMatch(text, /hidden/);
});
test("a command shows as it was typed", () => {
  assert.match(chatMarkdown(archive(chat("r", "x", [said("A long prompt", { command_line: "/review src" })])), words, { tools: false, date: "" }), /## You\n\n\/review src/);
});
test("tools and subagents come only when asked for", () => {
  const source = archive(
    chat("r", "x", [said("Go"), { type: "tool_call", name: "bash", arguments: { command: "ls" } }, { type: "tool_result", name: "bash", output: "a.ts", is_error: true }]),
    chat("c", "Helper", [wrote("Helped")]),
  );
  assert.doesNotMatch(chatMarkdown(source, words, { tools: false, date: "" }), /bash|Helper/);
  const whole = chatMarkdown(source, words, { tools: true, date: "" });
  for (const part of [/Tool bash/, /"command": "ls"/, /bash failed/, /a\.ts/, /## Subagent Helper\n\n### Pengby\n\nHelped/]) assert.match(whole, part);
});
test("a fence is longer than any inside it", () => {
  assert.equal(fenced("a ```` b"), "`````\na ```` b\n`````");
  assert.equal(fenced("x\n\n", "json"), "```json\nx\n```");
});
test("a file name is safe everywhere, and never empty", () => {
  assert.equal(exportName('a/b: "c"?', "md"), "a b c.md");
  assert.equal(exportName("...", "json"), "chat.json");
  assert.equal(exportName("تصدير", "md"), "تصدير.md");
});
test("sizes read in the reader's language", () => {
  assert.equal(sizeText(812, "en"), "0.8 kB");
  assert.equal(sizeText(3, "en"), "0.1 kB");
  assert.equal(sizeText(2_440_000, "en"), "2.4 MB");
  assert.match(sizeText(48_000, "de"), /^48\skB$/);
});
