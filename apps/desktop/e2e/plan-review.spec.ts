import { test, expect, _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { mkdtemp, mkdir, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { Server } from "node:http";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";
import { scriptedModel } from "./fixtures/scripted-model";

// A plan that waits for the person, in a real Desktop against a real server: approved, approved with a fresh
// context, sent back and put away, by pointer and by keyboard, across a reload and from another client. Then the
// report of finished work, its files and what it offers to do next.
test.describe.configure({ mode: "serial" });

let app: ElectronApplication, page: Page, client: Pengby;
let model: Server, root: string, workspace: string;
let env: Record<string, string>;
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const shots = process.env.HAARNESS_SCREENSHOTS;
const errors: string[] = [];

const PLAN = {
  kind: "plan",
  title: "Retry uploads that fail on a flaky network",
  summary:
    "A failed upload is tried twice more, a little later each time, before anyone is told. What the person sees while a file uploads stays as it is.",
  body: [
    "## Approach",
    "",
    "Wrap the request in `retry()` and wait longer after each failure, up to a cap of eight seconds:",
    "",
    "$$t_n = \\min(8,\\; 0.5 \\cdot 2^n)$$",
    "",
    "```mermaid",
    "flowchart LR",
    "  A[Upload] --> B{Worked?}",
    "  B -- yes --> C[Done]",
    "  B -- no --> D[Wait] --> A",
    "```",
    "",
    "## Files",
    "",
    "| File | Change |",
    "| --- | --- |",
    "| `src/upload.ts` | Calls `retry()` around the request |",
    "| `src/retry.ts` | New: the wait and the limit |",
    "",
    "## Risks",
    "",
    "- A server that took the file and lost the answer gets it twice, so each upload carries one id.",
    "",
    "## Verification",
    "",
    "1. Unit tests with a server that fails once, twice and always",
    "2. A real upload with the network cut half way",
  ].join("\n"),
};
const LOGGED = { ...PLAN, summary: "Three attempts, and a line in the log for each." };
const REPORT = {
  kind: "report",
  title: "Uploads now survive a flaky network",
  summary: "A failed upload is tried twice more before anyone is told. Each one carries an id, so no file arrives twice.",
  checks: [
    { label: "42 tests passed", status: "passed", detail: "npm test" },
    { label: "typecheck", status: "passed" },
    { label: "lint", status: "passed" },
    { label: "Safari", status: "skipped", detail: "not on this computer" },
  ],
  files: [
    { path: "src/upload.ts", additions: 24, deletions: 6 },
    { path: "src/retry.ts", additions: 41, deletions: 0 },
    { path: "tests/upload.test.ts", additions: 58, deletions: 2 },
    { path: "/somewhere/else/notes.md" },
  ],
  body: "## What changed\n\nThe wait doubles after each failure and stops at **eight seconds**.",
  next_steps: ["Add the retry limit to the settings page", "Write the changelog entry"],
};

test.beforeAll(async () => {
  test.setTimeout(240000);
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-plan-ui-")));
  workspace = join(root, "project");
  await mkdir(join(workspace, ".haarness"), { recursive: true });
  await mkdir(join(workspace, "src"), { recursive: true });
  await writeFile(join(workspace, "src/upload.ts"), "export const upload = () => retry(send);\n");
  const present = (shown: object) => ({ name: "present", arguments: shown });
  const checklist = {
    todos: [
      { content: "Read the uploader", status: "completed", priority: "high" },
      { content: "Agree on the plan", status: "in_progress", priority: "high" },
    ],
  };
  const scripted = await scriptedModel([
    { when: /codename/, say: "Noted: heliotrope." },
    { when: /hotel wifi/, call: present(PLAN), say: "I will leave it there." },
    { when: /warehouse/, calls: [present(PLAN), present(LOGGED)], say: "Nothing is built. Tell me when you want to pick this up." },
    { when: /step by step/, calls: [{ name: "todowrite", arguments: checklist }, present(PLAN)], say: "I will wait for you." },
    { when: /Go ahead/, call: present(REPORT), say: "The two next steps are small. Take either, or neither." },
    { when: /approved/i, say: "On it: the wait first, then the uploader." },
    { when: /changelog/, say: "The changelog has its entry." },
  ]);
  model = scripted.server;
  await writeFile(
    join(workspace, ".haarness/config.toml"),
    '[defaults]\nprovider="house"\nmodel="house-1"\n' +
      `[providers.house]\nname="House models"\nprotocol="openai-chat-completions"\nbase_url="http://127.0.0.1:${scripted.port}/v1"\nrequires_auth=false\ntools=true\n`,
  );
  env = isolatedEnv();
  Object.assign(env, {
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "home"),
    HAARNESS_DATA_DIR: join(root, "data"),
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
  });
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  app = await electron.launch({ args: ["."], env, timeout: 60000 });
  page = await app.firstWindow();
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1280, height: 900 });
  await app.evaluate(({ dialog }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
  }, workspace);
  await page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 90000 });
  const connection = JSON.parse(
    execFileSync(binary, ["--workspace", workspace, "--trust-project", "desktop"], {
      env,
      input: '{"action":"connect"}',
      encoding: "utf8",
      timeout: 120000,
    }),
  );
  client = new Pengby({ baseUrl: connection.url, token: connection.token });
});

