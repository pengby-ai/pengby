/** The side bar view: its page, and the messages between it and the chat. */

import { randomBytes } from "node:crypto";
import * as vscode from "vscode";
import { fromView, toWire, type FromView, type ToView } from "./protocol.ts";

/** The view's page. Its script and style are the extension's own files, and it can reach nothing else. */
export function page(script: string, style: string, source: string, nonce: string): string {
  const policy = [
    "default-src 'none'",
    `style-src ${source}`,
    `script-src 'nonce-${nonce}'`,
    "base-uri 'none'",
    "form-action 'none'",
  ].join("; ");
  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${policy}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="${style}">
<title>Pengby</title>
</head>
<body class="empty">
<header><div class="heading"><div id="title">New chat</div><div id="about" class="quiet" hidden></div></div><div id="status" role="status" hidden></div></header>
<main id="log" tabindex="-1" aria-label="Chat"></main>
<div id="welcome">Ask about this project, or hand over a change to make. Select code and press the Send Selection keys to bring it along.</div>
<div id="asks" aria-live="polite"></div>
<p id="notice" role="alert" hidden></p>
<form id="composer">
<div id="chips"></div>
<textarea id="input" rows="2" aria-label="Message" placeholder="Message Pengby"></textarea>
<div class="actions"><button type="button" id="stop" class="secondary" hidden>Stop</button><button type="submit" id="send" class="primary">Send</button></div>
</form>
<script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

export class Panel implements vscode.WebviewViewProvider {
  static readonly id = "pengby.chat";
  private view?: vscode.WebviewView;
  private ready = false;
  private focusing = false;

  constructor(
    private readonly folder: vscode.Uri,
    private readonly receive: (message: FromView) => void,
  ) {}

  resolveWebviewView(view: vscode.WebviewView): void {
    this.view = view;
    this.ready = false;
    const dist = vscode.Uri.joinPath(this.folder, "dist");
    const { webview } = view;
    webview.options = { enableScripts: true, localResourceRoots: [dist] };
    const address = (name: string) => webview.asWebviewUri(vscode.Uri.joinPath(dist, name)).toString();
    webview.html = page(address("webview.js"), address("webview.css"), webview.cspSource, randomBytes(18).toString("base64url"));
    webview.onDidReceiveMessage((value: unknown) => {
      const message = fromView(value);
      if (!message) return;
      if (message.type === "ready") this.ready = true;
      this.receive(message);
      if (message.type === "ready" && this.focusing) this.focus();
    });
    view.onDidDispose(() => {
      this.view = undefined;
      this.ready = false;
    });
  }

  /** Dropped while no view is open: one that opens asks for everything. */
  post(message: ToView): void {
    if (this.ready) void this.view?.webview.postMessage(toWire(message));
  }

  /** Opens the view and puts the caret in the message box. */
  async reveal(): Promise<void> {
    this.focusing = true;
    await vscode.commands.executeCommand(`${Panel.id}.focus`);
    if (this.ready) this.focus();
  }

  private focus(): void {
    this.focusing = false;
    this.post({ type: "focus" });
  }
}
