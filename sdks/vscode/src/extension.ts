/** Pengby for VS Code, Cursor and Windsurf: the commands, the status bar item, and what ties them to a chat. */

import { stat } from "node:fs/promises";
import { basename, isAbsolute, join, relative, sep } from "node:path";
import * as vscode from "vscode";
import type { FileDiff } from "../../typescript/src/types.js";
import { Chat } from "./chat.ts";
import { desktopLink, findProgram, NotInstalled, startServer } from "./cli.ts";
import { Connection } from "./connection.ts";
import {
  countProblems,
  editorText,
  problemsText,
  reference,
  selectedLines,
  selectionAttachment,
  selectionText,
  type Problem,
} from "./context.ts";
import { findServer } from "./discovery.ts";
import { Panel } from "./panel.ts";
import type { FromView } from "./protocol.ts";

const CHANGES = "pengby-change";

const settings = () => vscode.workspace.getConfiguration("pengby");
const say = (error: unknown) => (error instanceof Error ? error.message : String(error));

class Pengby implements vscode.Disposable {
  private readonly chats = new Map<string, Chat>();
  private readonly status = vscode.window.createStatusBarItem("pengby.status", vscode.StatusBarAlignment.Right, 90);
  private readonly terminals = new Map<string, vscode.Terminal>();
  /** Texts shown in comparisons, by the address of their document. */
  private readonly texts = new Map<string, string>();
  private readonly panel: Panel;
  /** The folder the view shows: the active file's, and otherwise the one it was. */
  private folder?: vscode.WorkspaceFolder;

  constructor(private readonly context: vscode.ExtensionContext) {
    this.panel = new Panel(context.extensionUri, (message) => void this.run(() => this.receive(message)));
    const command = (name: string, action: () => unknown) =>
      vscode.commands.registerCommand(`pengby.${name}`, () => this.run(async () => void (await action())));
    context.subscriptions.push(
      this,
      this.status,
      vscode.window.registerWebviewViewProvider(Panel.id, this.panel, { webviewOptions: { retainContextWhenHidden: true } }),
      vscode.workspace.registerTextDocumentContentProvider(CHANGES, {
        provideTextDocumentContent: (uri) => this.texts.get(uri.toString()) ?? "",
      }),
      vscode.workspace.onDidCloseTextDocument((document) => this.texts.delete(document.uri.toString())),
      command("openChat", () => this.open()),
      command("newChat", () => this.newChat()),
      command("pickChat", () => this.pickChat()),
      command("sendSelection", () => this.sendSelection()),
      command("askDiagnostics", () => this.askDiagnostics()),
      command("showChanges", () => this.showChanges()),
      command("openDesktop", () => this.openDesktop()),
      command("openTerminal", () => this.openTerminal()),
      command("reconnect", () => this.connect()),
      vscode.window.onDidChangeActiveTextEditor(() => this.editorChanged()),
      vscode.window.onDidChangeTextEditorSelection(({ textEditor }) => {
        if (textEditor === vscode.window.activeTextEditor) this.editorChanged();
      }),
      vscode.window.onDidCloseTerminal((closed) => {
        for (const [folder, terminal] of this.terminals) if (terminal === closed) this.terminals.delete(folder);
      }),
      vscode.workspace.onDidChangeWorkspaceFolders(({ removed }) => {
        for (const folder of removed) {
          this.chats.get(folder.uri.fsPath)?.dispose();
          this.chats.delete(folder.uri.fsPath);
          if (this.folder?.uri.fsPath === folder.uri.fsPath) this.folder = undefined;
        }
        this.editorChanged();
        this.chat?.show();
        this.showStatus();
      }),
      vscode.workspace.onDidChangeConfiguration((change) => {
        if (change.affectsConfiguration("pengby.shareEditorContext")) this.editorChanged();
      }),
    );
    this.status.command = "pengby.openChat";
    this.editorChanged();
    this.showStatus();
    // Uses a server that runs. One is started only when asked for, or when the person set it so.
    const start = settings().get<boolean>("autoStart", false);
    void this.chat?.open(start).catch(() => {});
  }

  dispose(): void {
    for (const chat of this.chats.values()) chat.dispose();
    this.chats.clear();
  }