test.afterAll(async () => {
  client?.close();
  await app?.close();
  model?.close();
  try {
    execFileSync(binary, ["--workspace", workspace, "--trust-project", "serve", "--stop"], { env, stdio: "ignore", timeout: 30000 });
  } catch {}
  stopChatHome(binary, env);
  if (root) await rm(root, { recursive: true, force: true }).catch(() => {});
});

const card = () => page.getByRole("region", { name: PLAN.title });
const button = (name: string) => card().getByRole("button", { name, exact: true });
const record = () => page.locator(".plan-record").last();
const composer = () => page.locator("[data-composer-input]");
const agent = () => page.locator(".agent-select");
const open = (title: string) => page.locator(".sessions").getByRole("button", { name: title, exact: true }).click();

async function chat(title: string, agent: string) {
  const { id } = await client.createThread({ title, agent, provider: "house", model: "house-1" });
  // Yolo answers everything a rule could. A plan is none of that.
  await client.setApprovalMode(id, { mode: "yolo" });
  await open(title);
  return id;
}
const say = (thread: string, text: string) => client.startTurn(thread, { requestId: crypto.randomUUID(), text });
async function settled() {
  await expect.poll(async () => (await client.activeTurns()).length, { timeout: 30000 }).toBe(0);
}
async function theme(theme: "dark" | "light") {
  await page.evaluate((theme) => window.haarness.preferences({ theme }), theme);
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  // Colours ease in, and a figure is drawn again in the theme's own.
  await page.waitForTimeout(700);
}
async function picture(name: string) {
  if (shots) await page.screenshot({ path: join(shots, `${name}.png`) });
}

