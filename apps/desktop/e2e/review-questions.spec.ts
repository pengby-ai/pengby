import { test, expect, _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { createServer, type Server, type ServerResponse } from "node:http";
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";

/*
 * Questions asked under a line of the diff in Review: the real window, the
 * real server and its /btw stream, and a model of this test's own that
 * streams word by word and keeps what it was asked.
 *
 * HAARNESS_REVIEW_SHOTS=<folder> keeps the light, dark, French and Arabic shots.
 */
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const shots = process.env.HAARNESS_REVIEW_SHOTS;
const mod = process.platform === "darwin" ? "Meta" : "Control";
// One window goes through them all: each builds on the cards before it.
test.describe.configure({ mode: "serial" });
let app: ElectronApplication;
let page: Page;
let root: string;
let project: string;
let env: Record<string, string>;
let model: Server;
let errors: string[] = [];
/** The side questions the model was asked, its latest message last. */
const asked: string[][] = [];
/** Answers held open mid-stream, until the test lets them end. */
const held = new Set<ServerResponse>();

const before = `import { createServer } from "node:http";

const retries = 3;

export function delay(attempt: number) {
  return attempt * 1000;
}

export async function fetchWithRetry(url: string) {
  for (let attempt = 0; attempt < retries; attempt++) {
    const response = await fetch(url);
    if (response.ok) return response;
    await sleep(delay(attempt));
  }
  throw new Error("Gave up on " + url);
}
`;
const after = `import { createServer } from "node:http";

const retries = 5;

export function delay(attempt: number) {
  const base = Math.min(30_000, 500 * 2 ** attempt);
  return base / 2 + Math.random() * (base / 2);
}

export async function fetchWithRetry(url: string) {
  for (let attempt = 0; attempt < retries; attempt++) {
    const response = await fetch(url);
    if (response.ok) return response;
    await sleep(delay(attempt));
  }
  throw new Error("Gave up on " + url);
}
`;
const answers: [RegExp, string][] = [
  [/Why the random half/, "It spreads the retries out. Without it, clients that failed together would **retry together** and hit the server at the same moment.\n\n- The wait doubles each time, up to 30 seconds.\n- Half of it is fixed, so no retry comes too soon."],
  [/What is the longest wait/, "Thirty seconds: `Math.min` caps `base`, and the random half never goes above it."],
  [/Is row 12 needed/, "Row 12 keeps the table in order."],
  [/Keep writing/, "This answer goes on "],
];

const review = () => page.locator(".review");
const card = () => page.locator(".review-thread");
const form = () => page.locator("form.diff-comment");
const comment = () => page.getByRole("textbox", { name: "Review comment", exact: true });
const followUp = (scope = card()) => scope.getByRole("textbox", { name: "Ask a follow-up", exact: true });
const composer = () => page.getByRole("textbox", { name: "Message", exact: true });
const plus = (file: string, line: number) =>
  review().getByRole("button", { name: `Comment on ${file} line ${line}`, exact: true }).last();
const settings = (value: Record<string, unknown>) =>
  page.evaluate((next) => window.haarness.preferences(next as never), value);

test.beforeAll(async () => {
  model = createServer(async (request, response) => {
    if (request.method === "GET") {
      response.writeHead(200, { "Content-Type": "application/json" });
      return void response.end(JSON.stringify({ data: [{ id: "house-1", supported_parameters: ["tools"] }] }));
    }
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(Buffer.from(chunk));
    const messages = (JSON.parse(Buffer.concat(chunks).toString()).messages as { role: string; content?: unknown }[]).map(
      (message) => (typeof message.content === "string" ? message.content : JSON.stringify(message.content ?? "")),
    );
    const latest = messages.at(-1) ?? "";
    const titling = messages.some((text) => text.includes("Write a title"));
    const line = titling ? undefined : answers.find(([when]) => when.test(latest));
    if (line) asked.push(messages);
    const send = (delta: unknown, finish: string | null = null) =>
      response.write("data: " + JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] }) + "\n\n");
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    for (const word of (titling ? "Retry pacing" : (line?.[1] ?? "Ready when you are.")).split(/(?<= )/)) {
      send({ content: word });
      await new Promise((done) => setTimeout(done, 12));
    }
    if (line && /Keep writing/.test(latest)) {
      held.add(response);
      await new Promise<void>((done) => response.on("close", done));
      held.delete(response);
      return;
    }
    send({}, "stop");
    response.end("data: [DONE]\n\n");
  }).listen(0, "127.0.0.1");
  await new Promise<void>((done) => model.once("listening", done));
  const { port } = model.address() as { port: number };

  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-review-questions-")));
  project = join(root, "project");
  await mkdir(join(project, "src"), { recursive: true });
  await mkdir(join(project, ".haarness"));
  await writeFile(
    join(project, ".haarness/config.toml"),
    '[defaults]\nprovider="house"\nmodel="house-1"\n[lsp]\nenabled=false\n' +
      `[providers.house]\nname="House models"\nprotocol="openai-chat-completions"\nbase_url="http://127.0.0.1:${port}/v1"\nrequires_auth=false\ntools=true\n`,
  );
  await writeFile(join(project, "src/retry.ts"), before);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: project, stdio: "ignore" });
  git("init", "-b", "main");
  git("add", ".");
  git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "-m", "fixture");
  await writeFile(join(project, "src/retry.ts"), after);
  await writeFile(
    join(project, "src/table.ts"),
    Array.from({ length: 400 }, (_, index) => `export const row${index + 1} = ${index + 1};`).join("\n") + "\n",
  );
  env = {
    ...isolatedEnv(["ELECTRON_RUN_AS_NODE", "ELECTRON_RENDERER_URL"]),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "home"),
    HAARNESS_DATA_DIR: join(root, "data"),
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
  };
  app = await electron.launch({ args: ["."], env, timeout: 60000 });
  page = await app.firstWindow();
  page.setDefaultTimeout(10000);
  page.on("pageerror", (error) => errors.push(error.message));
  await app.evaluate(({ dialog, BrowserWindow }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
    BrowserWindow.getAllWindows()[0]?.setSize(1440, 900);
  }, project);
  await page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60000 });
  await settings({ diffLayout: "unified" });
  await page.getByRole("button", { name: "Show side panel", exact: true }).click();
  await page.getByRole("region", { name: "Open a project panel" }).getByRole("button", { name: "Open Review", exact: true }).click();
  await expect(review()).toContainText("retry.ts");
});

