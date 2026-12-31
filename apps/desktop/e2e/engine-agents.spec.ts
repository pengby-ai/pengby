import { test, expect, _electron as electron, type ElectronApplication, type Locator, type Page } from "@playwright/test";
import { mkdtemp, mkdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { Server } from "node:http";
import type { EngineInfo, Item, Thread, Turn } from "@haarness/sdk";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";
import { writeEngine } from "./fixtures/mock-engine.mjs";
import { scriptedModel } from "./fixtures/scripted-model";

/*
 * Agents whose files name the engine they run on, in the real window and with
 * the real server, against stand-in engine programs.
 */
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
let app: ElectronApplication, page: Page, root: string, project: string;
let env: Record<string, string>;
let model: Server;
const errors: string[] = [];
test.describe.configure({ mode: "serial" });

const api = <R,>(method: string, ...args: unknown[]): Promise<R> =>
  page.evaluate(
    ({ connection, method, args }) => window.haarness.api(connection, method, args) as Promise<never>,
    { connection: "local:" + project, method, args },
  );
const button = (name: string | RegExp, within: Page | Locator = page) =>
  within.getByRole("button", { name, exact: typeof name === "string" });
const composer = () => page.getByRole("textbox", { name: "Message", exact: true });
const models = () => page.getByRole("combobox", { name: "Model", exact: true });
const agents = () => page.getByRole("combobox", { name: "Agent", exact: true });
const option = (name: string) => page.locator(`[role="option"][data-value="${name}"]`);
const card = () => page.locator(".prompt-dock.approval");
const transcript = () => page.locator(".transcript");
const agentFile = (name: string) => join(project, ".pengby/agents", `${name}.md`);

async function newChat() {
  await button("New chat").click();
  await expect(composer()).toBeEnabled();
}
async function send(text: string) {
  await composer().fill(text);
  await button("Send message").click();
}
async function pickAgent(name: string) {
  await agents().click();
  await option(name).click();
}
const idle = () =>
  expect.poll(async () => (await api<Turn[]>("activeTurns")).length, { timeout: 30_000 }).toBe(0);
const threadOf = async (text: string) => {
  for (const thread of await api<Thread[]>("listThreads"))
    if ((await api<Item[]>("listItems", thread.id)).some((item) => item.data.type === "user_message" && item.data.text.includes(text)))
      return thread;
  throw new Error(`No chat says ${text}`);
};
/** The window as it is, in both themes. */
async function shoot(name: string) {
  await expect(page.locator(".toast, .error-banner")).toHaveCount(0, { timeout: 20_000 });
  for (const scheme of ["dark", "light"] as const) {
    await app.evaluate(({ nativeTheme }, value) => { nativeTheme.themeSource = value; }, scheme);
    await page.emulateMedia({ colorScheme: scheme });
    await expect.poll(() => page.evaluate(() => matchMedia("(prefers-color-scheme: dark)").matches)).toBe(scheme === "dark");
    // The theme fades in.
    await page.waitForTimeout(300);
    await page.screenshot({ path: test.info().outputPath(`${name}-${scheme}.png`) });
  }
  await app.evaluate(({ nativeTheme }) => { nativeTheme.themeSource = "system"; });
  await page.emulateMedia({ colorScheme: null });
}

test.beforeAll(async () => {
  test.setTimeout(120_000);
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-engine-agents-ui-")));
  project = join(root, "orchard");
  await mkdir(join(project, ".pengby/agents"), { recursive: true });
  const scripted = await scriptedModel([
    {
      when: /go over the pruning plan/,
      call: { name: "task", arguments: { subagent_type: "tester", prompt: "Go over the pruning plan.", description: "Check the pruning plan" } },
      say: "The tester went over the plan.",
      title: "Pruning plan",
    },
    {
      when: /look at the hedge/,
      call: { name: "task", arguments: { subagent_type: "tester", prompt: "Look at the hedge.", description: "Look at the hedge" } },
      say: "Nobody asked for the tester.",
      title: "The hedge",
    },
  ]);
  model = scripted.server;
  await writeFile(
    join(project, ".pengby/config.toml"),
    '[defaults]\nprovider="echo"\nmodel="echo-1"\napproval_mode="review"\n' +
      `[providers.house]\nname="House models"\nprotocol="openai-chat-completions"\nbase_url="http://127.0.0.1:${scripted.port}/v1"\nrequires_auth=false\ntools=true\n`,
  );
  for (const [name, front, prompt] of [
    ["deep-reviewer", "description: Reads a change twice\nengine: codex\nmodel: gpt-small", "Review like a gardener."],
    ["tester", "description: Runs the checks\nengine: claude", "Test everything."],
    ["writer", "description: Writes the notes", "Write plainly."],
  ])
    await writeFile(agentFile(name), `---\n${front}\n---\n${prompt}\n`);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: project, stdio: "ignore" });
  git("init", "-b", "main");
  git("add", ".");
  git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "-m", "fixture");
  const program = (name: string, kind: "claude" | "codex") => {
    writeEngine(join(root, name), kind);
    return join(root, name);
  };
  const userHome = join(root, "user-home");
  await mkdir(userHome, { recursive: true });
  env = isolatedEnv();
  Object.assign(env, {
    HOME: userHome,
    XDG_CONFIG_HOME: join(userHome, ".config"),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "home"),
    HAARNESS_DATA_DIR: join(root, "data"),
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
    PENGBY_CLAUDE_CODE_PATH: program("claude", "claude"),
    PENGBY_CODEX_PATH: program("codex", "codex"),
  });
  // None of the person's own engines is ever found, let alone started.
  for (const name of ["ANTIGRAVITY", "OPENCODE", "COPILOT", "CURSOR", "GEMINI_CLI", "KIRO", "PI", "MUSE", "FX", "HERMES", "GROK"])
    env[`PENGBY_${name}_PATH`] = join(root, "not-installed");
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  app = await electron.launch({ args: ["."], env, timeout: 60_000 });
  page = await app.firstWindow();
  page.setDefaultTimeout(15_000);
  page.on("pageerror", (error) => errors.push(error.message));
  await app.evaluate(({ dialog }, path) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
  }, project);
  await button("Open another project").click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
});
test.afterEach(async () => {
  await page?.screenshot({ path: test.info().outputPath("final.png") }).catch(() => {});
});
test.afterAll(async () => {
  if (app) {
    await app.evaluate(({ BrowserWindow }) => {
      for (const window of BrowserWindow.getAllWindows()) window.destroy();
    }).catch(() => {});
    await app.close().catch(() => {});
  }
  model?.close();
  if (!root) return;
  try {
    execFileSync(binary, ["--workspace", project, "serve", "--stop"], { env, stdio: "ignore", timeout: 30_000 });
  } catch { /* Already stopped. */ }
  stopChatHome(binary, env);
  await rm(root, { recursive: true, force: true, maxRetries: 5 });
});