test("a plan waits above the message box in Yolo, and approved it moves the chat to the agent that builds", async () => {
  const thread = await chat("Retry failed uploads", "plan");
  await say(thread, "Uploads drop on hotel wifi. How would you make them survive that?");
  await expect(card()).toBeVisible();
  await expect(card()).toContainText("A failed upload is tried twice more");
  // The plan is drawn as a reply is: its figure, its formula and its table.
  const body = card().getByRole("group", { name: "Plan" });
  await expect(body.locator("table")).toBeVisible();
  await expect(body.locator(".katex").first()).toBeAttached();
  await expect(body.locator("svg[id*='mermaid'], .figure svg, .mermaid svg").first()).toBeAttached({ timeout: 20000 });
  expect(await body.evaluate((element) => element.scrollHeight > element.clientHeight)).toBe(true);
  // The message box stays the person's, and the chat does not show the plan twice.
  await expect(composer()).toBeEditable();
  await expect(composer()).toHaveAttribute("placeholder", "Decide on the plan above, or send a message…");
  await expect(page.locator(".plan-record")).toHaveCount(0);
  await expect(agent()).toContainText(/plan/i);
  for (const shade of ["light", "dark"] as const) {
    await theme(shade);
    await picture(`desktop-plan-approval-${shade}`);
  }
  // In Arabic the title lines up with the card, and the answers change sides.
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await expect(card().locator(".katex").first()).toHaveCSS("direction", "ltr");
  await page.waitForTimeout(300);
  await picture("plan-approval-rtl");
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");
  // Folded, it leaves the chat to read.
  await button("Collapse plan").click();
  await expect(body).toBeHidden();
  await button("Expand plan").click();
  await expect(body).toBeVisible();

  await button("Approve & build").click();
  await expect(card()).toHaveCount(0);
  await expect(record()).toContainText("Approved · Switched to build");
  await expect(agent()).toContainText(/build/i);
  await settled();
  expect((await client.getThread(thread)).agent).toBe("build");
  // The plan is still there to read.
  await expect(record().locator("table")).toHaveCount(0);
  await record().locator("summary").click();
  await expect(record().locator("table")).toBeVisible();
  await record().locator("summary").click();
});

test("changes are asked for in the card, and what is written is kept while another chat is open", async () => {
  const thread = await chat("Rework the plan", "plan");
  await say(thread, "The warehouse tablets lose uploads. Plan a fix.");
  await button("Request changes").click();
  const feedback = () => card().getByRole("textbox", { name: "What would you change?" });
  await expect(feedback()).toBeFocused();
  await expect(button("Send")).toBeDisabled();
  await feedback().fill("Try three times");
  await picture("plan-feedback");
  // Escape leaves the box, not the plan.
  await page.keyboard.press("Escape");
  await expect(feedback()).toHaveCount(0);
  await expect(button("Request changes")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(feedback()).toHaveValue("Try three times");
  await open("Retry failed uploads");
  await expect(card()).toHaveCount(0);
  await open("Rework the plan");
  await expect(feedback()).toHaveValue("Try three times");
  await feedback().click();
  await page.keyboard.press("End");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.type("and say so in the log");
  await page.keyboard.press("Enter");
  await expect(page.locator(".plan-record")).toContainText("Changes requested");
  expect(JSON.stringify(await client.listItems(thread))).toContain("Try three times\\nand say so in the log");

  // The plan comes back reworked in the same turn: a card of its own, with nothing left in it.
  await expect(card()).toContainText("a line in the log for each");
  await button("Request changes").click();
  await expect(feedback()).toHaveValue("");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(card()).toHaveCount(0);
  await expect(record()).toContainText("Dismissed");
  await expect(page.locator(".plan-record")).toHaveCount(2);
  await expect(composer()).toBeFocused();
  await settled();
  expect((await client.getThread(thread)).agent).toBe("plan");
});

test("a fresh context keeps the whole chat to read and marks where the model started over", async () => {
  const thread = await chat("Start over from the plan", "plan");
  await say(thread, "The codename is heliotrope.");
  await settled();
  await say(thread, "Uploads drop on hotel wifi. Plan a fix.");
  await expect(button("Approve & clear context")).toHaveAttribute("title", /only this plan/);
  await button("Approve & clear context").click();
  await expect(record()).toContainText("Approved with fresh context");
  const divider = page.getByRole("button", { name: "Fresh context · only the approved plan" });
  await expect(divider).toBeVisible();
  await expect(page.locator(".message.user").filter({ hasText: "heliotrope" })).toBeVisible();
  await expect(page.locator(".transcript")).not.toContainText("Compacted");
  await divider.click();
  await expect(page.locator(".handoff-note")).toContainText("A failed upload is tried twice more");
  await expect(page.locator(".handoff-note")).not.toContainText("heliotrope");
  await page.waitForTimeout(500);
  await picture("plan-fresh-context");
  await divider.click();
  await settled();
});

test("a plan outlives a reload, answers to the keyboard only from inside, and goes when another client decides", async () => {
  const thread = await chat("Decide after a reload", "plan");
  await say(thread, "Uploads drop on hotel wifi. Plan a fix.");
  await expect(card()).toBeVisible();
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 90000 });
  await open("Decide after a reload");
  await expect(card()).toBeVisible();
  await expect(page.locator(".plan-record")).toHaveCount(0);
  // Typed on the card, a letter is the start of a message.
  await card().focus();
  await page.keyboard.press("a");
  await expect(composer()).toBeFocused();
  await expect(composer()).toHaveValue("a");
  await composer().fill("");
  await expect(card()).toBeVisible();
  await card().focus();
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(card()).toHaveCount(0);
  await expect(record()).toContainText("Approved · Switched to build");
  await expect(composer()).toBeFocused();
  await settled();

  await say(thread, "And on hotel wifi abroad?");
  await expect(card()).toBeVisible();
  const [waiting] = await client.listPlanReviews();
  await client.replyPlanReview(waiting!.id, { action: "approve" });
  await expect(card()).toHaveCount(0);
  // It was the building agent's own plan, so nothing was switched.
  await expect(record()).toContainText("Approved");
  await expect(record()).not.toContainText("Switched");
  await settled();
});

