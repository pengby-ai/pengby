/** The built extension: its manifest, its `.vsix`, and that it starts and declares what the manifest promises. */

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import { test } from "node:test";
import { inflateRawSync } from "node:zlib";
// @ts-expect-error -- a build script, without types
import { files, problems, root, vsix } from "../build/vsix.mjs";

const manifest = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));

/** A zip's files, read from its directory at the end as an editor does. */
function unzip(bytes: Buffer): Map<string, Buffer> {
  const end = bytes.lastIndexOf("PK\x05\x06", undefined, "latin1");
  const found = new Map<string, Buffer>();
  let at = bytes.readUInt32LE(end + 16);
  for (let left = bytes.readUInt16LE(end + 10); left > 0; left -= 1) {
    assert.equal(bytes.toString("latin1", at, at + 4), "PK\x01\x02");
    const packed = bytes.readUInt32LE(at + 20);
    const length = bytes.readUInt16LE(at + 28);
    const body = bytes.readUInt32LE(at + 42);
    const name = bytes.toString("utf8", at + 46, at + 46 + length);
    const start = body + 30 + bytes.readUInt16LE(body + 26) + bytes.readUInt16LE(body + 28);
    found.set(name, inflateRawSync(bytes.subarray(start, start + packed)));
    at += 46 + length + bytes.readUInt16LE(at + 30) + bytes.readUInt16LE(at + 32);
  }
  return found;
}

test("the manifest is one an editor takes", () => {
  assert.deepEqual(problems(manifest), []);
  assert.equal(`${manifest.publisher}.${manifest.name}`, "pengby.pengby-vscode");
  assert.notDeepEqual(problems({ ...manifest, version: "1", main: "./missing.js" }), []);
  assert.notDeepEqual(problems({ ...manifest, contributes: { ...manifest.contributes, commands: [] } }), []);
  const { properties } = manifest.contributes.configuration;
  assert.deepEqual(properties["pengby.openMode"].enum, ["panel", "terminal", "desktop"]);
  assert.equal(properties["pengby.openMode"].default, "panel");
  assert.equal(properties["pengby.path"].scope, "machine", "a project must not choose the program that is run");
  assert.equal(manifest.capabilities.untrustedWorkspaces.supported, false);
});

test("the extension has Pengby's version", async () => {
  const cargo = await readFile(join(root, "../../Cargo.toml"), "utf8");
  assert.equal(manifest.version, /\[workspace\.package\]\nversion = "([^"]+)"/.exec(cargo)![1]);
});

test("the package holds the extension and nothing else, the same each time", async () => {
  const { bytes } = await vsix();
  const contents = unzip(bytes);
  assert.deepEqual([...contents.keys()].sort(), ["[Content_Types].xml", "extension.vsixmanifest", ...files.map((file: string) => `extension/${file}`)].sort());
  const xml = contents.get("extension.vsixmanifest")!.toString();
  assert.match(xml, /<Identity Language="en-US" Id="pengby-vscode" Version="[\d.]+" Publisher="pengby"\/>/);
  assert.match(xml, /Id="Microsoft.VisualStudio.Code.Engine" Value="\^1\.90\.0"/);
  const shipped = JSON.parse(contents.get("extension/package.json")!.toString());
  assert.equal(shipped.devDependencies ?? shipped.scripts, undefined);
  assert.deepEqual(contents.get("extension/dist/extension.js"), await readFile(join(root, "dist/extension.js")));
  assert.ok(bytes.equals((await vsix()).bytes));
});