test.afterAll(async () => {
  test.setTimeout(120000);
  await app?.evaluate(({ BrowserWindow }) => {
    for (const window of BrowserWindow.getAllWindows()) window.destroy();
  }).catch(() => {});
  await app?.close().catch(() => {});
  try { execFileSync(binary, ["--workspace", project, "serve", "--stop"], { env, stdio: "ignore", timeout: 30000 }); } catch {}
  stopChatHome(binary, env);
  model?.closeAllConnections();
  model?.close();
  if (root) await rm(root, { recursive: true, force: true, maxRetries: 10 }).catch(() => {});
});
test.beforeEach(() => { errors = []; });
test.afterEach(() => { expect(errors).toEqual([]); });

/** Nothing in a card is cut off by it, by its row, or by the rows around it. */
async function whole() {
  const problems = await page.evaluate(() => {
    const found: string[] = [];
    for (const card of document.querySelectorAll<HTMLElement>(".diff-comment")) {
      const box = card.getBoundingClientRect();
      const row = card.closest<HTMLElement>(".review-row")!;
      if (box.bottom > row.getBoundingClientRect().bottom + 1) found.push("the card hangs out of its row");
      const next = [...row.parentElement!.children]
        .map((item) => item.getBoundingClientRect())
        .filter((item) => item.top > row.getBoundingClientRect().top)
        .sort((a, b) => a.top - b.top)[0];
      if (next && next.top < box.bottom - 1) found.push("the next line covers the card");
      for (const item of card.querySelectorAll<HTMLElement>("button, p, textarea, kbd")) {
        const inner = item.getBoundingClientRect();
        if (!inner.width) continue;
        if (inner.left < box.left - 1 || inner.right > box.right + 1 || inner.bottom > box.bottom + 1)
          found.push("cut off: " + (item.textContent || item.getAttribute("aria-label")));
        if (item.matches("button") && item.scrollWidth > item.clientWidth + 1) found.push("clipped words: " + item.textContent);
      }
    }
    return found;
  });
  expect(problems).toEqual([]);
}

async function shoot(name: string) {
  if (!shots) return;
  await mkdir(shots, { recursive: true });
  await page.mouse.move(0, 0);
  await expect(page.locator(".toast")).toHaveCount(0);
  await page.waitForTimeout(250);
  await page.screenshot({ path: join(shots, name + ".png") });
}