  /** Does something for the person, and tells them when it did not work. */
  private async run(action: () => Promise<void>): Promise<void> {
    try {
      await action();
    } catch (error) {
      this.panel.post({ type: "notice", text: say(error) });
      const choices = error instanceof NotInstalled ? ["Get Pengby", "Open Settings"] : [];
      const picked = await vscode.window.showErrorMessage(`Pengby: ${say(error)}`, ...choices);
      if (picked === "Get Pengby") await vscode.env.openExternal(vscode.Uri.parse("https://pengby.com"));
      if (picked === "Open Settings") await vscode.commands.executeCommand("workbench.action.openSettings", "pengby.path");
    }
  }

  /* Folders and chats */

  private get chat(): Chat | undefined {
    const folder = this.folder?.uri.fsPath;
    if (!folder) return undefined;
    const known = this.chats.get(folder);
    if (known) return known;
    const key = `chat:${folder}`;
    const connection = new Connection(
      folder,
      {
        find: (path) => findServer(path),
        start: async (path, signal) => startServer(await findProgram(settings().get<string>("path")), path, signal),
      },
      () => {
        this.showStatus();
        if (this.folder?.uri.fsPath === folder)
          this.panel.post({ type: "update", change: { connection: connection.state, detail: connection.detail } });
      },
    );
    const chat = new Chat(connection, {
      post: (message) => {
        if (this.folder?.uri.fsPath === folder) this.panel.post(message);
      },
      remembered: () => this.context.workspaceState.get<string>(key),
      remember: (id) => void this.context.workspaceState.update(key, id),
    });
    this.chats.set(folder, chat);
    return chat;
  }

  /** The chat, or an error that says why there is none. */
  private need(): Chat {
    const chat = this.chat;
    if (!chat) throw new Error("Open a folder first: a chat belongs to a project.");
    return chat;
  }

  private follow(folder: vscode.WorkspaceFolder | undefined): void {
    if (!folder || folder.uri.scheme !== "file" || folder.uri.fsPath === this.folder?.uri.fsPath) return;
    const first = !this.folder;
    this.folder = folder;
    const chat = this.chat;
    if (first) return;
    chat?.show();
    this.showStatus();
    void chat?.open(false).catch(() => {});
  }

  private showStatus(): void {
    const chat = this.chat;
    if (!chat) {
      this.status.hide();
      return;
    }
    const { state, detail } = chat.connection;
    const icon = { connected: "$(comment-discussion)", starting: "$(loading~spin)", disconnected: "$(circle-slash)" }[state];
    const words = {
      connected: "Connected to this folder's server",
      starting: "Starting this folder's server",
      disconnected: detail ?? "Not connected: a server starts when you open the chat",
    }[state];
    this.status.text = `${icon} Pengby`;
    this.status.tooltip = `${words}\n${chat.connection.folder}`;
    this.status.accessibilityInformation = { label: `Pengby: ${words}` };
    this.status.show();
  }

  /** What the editor shows, for the chat of its folder. */
  private editorChanged(): void {
    const editor = vscode.window.activeTextEditor;
    const folder = editor && vscode.workspace.getWorkspaceFolder(editor.document.uri);
    this.follow(folder ?? (this.folder ? undefined : vscode.workspace.workspaceFolders?.find(({ uri }) => uri.scheme === "file")));
    // The view itself takes the focus when a person writes: what they looked at before still counts.
    if (!editor && vscode.window.visibleTextEditors.length) return;
    if (!editor || !folder || !settings().get<boolean>("shareEditorContext", true)) {
      this.chat?.setEditor(undefined);
      return;
    }
    const path = this.path(editor.document.uri);
    const lines = editor.selection.isEmpty ? undefined : selectedLines(editor.selection.start, editor.selection.end);
    this.chat?.setEditor({ label: lines ? reference(path, ...lines) : path, text: editorText({ path, lines }) });
  }

  /** A file as the chat names it: relative to its folder, and whole outside it. */
  private path(uri: vscode.Uri): string {
    const folder = vscode.workspace.getWorkspaceFolder(uri)?.uri.fsPath;
    const inside = folder ? relative(folder, uri.fsPath) : uri.fsPath;
    return sep === "/" ? inside : inside.replaceAll(sep, "/");
  }

  /* Commands */

  private async open(): Promise<void> {
    const mode = settings().get<string>("openMode", "panel");
    if (mode === "terminal") return void (await this.openTerminal());
    if (mode === "desktop") return this.openDesktop();
    this.need();
    await this.panel.reveal();
    await this.connect();
  }