test("an agent whose engine is off says so, and nothing answers in its place", async () => {
  await newChat();
  await agents().click();
  await expect(option("deep-reviewer")).toContainText("Codex (off)");
  await expect(option("writer").locator(".select-hint")).toHaveCount(0);
  await option("deep-reviewer").click();
  const refusal = page.locator(".error-banner");
  await expect(refusal).toContainText(
    'Agent "deep-reviewer" runs on Codex, which is switched off. Turn it on in Settings → Engines.',
  );
  await refusal.getByRole("button").click();
  await expect(refusal).toHaveCount(0);
  await expect(agents()).toHaveAttribute("data-value", "build");
  await expect(models()).toContainText("Echo 1");
  expect((await api<EngineInfo[]>("listEngines")).filter((engine) => engine.enabled)).toEqual([]);
});

test("choosing an engine's agent for a new chat brings its engine and its model", async () => {
  for (const id of ["codex", "claude-code"]) await api("updateEngine", id, { enabled: true });
  await newChat();
  await agents().click();
  await expect(option("deep-reviewer").locator(".select-hint")).toHaveText(/Codex$/);
  await expect(option("tester")).toContainText("Claude Code");
  await expect(option("deep-reviewer").locator(".engine-mark")).toHaveCount(1);
  // Nothing to hand over yet, so nothing says so.
  await expect(page.locator(".select-tag")).toHaveCount(0);
  await shoot("agent-picker-engine");
  await option("deep-reviewer").click();
  await expect(agents()).toHaveAttribute("data-value", "deep-reviewer");
  await expect(agents().locator(".engine-mark")).toHaveCount(1);
  await expect(models()).toContainText(/gpt-small|GPT Small/);

  // Another agent has the chat back where it was, and a model elsewhere
  // leaves the engine's agent behind.
  await pickAgent("writer");
  await expect(models()).toContainText("Echo 1");
  await pickAgent("deep-reviewer");
  await models().click();
  await page.getByRole("option", { name: "Echo 1" }).click();
  await button("Done").click();
  await expect(agents()).toHaveAttribute("data-value", "build");

  await pickAgent("deep-reviewer");
  await send("What is your role here?");
  await expect(transcript()).toContainText("Told to be: Review like a gardener.");
  await idle();
  const thread = await threadOf("What is your role here?");
  expect(thread.engine).toMatchObject({ type: "external", instanceId: "codex" });
  expect([thread.agent, thread.model]).toEqual(["deep-reviewer", "gpt-small"]);
  await send("Go on with the roses");
  await expect(transcript()).toContainText("Codex stand-in heard: Go on with the roses");
  await idle();
});

