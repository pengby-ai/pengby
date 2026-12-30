/**
 * Chromium with the extension and no DevTools client besides it. Playwright
 * makes every page it sees behave as the focused, shown one, so a tab in the
 * background never acts like one under it: Chromium then holds mouse moves
 * back for seconds, never answers a wheel, and drops the presses of a tab that
 * was never shown. Here the only client is the extension, as on a person's
 * computer, and the test sees the page through the browser tools.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { askPolicy, FakeBridge, type Outcome } from "./bridge";
import { EXTENSION, writeHostManifest } from "./extension";

const LOCAL_CHROMIUM = join(
  homedir(),
  "Library/Caches/ms-playwright/chromium-1200/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
);

const COMMENTS = 60;
/** What comment `index` says: long enough to wrap over several lines. */
export const comment = (index: number) =>
  `Comment ${index} explains at some length why the paper lanterns from booth ${index} lasted all evening while the others blew out, and what the maker said about the wax they use.`;

/** A discussion page: site chrome around it, a comment thread, and the editors such sites use. */
const discussion = `<!doctype html><html><head><meta charset="utf-8"><title>Lantern festival</title>
<style>body{margin:0;font:16px sans-serif}nav{float:left;width:240px}main{margin-left:260px;width:560px}[contenteditable]{min-height:48px;border:1px solid #888}</style></head><body>
<header><a href="#content">Skip to main content</a><a href="/">Lantern home</a><input type="search" aria-label="Search"><button>Log in</button></header>
<nav><ul>${Array.from({ length: 60 }, (_, index) => `<li><a href="/topic/${index}"><span>Topic number ${index}</span></a></li>`).join("")}</ul><hr></nav>
<main id="content"><h1>Which lanterns lasted?</h1>
<button id="limited">Post reply</button> <button id="quiet">Do nothing</button> <button id="choose">Attach</button><input id="file" type="file" hidden> <a href="/next">Next page</a>
<div role="banner" id="notice"></div><x-toasts></x-toasts>
<div id="plain" contenteditable role="textbox" aria-label="Plain editor">Old draft</div>
<x-editor></x-editor>
<div id="opens" contenteditable role="textbox" aria-label="Opening editor"></div>
<div id="refuses" contenteditable role="textbox" aria-label="Locked editor"></div>
<div id="unnamed" contenteditable></div>
${Array.from({ length: COMMENTS }, (_, index) => `<article><a href="/user/${index}">member_${index}</a><p>${comment(index)}</p><button aria-label="Upvote comment ${index}">▲</button><span>${index + 3}</span><button>Reply</button></article>`).join("")}
</main>
<script>
const by = (id) => document.getElementById(id);
window.heard = [];
for (const type of ["mousedown", "click", "wheel", "scroll"]) document.addEventListener(type, (event) => heard.push(type + (event.isTrusted ? "" : "*")), true);
by("limited").onclick = () => setTimeout(() => { by("notice").textContent = "Rate limit exceeded. Please wait 8 minutes and try again."; }, 30);
by("choose").onclick = () => by("file").click();
customElements.define("x-toasts", class extends HTMLElement { constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<p></p>"; } });
// Keeps its own text and caret, as large editors do. It learns of the caret from selectionchange, which the browser
// sends some time after the focus or key that moved it, and swallows text that arrives before.
class Model {
  constructor(element, starts) {
    let text = "", caret = starts;
    const draw = () => { element.textContent = text; if (text) element.getRootNode().getSelection?.()?.collapse(element.firstChild, text.length); };
    element.addEventListener("keydown", (event) => { if (event.key === "Backspace" && caret) { event.preventDefault(); if (text) caret = false; text = ""; draw(); } });
    element.addEventListener("beforeinput", (event) => { event.preventDefault(); if (caret && event.data) { text += event.data; draw(); } });
    element.ownerDocument.addEventListener("selectionchange", () => { if (element.getRootNode().activeElement === element) caret = true; });
  }
}
customElements.define("x-editor", class extends HTMLElement { constructor() { super(); const root = this.attachShadow({ mode: "open" });
  root.innerHTML = '<div id="inner" contenteditable role="textbox" aria-label="Shadow editor"></div>'; new Model(root.getElementById("inner"), false); } });
by("opens").addEventListener("beforeinput", (event) => event.preventDefault());
by("opens").addEventListener("click", () => { const real = document.createElement("div"); real.id = "opened"; real.contentEditable = "true"; real.setAttribute("role", "textbox"); real.setAttribute("aria-label", "Opened editor"); by("opens").replaceWith(real); real.focus(); });
by("refuses").addEventListener("beforeinput", (event) => event.preventDefault());
</script></body></html>`;

