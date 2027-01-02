/**
 * The extension's own modules against a real Pengby server, run by `scripts/test-vscode.py`: a server started through
 * `pengby`, found again, a chat with an approval and an edit, and a second client of the same chat.
 */
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { Chat } from "../src/chat.ts";
import { findProgram, startServer } from "../src/cli.ts";
import { Connection } from "../src/connection.ts";
import { selectionAttachment } from "../src/context.ts";
import { findServer } from "../src/discovery.ts";
import type { ToView } from "../src/protocol.ts";

const [program, folder] = process.argv.slice(2) as [string, string];

/** Named in an error, to show what went wrong. */
let shown: Chat | undefined;

async function until<T>(what: string, look: () => T | undefined | false | Promise<T | undefined | false>): Promise<T> {
  const end = Date.now() + 25_000;
  for (;;) {
    const found = await look();
    if (found) return found;
    if (Date.now() > end) throw new Error(`gave up waiting for ${what}: ${JSON.stringify(shown?.state)?.slice(-3000)}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

function open(posted: ToView[], remembered?: string): Chat {
  const connection = new Connection(folder, {
    find: (path) => findServer(path),
    start: async (path, signal) => startServer(await findProgram(program), path, signal),
  });
  return new Chat(connection, { post: (message) => posted.push(message), remembered: () => remembered, remember: () => {} });
}

const passed = (what: string) => console.log(`PASS ${what}`);

async function main(): Promise<void> {
  assert.equal(await findServer(folder), undefined);
  const posted: ToView[] = [];
  const chat = open(posted);
  shown = chat;
  assert.equal(await chat.open(false), false);
  assert.equal(await chat.open(true), true);
  const server = await until("the server's record", () => findServer(folder));
  assert.equal(server.url, (await startServer(await findProgram(program), folder)).url, "one server for the folder");
  passed("a server is started, recorded and found again");

  chat.setEditor({ label: "src/sum.ts", text: "Open in the editor: src/sum.ts" });
  chat.attach(selectionAttachment({ path: "src/sum.ts", startLine: 1, endLine: 2, language: "typescript", text: "one\ntwo" }));
  await chat.send("Hello there");
  const idle = () => !chat.state.running && chat.state;
  await until("the first answer", () => idle() && chat.state.rows.some((row) => row.kind === "assistant"));
  const [sent] = chat.state.rows;
  assert.ok(sent?.kind === "user" && sent.text.startsWith("Hello there") && sent.text.includes("src/sum.ts#L1-L2"), JSON.stringify(sent));
  assert.ok(sent.text.includes("Open in the editor: src/sum.ts"));
  assert.ok(posted.some((message) => message.type === "delta") || posted.some((message) => message.type === "row"));
  assert.deepEqual(chat.state.attachments, []);
  passed("a message goes with its selection and the open file, and the answer arrives");

  const second: ToView[] = [];
  const other = open(second, chat.id);
  await other.open(false);
  assert.equal(other.state.rows.length, chat.state.rows.length);

  const edit = (text: string) => `!tool write ${JSON.stringify({ path: "notes.md", content: text })}`;
  await chat.send(edit("first\n"), false);
  const asked = await until("the approval", () => chat.state.approvals[0]);
  assert.ok(asked.subject.includes("notes.md"), JSON.stringify(asked));
  assert.ok(asked.choices.some((choice) => choice.id === "once"));
  await until("the approval in the other client", () => other.state.approvals.length === 1);
  await chat.approve(asked.id, "once");
  await until("the edit", idle);
  assert.equal(await readFile(join(folder, "notes.md"), "utf8"), "first\n");
  await until("the other client to be done", () => !other.state.running && other.state.approvals.length === 0);
  const step = chat.state.rows.findLast((row) => row.kind === "tool");
  assert.ok(step?.kind === "tool" && step.state === "done" && step.files[0]?.file.endsWith("notes.md"), JSON.stringify(step));
  assert.deepEqual(step.files[0]?.lines, ["@@ -0,0 +1,1 @@", "+first"]);
  const [change] = await chat.changes();
  assert.ok(change && change.after === "first\n", JSON.stringify(change));
  passed("an edit is approved, shown with its change, and settled in both clients");

  await chat.send(edit("second\n"), false);
  const again = await until("the second approval", () => chat.state.approvals[0]);
  await chat.approve(again.id, "reject");
  await until("the refusal", idle);
  assert.equal(await readFile(join(folder, "notes.md"), "utf8"), "first\n");
  passed("a rejected edit changes nothing");

  await chat.send(`!tool bash ${JSON.stringify({ command: "sleep 30", description: "Wait" })}`, false);
  const waits = await until("the command", () => chat.state.approvals[0] ?? (chat.state.rows.at(-1)?.kind === "tool" && ("ran" as const)));
  if (waits !== "ran") await chat.approve(waits.id, "once");
  await until("the turn", () => chat.state.running);
  await chat.stop();
  await until("the stop", idle);
  passed("a running turn is stopped");

  await chat.send(`!tool bash ${JSON.stringify({ command: "sleep 20", description: "Work" })}`, false);
  const works = await until("the work", () => chat.state.approvals[0] ?? (chat.state.rows.at(-1)?.kind === "tool" && ("ran" as const)));
  if (works !== "ran") await chat.approve(works.id, "once");
  await until("the work to run", () => chat.state.running);
  const unread = (one: Chat, text: string) => one.state.rows.find((row) => row.kind === "user" && row.waiting && row.text === text);
  for (const text of ["use tabs", "never mind this"]) await chat.send(text, false);
  const [kept, dropped] = await until("both messages to wait", () => {
    const [first, second] = [unread(chat, "use tabs"), unread(chat, "never mind this")];
    return first && second && ([first, second] as const);
  });
  assert.equal(chat.state.changeable, true);
  await chat.edit(kept.id, "use spaces");
  assert.ok(unread(chat, "use spaces"), JSON.stringify(posted.at(-1)));
  await chat.remove(dropped.id);
  await until("the other client to follow", () => unread(other, "use spaces") && !other.state.rows.some((row) => row.id === dropped.id));
  // The agent answers what it had not read when it is stopped.
  await chat.stop();
  await until("the message to be read", () => idle() && !unread(chat, "use spaces"));
  posted.length = 0;
  await chat.edit(kept.id, "too late");
  assert.deepEqual(posted.map((message) => message.type), ["changed"]);
  assert.ok(posted[0]?.type === "changed" && posted[0].problem);
  const said = chat.state.rows.flatMap((row) => (row.kind === "user" ? [row.text] : []));
  assert.ok(said.includes("use spaces") && !said.includes("use tabs") && !said.includes("never mind this"), JSON.stringify(said));
  passed("a message the agent has not read is rewritten and taken back, in both clients");

  assert.ok((await chat.chats()).some((thread) => thread.id === chat.id));
  chat.dispose();
  other.dispose();
}

void main().catch((error: unknown) => {
  console.error(error);
  process.exit(1);
});