test("Ask answers under the line, with its file, lines and hunk, and follow-ups keep the thread", async () => {
  await plus("src/retry.ts", 6).click();
  await expect(comment()).toBeFocused();
  const ask = form().getByRole("button", { name: "Ask", exact: true });
  await expect(ask).toBeDisabled();
  // Shift+click on another line takes in the lines between.
  await plus("src/retry.ts", 7).click({ modifiers: ["Shift"] });
  await expect(form().locator(".diff-comment-label")).toHaveText("src/retry.ts:6-7");
  await expect(page.locator(".diff-line.asked")).toHaveCount(2);
  await expect(comment()).toBeFocused();
  await comment().fill("Why the random half?");
  await whole();
  await shoot("review-composer-light");
  await ask.click();

  // The card takes the box's place, keeps the keyboard, and streams.
  await expect(form().filter({ has: comment() })).toHaveCount(0);
  await expect(card()).toHaveAttribute("aria-label", "Questions about src/retry.ts:6-7");
  await expect(followUp()).toBeFocused();
  await expect(card()).toContainText("no retry comes too soon.", { timeout: 30000 });
  await expect(card().locator("strong")).toHaveText("retry together");
  const first = asked.at(-1)!.at(-1)!;
  expect(first).toContain('lines 6 to 7 of \\"src/retry.ts\\"'.replaceAll("\\", first.includes('\\"') ? "\\" : ""));
  expect(first).toContain("+  const base = Math.min(30_000, 500 * 2 ** attempt);");
  expect(first).toContain("@@ -1,");
  expect(first).toContain("-  return attempt * 1000;");
  expect(first).toContain("Why the random half?");
  // The chat itself is untouched: this was a side question.
  await expect(page.locator(".transcript .message.assistant")).toHaveCount(0);

  await followUp().fill("What is the longest wait?");
  await followUp().press("Enter");
  await expect(card().locator(".review-turn")).toHaveCount(2);
  await expect(card()).toContainText("the random half never goes above it.", { timeout: 30000 });
  const second = asked.at(-1)!;
  expect(second.at(-1)).not.toContain("@@ -1,");
  expect(second.join("\n")).toContain("Why the random half?");
  expect(second.join("\n")).toContain("retry together");
  await whole();
});

test("an answer is copied or put in the message, and Add to message still takes a comment", async () => {
  const turn = card().locator(".review-turn").last();
  await turn.getByRole("button", { name: "Copy", exact: true }).click();
  await expect(turn.getByRole("button", { name: "Copied", exact: true })).toBeVisible();
  expect(await app.evaluate(({ clipboard }) => clipboard.readText())).toMatch(/^Thirty seconds:/);
  await turn.getByRole("button", { name: "Add to chat", exact: true }).click();
  await expect(page.locator(".toast").filter({ hasText: "Answer added to your message" })).toBeVisible();
  await expect(composer()).toHaveValue(
    /^Asked about src\/retry\.ts:6-7 \(updated\): What is the longest wait\?\n\n> Thirty seconds: /,
  );
  await expect(card()).toBeVisible();

  // What is typed in a card's box can be a comment on its lines instead.
  await followUp().fill("Name the cap.");
  await followUp().press(`${mod}+Enter`);
  await expect(composer()).toHaveValue(/Review comment on src\/retry\.ts:6-7 \(updated\):\nName the cap\.$/);
  await expect(followUp()).toHaveValue("");

  await plus("src/retry.ts", 3).click();
  await comment().fill("Five may be too many.");
  await comment().press(`${mod}+Enter`);
  await expect(comment()).toHaveCount(0);
  await expect(composer()).toHaveValue(/Review comment on src\/retry\.ts:3 \(updated\):\nFive may be too many\.$/);
  await composer().fill("");
});

test("Stop ends an answer and Retry asks it again; the keys ask without the mouse", async () => {
  await plus("src/retry.ts", 11).click();
  await comment().fill("Keep writing");
  await comment().press(`${mod}+Shift+Enter`);
  const second = card().filter({ hasText: "src/retry.ts:11" });
  await expect(second).toContainText("This answer goes on", { timeout: 30000 });
  await expect(second.getByRole("button", { name: "Copy", exact: true })).toHaveCount(0);
  await expect.poll(() => held.size).toBe(1);
  await second.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(second).toContainText("Stopped");
  // Stop reaches the model, not only the window.
  await expect.poll(() => held.size).toBe(0);
  await expect(second).toContainText("This answer goes on");
  await second.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(second).toContainText("This answer goes on", { timeout: 30000 });
  await expect(second.locator(".review-turn")).toHaveCount(1);

  // Folded it still says what it is doing; × puts it away and ends the answer.
  await followUp(second).press("Escape");
  await expect(second.locator(".review-thread-toggle")).toBeFocused();
  await expect(second.locator(".review-thread-toggle")).toHaveAttribute("aria-expanded", "false");
  await expect(second).toContainText("Keep writing");
  await expect(second).toContainText("Thinking…");
  await whole();
  await second.getByRole("button", { name: "Close questions", exact: true }).click();
  await expect(card()).toHaveCount(1);
  await expect.poll(() => held.size).toBe(0);
  await expect(plus("src/retry.ts", 11)).toBeFocused();
});