export interface Background {
  /** The chat's one tab, opened behind the browser's own and never shown. */
  tabID: string;
  origin: string;
  /** Runs a tool as a server does (its permission target first) and times the action itself. */
  tool(action: Record<string, unknown>): Promise<{ outcome: Outcome; ms: number }>;
  /** The same, for a tool that must succeed. */
  value(action: Record<string, unknown>): Promise<{ value: any; ms: number }>;
  /** What an expression gives in the page. */
  page(script: string): Promise<any>;
  close(): Promise<void>;
}

export async function openBackground(log?: string): Promise<Background> {
  const site = createServer((request, response) => {
    response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    response.end(request.url === "/next" ? "<!doctype html><title>Next</title><h1>The next page</h1><p>Another thread starts here.</p>" : discussion);
  });
  await new Promise<void>((done) => site.listen(0, "127.0.0.1", done));
  const address = site.address();
  const origin = `http://127.0.0.1:${typeof address === "object" && address ? address.port : 0}`;
  const bridge = await new FakeBridge().listen();
  const profile = mkdtempSync(join(tmpdir(), "haarness-background-e2e-"));
  writeHostManifest(profile);
  mkdirSync(join(profile, "Default"), { recursive: true });
  writeFileSync(join(profile, "Default", "Preferences"), JSON.stringify({ extensions: { ui: { developer_mode: true } } }));
  const executable = process.env.HAARNESS_E2E_CHROMIUM || (existsSync(LOCAL_CHROMIUM) ? LOCAL_CHROMIUM : chromium.executablePath());
  const browser = spawn(
    executable,
    [
      ...(process.env.HAARNESS_E2E_HEADED ? [] : ["--headless=new"]),
      `--user-data-dir=${profile}`,
      `--disable-extensions-except=${EXTENSION}`,
      `--load-extension=${EXTENSION}`,
      "--silent-debugger-extension-api",
      "--no-first-run",
      "--no-default-browser-check",
      "--use-mock-keychain",
      "--password-store=basic",
      "--window-size=1200,900",
      ...(process.env.CI ? ["--no-sandbox"] : []),
      "about:blank",
    ],
    { stdio: "ignore", env: { ...process.env, HAARNESS_E2E_RELAY: `127.0.0.1:${bridge.port}`, ...(log ? { HAARNESS_E2E_LOG: log } : {}) } },
  );
  const exited = new Promise<void>((done) => browser.once("exit", () => done()));

  const tool: Background["tool"] = async (action) => {
    const inspected = (await bridge.command({ action, inspect: true })).result.outcome;
    if (inspected.type === "failure") return { outcome: inspected, ms: 0 };
    const started = performance.now();
    const { result } = await bridge.command({ action, policy: askPolicy, target: inspected.result.value });
    return { outcome: result.outcome, ms: performance.now() - started };
  };
  const value: Background["value"] = async (action) => {
    const { outcome, ms } = await tool(action);
    if (outcome.type === "failure") throw new Error(outcome.message);
    return { value: outcome.result.value, ms };
  };
  const close = async () => {
    browser.kill();
    await exited;
    await bridge.close();
    site.closeAllConnections();
    await new Promise((done) => site.close(done));
    rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  };
  try {
    await bridge.wait((message) => message.type === "hello", 60_000);
    bridge.start();
    bridge.attach();
    const tab = await value({ type: "tabs.open", url: `${origin}/thread` });
    const tabID = tab.value.id;
    return {
      tabID,
      origin,
      tool,
      value,
      page: async (script) => (await value({ type: "evaluate", tabID, script })).value.value,
      close,
    };
  } catch (error) {
    await close();
    throw error;
  }
}

/** The ref on the first line that says `text`. */
export function ref(snapshot: { content: string }, text: string) {
  const line = snapshot.content.split("\n").find((entry) => entry.includes(text) && /@e\d+/.test(entry));
  if (!line) throw new Error(`No ref for ${text} in:\n${snapshot.content}`);
  return line.match(/@e\d+/)![0];
}