  private async connect(): Promise<void> {
    await this.need().open(true);
  }

  private async newChat(): Promise<void> {
    const chat = this.need();
    await chat.pick(undefined);
    await this.panel.reveal();
    await chat.open(true);
  }

  private async pickChat(): Promise<void> {
    const chat = this.need();
    const threads = await chat.chats();
    const picked = await vscode.window.showQuickPick(
      threads.map((thread) => ({
        label: thread.title || "Untitled chat",
        description: new Date(thread.updatedAt).toLocaleString(),
        detail: thread.id === chat.id ? "Open now" : undefined,
        id: thread.id,
      })),
      { title: "Chats in this project", placeHolder: threads.length ? "Pick a chat" : "There are no chats yet", matchOnDescription: true },
    );
    if (!picked) return;
    await chat.pick(picked.id);
    await this.panel.reveal();
  }

  private editor(): vscode.TextEditor {
    const editor = vscode.window.activeTextEditor;
    if (!editor) throw new Error("Open a file first.");
    this.follow(vscode.workspace.getWorkspaceFolder(editor.document.uri));
    return editor;
  }

  private async sendSelection(): Promise<void> {
    const { document, selection } = this.editor();
    // With nothing selected, the line the caret is in.
    const [startLine, endLine] = selectedLines(selection.start, selection.end);
    const range = new vscode.Range(startLine - 1, 0, endLine - 1, document.lineAt(endLine - 1).text.length);
    const selected = {
      path: this.path(document.uri),
      startLine,
      endLine,
      language: document.languageId,
      text: document.getText(range),
    };
    if (settings().get<string>("openMode") === "terminal") {
      this.paste(await this.openTerminal(), `${selectionText(selected)}\n`);
      return;
    }
    const chat = this.need();
    chat.attach(selectionAttachment(selected));
    await this.panel.reveal();
    await chat.open(true);
  }

  private async askDiagnostics(): Promise<void> {
    const { document } = this.editor();
    const severities = new Map([
      [vscode.DiagnosticSeverity.Error, "error" as const],
      [vscode.DiagnosticSeverity.Warning, "warning" as const],
    ]);
    const problems = vscode.languages.getDiagnostics(document.uri).flatMap((found): Problem[] => {
      const severity = severities.get(found.severity);
      if (!severity) return [];
      const code = typeof found.code === "object" ? found.code.value : found.code;
      return [
        {
          severity,
          line: found.range.start.line + 1,
          column: found.range.start.character + 1,
          message: found.message,
          source: found.source,
          code: code === undefined ? undefined : String(code),
        },
      ];
    });
    const path = this.path(document.uri);
    const text = problemsText(path, problems);
    if (!text) {
      void vscode.window.showInformationMessage(`Pengby: ${basename(path)} has no errors or warnings.`);
      return;
    }
    const ask = "What causes these problems, and how should they be fixed?";
    if (settings().get<string>("openMode") === "terminal") {
      this.paste(await this.openTerminal(), `${ask}\n\n${text}`);
      return;
    }
    const chat = this.need();
    chat.attach({ id: `problems:${path}`, label: `${basename(path)}: ${countProblems(problems)}`, text });
    await this.panel.reveal();
    await chat.send(ask);
  }

  private async openDesktop(): Promise<void> {
    const chat = this.need();
    const link = desktopLink(chat.connection.folder, chat.id);
    // As text: a Uri writes the folder's slashes and spaces its own way, which Desktop reads as well.
    if (!(await vscode.env.openExternal(vscode.Uri.parse(link, true))))
      throw new Error("Pengby Desktop did not open. The command pengby desktop, in a terminal, installs it.");
  }

  /** The terminal UI of this folder, in a terminal beside the editor. One that is open is shown again. */
  private async openTerminal(): Promise<vscode.Terminal> {
    const { folder } = this.need().connection;
    let terminal = this.terminals.get(folder);
    if (!terminal || terminal.exitStatus) {
      terminal = vscode.window.createTerminal({
        name: "Pengby",
        shellPath: await findProgram(settings().get<string>("path")),
        cwd: folder,
        iconPath: vscode.Uri.joinPath(this.context.extensionUri, "media", "pengby.svg"),
        location: { viewColumn: vscode.ViewColumn.Beside },
      });
      this.terminals.set(folder, terminal);
    }
    terminal.show();
    return terminal;
  }