test("cards stay through scrolling, other files, layouts and a refresh", async () => {
  await page.getByRole("button", { name: "Toggle changed files", exact: true }).click();
  const file = (name: string) => page.locator(".review .file-entry").filter({ hasText: name });
  await file("src/table.ts").click();
  await plus("src/table.ts", 12).click();
  await comment().fill("Is row 12 needed?");
  await form().getByRole("button", { name: "Ask", exact: true }).click();
  const row = card().filter({ hasText: "src/table.ts:12" });
  await expect(row).toContainText("keeps the table in order.", { timeout: 30000 });
  await followUp(row).fill("Half a thought");
  await composer().focus();
  const pane = page.locator(".review .diff-content");
  await pane.evaluate((element) => { element.scrollTop = element.scrollHeight; });
  await expect(plus("src/table.ts", 400)).toBeVisible();
  await expect(card()).toHaveCount(0);
  await pane.evaluate((element) => { element.scrollTop = 0; });
  await expect(row).toContainText("keeps the table in order.");
  await expect(followUp(row)).toHaveValue("Half a thought");
  // Coming back into view does not take the keyboard from the message.
  await expect(composer()).toBeFocused();
  await whole();

  await settings({ diffLayout: "split" });
  await file("src/retry.ts").click();
  await expect(card()).toContainText("What is the longest wait?");
  await whole();
  await page.getByRole("button", { name: "Refresh changes", exact: true }).click();
  await expect(card()).toContainText("the random half never goes above it.");
  await settings({ diffLayout: "unified" });

  // The code moved on: the card says so while its line reads otherwise, and
  // stays above the diff once the diff has no such line.
  await writeFile(join(project, "src/retry.ts"), after.replace("base / 2 + Math.random() * (base / 2)", "base"));
  await page.getByRole("button", { name: "Refresh changes", exact: true }).click();
  await expect(card()).toContainText("This line has changed since you asked.");
  await writeFile(join(project, "src/retry.ts"), before.replace("Gave up on ", "Stopped trying "));
  await page.getByRole("button", { name: "Refresh changes", exact: true }).click();
  await expect(card()).toContainText("the random half never goes above it.");
  await writeFile(join(project, "src/retry.ts"), after);
  await page.getByRole("button", { name: "Refresh changes", exact: true }).click();
  await expect(card()).not.toContainText("This line has changed since you asked.");
  await whole();
});

test("cards read well in dark, light, French and Arabic", async () => {
  await page.getByRole("button", { name: "Toggle changed files", exact: true }).click();
  await plus("src/retry.ts", 3).click();
  await comment().fill("Why five?");
  for (const theme of ["dark", "light"] as const) {
    await settings({ theme });
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await whole();
    await shoot(`review-inline-qa-${theme}`);
  }
  for (const language of ["fr", "ar"]) {
    await settings({ language });
    await expect(page.locator("html")).toHaveAttribute("lang", language);
    await expect(page.locator("html")).toHaveAttribute("dir", language === "ar" ? "rtl" : "ltr");
    await expect(card()).toHaveCount(1);
    await whole();
    await shoot(`review-inline-qa-${language}`);
    // Code keeps its own direction; the card's words follow the language.
    expect(await page.locator(".diff-line").first().evaluate((line) => getComputedStyle(line).direction)).toBe("ltr");
    expect(await card().evaluate((item) => getComputedStyle(item).direction)).toBe(language === "ar" ? "rtl" : "ltr");
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0]?.setSize(1000, 800));
    await settings({ diffLayout: "split" });
    await page.waitForTimeout(300);
    await whole();
    await shoot(`review-inline-qa-${language}-narrow`);
    await settings({ diffLayout: "unified" });
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0]?.setSize(1440, 900));
  }
  await settings({ language: "en" });
});