/** Stands in for the editor: anything asked for is a function that gives another stand-in, and what is registered is kept. */
function editor(folder?: string) {
  const commands = new Map<string, () => Promise<void>>();
  const views = new Map<string, unknown>();
  const errors: string[] = [];
  const bar = { text: "", tooltip: "", shown: false, show: () => (bar.shown = true), hide: () => (bar.shown = false), dispose() {} };
  const nothing = () => ({ dispose() {} });
  const events = new Proxy({}, { get: () => nothing }) as Record<string, unknown>;
  const uri = (fsPath: string) => ({ fsPath, scheme: "file", toString: () => `file://${fsPath}` });
  const api = {
    window: Object.assign(Object.create(events), {
      createStatusBarItem: () => bar,
      registerWebviewViewProvider: (id: string, provider: unknown) => (views.set(id, provider), nothing()),
      showErrorMessage: async (message: string) => void errors.push(message),
      visibleTextEditors: [],
      activeTextEditor: undefined,
    }),
    workspace: Object.assign(Object.create(events), {
      workspaceFolders: folder ? [{ uri: uri(folder), name: "project", index: 0 }] : undefined,
      getConfiguration: () => ({ get: (_: string, fallback: unknown) => fallback }),
      getWorkspaceFolder: () => undefined,
    }),
    commands: {
      registerCommand: (name: string, action: () => Promise<void>) => (commands.set(name, action), nothing()),
      executeCommand: async () => {},
    },
    languages: { getDiagnostics: () => [] },
    env: { openExternal: async () => true },
    Uri: { joinPath: (base: { fsPath: string }, ...parts: string[]) => uri(join(base.fsPath, ...parts)), parse: (text: string) => ({ toString: () => text }) },
    StatusBarAlignment: { Left: 1, Right: 2 },
  };
  return { api, commands, views, errors, bar, uri };
}

test("the bundle starts, with every command, view and state the manifest names", async () => {
  const require = createRequire(join(root, "package.json"));
  const Module = require("node:module") as { _load(request: string, ...rest: unknown[]): unknown };
  const load = Module._load;
  let current = editor("/no/such/project");
  Module._load = (request, ...rest) => (request === "vscode" ? current.api : load.call(Module, request, ...rest));
  const home = process.env.PENGBY_DATA_DIR;
  // Looks for servers in an empty place rather than among this computer's own.
  process.env.PENGBY_DATA_DIR = join(root, "no-such-folder");
  try {
    const path = join(root, "dist/extension.js");
    const start = () => {
      delete require.cache[path];
      const subscriptions: { dispose(): void }[] = [];
      const memory = { get: () => undefined, update: async () => {} };
      (require(path) as { activate(context: unknown): void }).activate({ subscriptions, extensionUri: current.uri(root), workspaceState: memory });
      return () => subscriptions.forEach((one) => one.dispose());
    };
    let stop = start();
    const declared = manifest.contributes.commands.map((one: { command: string }) => one.command);
    assert.deepEqual([...current.commands.keys()].sort(), declared.sort());
    assert.deepEqual([...current.views.keys()], [manifest.contributes.views.pengby[0].id]);
    assert.ok(current.bar.shown);
    assert.match(current.bar.text, /Pengby$/);
    await current.commands.get("pengby.sendSelection")!();
    assert.deepEqual(current.errors, ["Pengby: Open a file first."]);

    // The page can load only the extension's own files.
    const webview = { options: {}, html: "", cspSource: "vscode-resource:", asWebviewUri: (one: unknown) => one, onDidReceiveMessage() {}, postMessage: async () => true };
    (current.views.get("pengby.chat") as { resolveWebviewView(view: unknown): void }).resolveWebviewView({ webview, onDidDispose() {} });
    const policy = /Content-Security-Policy" content="([^"]+)"/.exec(webview.html)![1]!;
    assert.match(policy, /default-src 'none'/);
    assert.doesNotMatch(policy, /unsafe|connect-src|\*/);
    const nonce = /script-src 'nonce-([^']+)'/.exec(policy)![1]!;
    assert.equal(webview.html.match(/<script/g)!.length, 1);
    assert.ok(webview.html.includes(`<script nonce="${nonce}"`));
    stop();

    current = editor();
    stop = start();
    assert.ok(!current.bar.shown, "without a folder there is nothing to connect to");
    await current.commands.get("pengby.openChat")!();
    assert.match(current.errors[0]!, /Open a folder first/);
    stop();
  } finally {
    Module._load = load;
    if (home === undefined) delete process.env.PENGBY_DATA_DIR;
    else process.env.PENGBY_DATA_DIR = home;
  }
});
