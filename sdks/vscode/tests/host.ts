/**
 * Runs inside a real editor beside the installed extension (`scripts/test-vscode.py --editor`): uses its commands as a
 * person does and reads from the folder's server what they sent.
 */
import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
import { join } from "node:path";
import * as vscode from "vscode";
import { Api } from "../../typescript/src/api.js";
import { findServer } from "../src/discovery.ts";

async function until<T>(what: string, look: () => T | undefined | false | Promise<T | undefined | false>): Promise<T> {
  const end = Date.now() + 40_000;
  for (;;) {
    const found = await look();
    if (found) return found;
    if (Date.now() > end) throw new Error(`gave up waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

const tell = (line: string) => appendFileSync(join(__dirname, "result.txt"), `${line}\n`);

/** Runs a command of the extension. One that failed waits for the person to close its message, so it never returns. */
async function command(name: string): Promise<void> {
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`pengby.${name} did not finish`)), 20_000);
  });
  await Promise.race([vscode.commands.executeCommand(`pengby.${name}`), late]).finally(() => clearTimeout(timer));
}

async function commands(): Promise<void> {
  const extension = vscode.extensions.getExtension("pengby.pengby-vscode");
  assert.ok(extension, "the extension is installed");
  await until("the extension to start", () => extension.isActive);
  const folder = vscode.workspace.workspaceFolders![0]!;
  const known = await vscode.commands.getCommands(true);
  for (const { command: name } of extension.packageJSON.contributes.commands as { command: string }[]) assert.ok(known.includes(name), name);
  tell("PASS the installed extension starts and has its commands");

  assert.equal(await findServer(folder.uri.fsPath), undefined, "no server is started unasked");
  await command("openChat");
  const server = await until("a server", () => findServer(folder.uri.fsPath));
  const api = new Api({ baseUrl: server.url, token: server.token });
  tell("PASS opening the chat starts the folder's server");

  const editor = await vscode.window.showTextDocument(vscode.Uri.joinPath(folder.uri, "src/sum.ts"));
  editor.selection = new vscode.Selection(0, 0, 2, 0);
  await command("sendSelection");
  await vscode.window.showTextDocument(editor.document);
  // Known problems, whatever language support this editor has.
  const reported = vscode.languages.createDiagnosticCollection("test");
  reported.set(editor.document.uri, [
    new vscode.Diagnostic(new vscode.Range(3, 6, 3, 11), "Type 'number' is not assignable to type 'string'.", vscode.DiagnosticSeverity.Error),
  ]);
  await command("askDiagnostics");
  const said = await until("the message", async () => {
    const [thread] = await api.listThreads({});
    if (!thread) return undefined;
    const items = await api.listItems(thread.id, {});
    const texts = items.flatMap(({ data }) => (data.type === "user_message" ? [data.text] : []));
    return items.some(({ data }) => data.type === "assistant_message") ? texts.join("\n") : undefined;
  });
  for (const part of [
    "What causes these problems",
    "src/sum.ts#L1-L2\n```typescript\nexport const sum",
    "- error src/sum.ts:4:7: Type 'number' is not assignable to type 'string'.",
  ])
    assert.ok(said.includes(part), `${part}\n--- not in ---\n${said}`);
  assert.ok(!said.includes("Open in the editor"), "the attached lines are not told a second time");
  tell("PASS a selection and a file's problems reach the chat");

  await command("openTerminal");
  await until("the terminal", () => vscode.window.terminals.some((terminal) => terminal.name === "Pengby"));
  tell("PASS the terminal UI opens in a terminal");
}

export async function run(): Promise<void> {
  try {
    await commands();
    tell("DONE");
  } catch (error) {
    tell(`FAIL ${error instanceof Error ? (error.stack ?? error.message) : String(error)}`);
    throw error;
  }
}