  /** Puts text in the terminal UI's message box as one paste, unsent. */
  private paste(terminal: vscode.Terminal, text: string): void {
    // An escape inside the text would end the paste, and what follows would be typed as keys.
    // oxlint-disable-next-line no-control-regex
    const plain = text.replace(/[\u0000-\u0008\u000b-\u001f\u007f\u009b]/g, "");
    terminal.sendText(`\u001b[200~${plain}\u001b[201~`, false);
  }

  /* Changes */

  private async showChanges(): Promise<void> {
    const changes = await this.need().changes();
    if (!changes.length) {
      void vscode.window.showInformationMessage("Pengby: the last turn changed no files.");
      return;
    }
    const picked =
      changes.length === 1
        ? changes[0]
        : (
            await vscode.window.showQuickPick(
              changes.map((change) => ({ label: change.file, description: `+${change.additions} −${change.deletions}`, change })),
              { title: "Changed in the last turn" },
            )
          )?.change;
    if (picked) await this.compare(picked, "last turn");
  }

  private async compare(change: FileDiff, when: string): Promise<void> {
    if (change.binary) throw new Error(`${change.file} is not text, so there is nothing to compare.`);
    if (typeof change.before !== "string" && typeof change.after !== "string") {
      if (!change.patch) throw new Error(`${change.file} is too large to compare here. Pengby Desktop shows it in parts.`);
      const document = await vscode.workspace.openTextDocument({ language: "diff", content: change.patch });
      await vscode.window.showTextDocument(document, { preview: true });
      return;
    }
    const id = Date.now().toString(36);
    const side = (name: string, text: string) => {
      // The path keeps its extension, so both sides are coloured as the file is.
      const uri = vscode.Uri.from({ scheme: CHANGES, path: `/${change.file.replace(/^\/+/, "")}`, query: `${name}-${id}` });
      this.texts.set(uri.toString(), text);
      return uri;
    };
    await vscode.commands.executeCommand(
      "vscode.diff",
      side("before", change.before ?? ""),
      side("after", change.after ?? ""),
      `${basename(change.file)} (${when})`,
      { preview: true },
    );
  }

  /* The view */

  private async receive(message: FromView): Promise<void> {
    const chat = this.chat;
    if (!chat) {
      if (message.type !== "ready") this.need();
      this.panel.post({
        type: "state",
        connection: "disconnected",
        detail: "Open a folder to chat about it.",
        rows: [],
        running: false,
        text: "",
        approvals: [],
        questions: [],
        attachments: [],
      });
      return;
    }
    switch (message.type) {
      case "ready":
        chat.show();
        await chat.open(false).catch(() => {});
        break;
      case "connect":
        await chat.open(true);
        break;
      case "send":
        await chat.send(message.text, message.editor);
        break;
      case "stop":
        await chat.stop();
        break;
      case "approve":
        await chat.approve(message.id, message.choice);
        break;
      case "answer":
        await chat.answer(message.id, message.text);
        break;
      case "detach":
        chat.detach(message.id);
        break;
      case "edit":
        await chat.edit(message.row, message.text);
        break;
      case "remove":
        await chat.remove(message.row);
        break;
      case "open":
        await this.openFile(chat.connection.folder, message.path, message.line);
        break;
      case "diff": {
        const change = chat.change(message.row, message.file);
        if (change) await this.compare(change, "this step");
        break;
      }
      case "link":
        await vscode.env.openExternal(vscode.Uri.parse(message.url, true));
        break;
    }
  }

  /** Opens a file an answer names. Only one inside the project: the name came from a model. */
  private async openFile(folder: string, path: string, line?: number): Promise<void> {
    const file = isAbsolute(path) ? path : join(folder, path);
    const inside = relative(folder, file);
    if (inside.startsWith("..") || isAbsolute(inside)) throw new Error(`${path} is outside this project.`);
    if (!(await stat(file).then((found) => found.isFile(), () => false))) throw new Error(`There is no file ${path} in this project.`);
    const at = Math.max(0, (line ?? 1) - 1);
    await vscode.window.showTextDocument(vscode.Uri.file(file), {
      preview: true,
      viewColumn: vscode.ViewColumn.One,
      ...(line ? { selection: new vscode.Range(at, 0, at, 0) } : {}),
    });
  }
}

export function activate(context: vscode.ExtensionContext): void {
  new Pengby(context);
}

export function deactivate(): void {}