test("the agent's checklist stays in view, folded, under a plan that waits", async () => {
  const thread = await chat("A checklist and a plan", "build");
  await say(thread, "Fix the uploads step by step.");
  const checklist = page.locator(".plan-dock");
  await expect(card()).toBeVisible();
  await expect(checklist).toBeVisible();
  await expect(checklist.locator(".plan-list")).toBeHidden();
  await picture("plan-with-checklist");
  await card().getByRole("button", { name: "Dismiss", exact: true }).click();
  await expect(card()).toHaveCount(0);
  await settled();
});

test("finished work ends in a card: checks, files to open, details on demand and a next step to take up", async () => {
  const thread = await chat("Ship the retry", "build");
  await say(thread, "Go ahead and build it.");
  await settled();
  const report = page.getByRole("region", { name: REPORT.title });
  await expect(report).toBeVisible();
  // Nothing waited for the person.
  expect(await client.listPlanReviews()).toEqual([]);
  await expect(report.locator(".report-check")).toHaveCount(4);
  await expect(report.getByText("eight seconds")).toHaveCount(0);
  await expect(report.getByRole("button", { name: "Open src/upload.ts" })).toBeVisible();
  // A file outside the project is named and leads nowhere.
  await expect(report.locator("span.report-file")).toHaveText("notes.md");
  await page.mouse.move(5, 500);
  await picture("desktop-completion-report-dark");
  await theme("light");
  await picture("completion-report-light");
  await theme("dark");
  await report.getByText("Details", { exact: true }).click();
  await expect(report.getByText("eight seconds")).toBeVisible();
  await report.getByText("Details", { exact: true }).click();

  // In Arabic the card reads from the right, its paths still from the left.
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await expect(report.getByText("التفاصيل", { exact: true })).toBeVisible();
  await page.waitForTimeout(300);
  await picture("desktop-completion-report-rtl");
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");

  // A next step joins what is typed, and only the person sends it.
  await composer().fill("Before that:");
  await report.getByRole("button", { name: REPORT.next_steps[1] }).click();
  await expect(composer()).toBeFocused();
  await expect(composer()).toHaveValue(`Before that:\n\n${REPORT.next_steps[1]}`);
  expect((await client.activeTurns()).length).toBe(0);
  await composer().press("Enter");
  await expect(page.locator(".message.user").filter({ hasText: REPORT.next_steps[1]! })).toBeVisible();
  // The chat has moved on, so the steps have too.
  await expect(report.getByRole("button", { name: REPORT.next_steps[0] })).toHaveCount(0);
  await settled();

  await report.getByRole("button", { name: "Open src/upload.ts" }).click();
  await expect(page.locator(".cm-content")).toContainText("retry(send)");
});

test("nothing went wrong on the page meanwhile", () => {
  expect(errors).toEqual([]);
});