test("in a chat elsewhere it asks for a handoff, and goes on as the agent", async () => {
  // A new chat starts with the agent chosen last, engine and all.
  await newChat();
  await expect(agents()).toHaveAttribute("data-value", "deep-reviewer");
  await pickAgent("build");
  await expect(models()).toContainText("Echo 1");
  await send("Water the seedlings");
  await expect(transcript()).toContainText("Echo: Water the seedlings");
  await idle();
  await agents().click();
  await expect(option("deep-reviewer").locator(".select-tag")).toHaveText("Handoff");
  await expect(option("writer").locator(".select-tag")).toHaveCount(0);
  await option("deep-reviewer").click();
  const dialog = page.getByRole("dialog", { name: "Switch to Codex", exact: true });
  await expect(dialog).toContainText('The chat goes on with your agent "deep-reviewer".');
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  expect((await threadOf("Water the seedlings")).agent).toBe("build");

  await pickAgent("deep-reviewer");
  await button("Hand off this chat", dialog).click();
  await expect(page.locator(".handoff")).toContainText("Handed off from Pengby to Codex");
  await expect(agents()).toHaveAttribute("data-value", "deep-reviewer");
  await send("Tell me your role");
  await expect(transcript()).toContainText("Told to be: Review like a gardener.");
  await idle();
  expect(await threadOf("Water the seedlings")).toMatchObject({ agent: "deep-reviewer", model: "gpt-small" });
});

test("work for an engine's agent goes there only when the person names it, and shows both", async () => {
  await newChat();
  await models().click();
  await page.getByRole("option", { name: /house-1/i }).click();
  await button("Done").click();
  await send("Please look at the hedge");
  const refused = page.locator(".agent-task-row", { hasText: "Look at the hedge" });
  await expect(refused.locator(".agent-task")).toHaveAttribute("data-status", "failed");
  await expect(card()).toHaveCount(0);
  await idle();

  await composer().pressSequentially("@test");
  const named = page.locator('.mention-options [role="option"]', { hasText: "tester" });
  await expect(named).toContainText("Claude Code");
  await named.click();
  await composer().pressSequentially("go over the pruning plan");
  await button("Send message").click();
  await expect(card()).toContainText("Go over the pruning plan.");
  await expect(card()).toContainText("tester");
  await expect(card()).toContainText("Goes to Claude Code.");
  await shoot("agent-approval-engine");
  await button("Allow once", card()).click();
  const row = page.locator(".agent-task-row", { hasText: "Check the pruning plan" });
  await expect(row.locator(".agent-task")).toHaveAttribute("data-status", "completed");
  await expect(row.locator(".agent-task-name")).toHaveText("tester");
  await expect(row.locator(".agent-task-engine")).toContainText("Claude Code");
  await expect(button(/^Continue in Claude Code/, row)).toBeVisible();
  await idle();
  const child = (await row.locator(".agent-task").getAttribute("data-child-id"))!;
  const thread = (await api<Thread[]>("listThreads")).find((item) => item.id === child);
  expect(thread).toMatchObject({ agent: "tester", engine: { instanceId: "claude-code" } });
  await shoot("agent-task-engine");
});

test("Settings shows an agent's engine and changes it with its model", async () => {
  await button("Settings").click();
  const dialog = page.locator("dialog.settings-dialog");
  await button("Agents", dialog).click();
  const row = (name: string) => dialog.locator(`[data-setting="agents:${name}"]`);
  await expect(row("deep-reviewer").locator(".agent-engine-tag")).toContainText("Codex");
  await expect(row("tester").locator(".agent-engine-tag")).toContainText("Claude Code");
  await expect(row("writer").locator(".agent-engine-tag")).toHaveCount(0);

  await button("Edit", row("deep-reviewer")).click();
  const form = page.getByRole("dialog", { name: "Edit agent", exact: true });
  const engine = form.getByRole("combobox", { name: "Engine", exact: true });
  const own = form.getByRole("combobox", { name: "Model", exact: true });
  await expect(engine).toHaveText(/Codex/);
  await expect(own).toHaveText(/gpt-small|GPT Small/);
  await engine.scrollIntoViewIfNeeded();
  await shoot("settings-agents-engine");
  await engine.click();
  await page.getByRole("option", { name: /Claude Code/ }).click();
  // The model it had is none of this engine's.
  await expect(own).toHaveText(/Claude Code default/);
  await button("Save changes", form).click();
  await expect(form).toHaveCount(0);
  await expect(row("deep-reviewer").locator(".agent-engine-tag")).toContainText("Claude Code");
  let file = await readFile(agentFile("deep-reviewer"), "utf8");
  expect(file).toMatch(/^engine: "?claude-code"?$/m);
  expect(file).not.toMatch(/^model:/m);
  expect(file).toContain("Review like a gardener.");

  await button("Edit", row("deep-reviewer")).click();
  await engine.click();
  await page.getByRole("option", { name: "Pengby" }).click();
  await expect(own).toHaveText(/Use chat model/);
  await button("Save changes", form).click();
  await expect(row("deep-reviewer").locator(".agent-engine-tag")).toHaveCount(0);
  file = await readFile(agentFile("deep-reviewer"), "utf8");
  expect(file).not.toMatch(/^engine:/m);
  await page.keyboard.press("Escape");
  expect(errors).toEqual([]);
});
