import { test, expect, _electron as electron, type ElectronApplication, type Locator, type Page } from "@playwright/test";
import { mkdtemp, mkdir, realpath, rm, writeFile } from "node:fs/promises";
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
 * External engines, driven end to end: the real window and the real server
 * against stand-in engine programs (fixtures/mock-engine.mjs), so nothing
 * here needs an account, a network or a model.
 */
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
let app: ElectronApplication, page: Page, root: string, project: string, release: string;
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
const picker = () => page.getByRole("combobox", { name: "Model", exact: true });
const engineRow = (name: string) => page.locator(".engine-row", { hasText: name });
const card = () => page.locator(".prompt-dock.approval");
const task = (name: string) => page.locator(".agent-task-row", { hasText: name });

async function newChat() {
  await button("New chat").click();
  await expect(composer()).toBeEnabled();
}
async function send(text: string) {
  await composer().fill(text);
  await button("Send message").click();
}
const idle = () =>
  expect.poll(async () => (await api<Turn[]>("activeTurns")).length, { timeout: 30_000 }).toBe(0);
const engineNamed = async (name: string) =>
  (await api<EngineInfo[]>("listEngines")).find((engine) => engine.name === name)!;
const threads = () => api<Thread[]>("listThreads");
const threadOf = async (text: string) => {
  for (const thread of await threads())
    if ((await api<Item[]>("listItems", thread.id)).some((item) => item.data.type === "user_message" && item.data.text.includes(text)))
      return thread;
  throw new Error(`No chat says ${text}`);
};
async function pickModel(name: string | RegExp) {
  await picker().click();
  await page.getByRole("option", { name }).click();
}
/** Closes the picker, which stays open for the reasoning level. */
const closePicker = async () => {
  await button("Done").click();
  await expect(page.getByRole("listbox")).toHaveCount(0);
};
async function openEngines() {
  await button("Settings").click();
  const dialog = page.locator("dialog.settings-dialog");
  await button("Engines", dialog).click();
  await expect(dialog.getByRole("heading", { name: "Installed on this computer" })).toBeVisible();
  return dialog;
}
/** Claude Code turned on, for a test that also runs without the ones before it. */
async function claudeCodeOn() {
  if ((await engineNamed("Claude Code")).enabled) return;
  const dialog = await openEngines();
  await engineRow("Claude Code").getByRole("switch").first().click();
  await expect.poll(async () => (await engineNamed("Claude Code")).enabled).toBe(true);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
}
/** The window as it is, in both themes. */
async function shoot(name: string) {
  await expect(page.locator(".toast")).toHaveCount(0, { timeout: 20_000 });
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
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-engines-ui-")));
  project = join(root, "orchard");
  release = join(root, "release");
  await mkdir(join(project, ".haarness"), { recursive: true });
  const hand = (prompt: string, description: string) => ({
    name: "delegate_harness",
    arguments: { engine: "claude-code", prompt, description },
  });
  const scripted = await scriptedModel([
    {
      when: /@claude-code check the tests/,
      call: hand("Run the whole test suite and hold until it ends.", "Check the orchard tests"),
      say: "Claude Code ran the suite and all 42 tests pass.",
      title: "Tests and a clean build",
    },
    {
      when: /@claude-code make a clean build/,
      call: hand("Empty the build folder, then approve the build.", "Clean and build"),
      say: "The build folder was emptied and the project builds again.",
    },
  ]);
  model = scripted.server;
  await writeFile(
    join(project, ".haarness/config.toml"),
    '[defaults]\nprovider="echo"\nmodel="echo-1"\napproval_mode="review"\n[permissions]\nbash="ask"\n' +
      `[providers.house]\nname="House models"\nprotocol="openai-chat-completions"\nbase_url="http://127.0.0.1:${scripted.port}/v1"\nrequires_auth=false\ntools=true\n`,
  );
  await writeFile(join(project, "notes.md"), "# Notes\n");
  const git = (...args: string[]) => execFileSync("git", args, { cwd: project, stdio: "ignore" });
  git("init", "-b", "main");
  git("add", ".");
  git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "-m", "fixture");
  const program = (name: string, kind: "claude" | "codex" | "acp") => {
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
    MOCK_ENGINE_RELEASE: release,
    PENGBY_CLAUDE_CODE_PATH: program("claude", "claude"),
    PENGBY_CODEX_PATH: program("codex", "codex"),
    PENGBY_ANTIGRAVITY_PATH: program("agy", "acp"),
  });
  program("house-agent", "acp");
  // None of the person's own engines is ever found, let alone started.
  for (const name of ["OPENCODE", "COPILOT", "CURSOR", "GEMINI_CLI", "KIRO", "PI", "MUSE", "FX", "HERMES", "GROK"])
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

test("with no engine on, the picker only says where to connect one", async () => {
  await newChat();
  await picker().click();
  await expect(page.getByRole("option", { name: "Echo 1" })).toBeVisible();
  await expect(page.locator(".select-section")).toHaveCount(0);
  await shoot("model-picker-no-engines");
  await button("Connect Claude Code, Codex, Antigravity…").click();
  const dialog = page.locator("dialog.settings-dialog");
  await expect(dialog.getByRole("heading", { name: "Installed on this computer" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});

test("Settings lists the engines, turns them on and reads what each has", async () => {
  const dialog = await openEngines();
  await expect(dialog.locator(".engine-row")).toHaveCount(3);
  await expect(dialog.getByText("More engines (10)")).toBeVisible();
  await expect(dialog.locator(".engine-drawer")).toHaveCount(0);
  for (const name of ["Claude Code", "Codex", "Antigravity"])
    await engineRow(name).getByRole("switch").first().click();
  await expect.poll(async () => (await api<EngineInfo[]>("listEngines")).filter((engine) => engine.enabled).length).toBe(3);

  await button(/Codex/, engineRow("Codex")).first().click();
  const drawer = engineRow("Codex").locator(".engine-drawer");
  await expect(drawer).toBeVisible();
  await button("Refresh models & status", drawer).click();
  await expect(engineRow("Codex")).toContainText("Signed in");
  await expect(drawer.locator(".engine-allowances li")).toHaveCount(2);
  await expect(drawer.locator(".engine-allowances")).toContainText("84% used");
  await dialog.getByRole("heading", { name: "Installed on this computer" }).scrollIntoViewIfNeeded();
  await shoot("settings-engines");
  // Every setting is saved as it is changed, and shows again when read back.
  const automatic = drawer.getByRole("switch", { name: "Allow Pengby to delegate automatically" });
  await expect(automatic).not.toBeChecked();
  await automatic.click();
  await expect.poll(async () => (await engineNamed("Codex")).autoDelegate).toBe(true);
  await automatic.click();
  await expect.poll(async () => (await engineNamed("Codex")).autoDelegate).toBe(false);
  await page.keyboard.press("Escape");
});

test("an engine's default model and effort are set in Settings, and a new chat starts with them", async () => {
  const dialog = await openEngines();
  const row = engineRow("Codex");
  if (!(await row.locator(".engine-drawer").count())) await button(/Codex/, row).first().click();
  const drawer = row.locator(".engine-drawer");
  await button("Refresh models & status", drawer).click();
  const setting = (name: string) => drawer.getByRole("combobox", { name, exact: true });
  const choose = async (name: string, option: string) => {
    await setting(name).click();
    await page.getByRole("option", { name: option, exact: true }).click();
  };
  const set = async () => {
    const { model, effort } = await engineNamed("Codex");
    return { model, effort };
  };
  await expect(setting("Default model")).toContainText("Engine default");
  await expect(setting("Default effort")).toContainText("Engine default");

  // A model without levels leaves nothing to choose, and the row goes away.
  await choose("Default model", "GPT Small");
  await expect.poll(set).toEqual({ model: "gpt-small", effort: undefined });
  await expect(setting("Default effort")).toHaveCount(0);
  await choose("Default model", "GPT Main");
  await expect(setting("Default effort")).toBeVisible();
  await choose("Default effort", "High");
  await expect.poll(set).toEqual({ model: "gpt-main", effort: "high" });
  await setting("Default effort").scrollIntoViewIfNeeded();
  await shoot("settings-engine-defaults");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);

  await newChat();
  await picker().click();
  // The engine's own row stands for what it is set to.
  await page.getByRole("option", { name: /Codex default/ }).click();
  await closePicker();
  await expect(picker()).toContainText("GPT Main");
  await expect(picker()).toContainText("High");
  await shoot("chat-engine-defaults");

  await openEngines();
  if (!(await row.locator(".engine-drawer").count())) await button(/Codex/, row).first().click();
  await choose("Default model", "Engine default");
  await choose("Default effort", "Engine default");
  await expect.poll(set).toEqual({ model: undefined, effort: undefined });
  await page.keyboard.press("Escape");
});

test("a program of the person's own and another account are added, and removed again", async () => {
  const dialog = await openEngines();
  await button("Add engine", dialog).click();
  const form = page.getByRole("dialog", { name: "Add engine", exact: true });
  const submit = form.locator('button[type="submit"]');
  await form.getByRole("radio", { name: "Local command" }).click();
  await form.getByLabel("Display name", { exact: true }).fill("House agent");
  await form.getByLabel("Command", { exact: true }).fill(join(root, "house-agent"));
  await form.getByLabel("Arguments", { exact: true }).fill('--profile "two words"');
  await submit.click();
  await expect(form).toHaveCount(0);
  await expect(engineRow("House agent")).toBeVisible();
  expect(await engineNamed("House agent")).toMatchObject({ id: "house-agent", builtin: false, removable: true });

  await button("Add engine", dialog).click();
  await form.getByLabel("Name", { exact: true }).fill("claude-work");
  await form.getByLabel("Account folder", { exact: true }).fill(join(root, "claude-work"));
  await submit.click();
  await expect(form).toHaveCount(0);
  await expect(engineRow("claude-work")).toBeVisible();
  expect(await engineNamed("claude-work")).toMatchObject({ driverId: (await engineNamed("Claude Code")).driverId });

  for (const name of ["claude-work", "House agent"]) {
    const row = engineRow(name);
    if (!(await row.locator(".engine-drawer").count())) await row.locator(".engine-toggle").click();
    await button("Remove", row).click();
    await button("Remove", page.getByRole("dialog", { name: `Remove ${name}?` })).click();
    await expect(row).toHaveCount(0);
  }
  await page.keyboard.press("Escape");
});

test("the registry says what Pengby can check, and asks before installing what it cannot", async () => {
  // The public list is read over the network, so the window gets one from here.
  await app.evaluate(({ ipcMain }) => {
    const handlers = (ipcMain as unknown as { _invokeHandlers: Map<string, (...args: unknown[]) => unknown> })._invokeHandlers;
    const real = handlers.get("haarness:api")!;
    const entry = (id: string, name: string, checksum: boolean) => ({
      id, name, description: `${name} for your terminal`, version: "3.1.0",
      distributions: [{ kind: "binary", ready: true, checksum, source: `https://example.com/${id}.tar.gz` }],
    });
    const shared = globalThis as unknown as { installs: unknown[] };
    shared.installs = [];
    handlers.set("haarness:api", (event, raw) => {
      const input = raw as { method: string; args: unknown[] };
      if (input.method === "engineRegistry")
        return { ok: true, value: { fetchedAt: new Date().toISOString(), entries: [entry("almond", "Almond", true), entry("walnut", "Walnut", false)] } };
      if (input.method === "installEngine") {
        shared.installs.push(input.args.slice(0, 2));
        return { ok: true, value: { id: input.args[0], version: "3.1.0", verified: input.args[0] === "almond", config: {} } };
      }
      return real(event, raw);
    });
  });
  const dialog = await openEngines();
  await button("Add engine", dialog).click();
  const form = page.getByRole("dialog", { name: "Add engine", exact: true });
  await form.getByRole("radio", { name: "ACP Registry" }).click();
  const almond = form.locator("li", { hasText: "Almond" });
  const walnut = form.locator("li", { hasText: "Walnut" });
  await expect(almond).toContainText("Verified");
  await expect(walnut).toContainText("Unverified");
  await shoot("engine-registry");
  await form.getByRole("searchbox").or(form.getByPlaceholder("Search…")).first().fill("wal");
  await expect(almond).toHaveCount(0);
  await walnut.getByRole("button").click();
  await expect(button("Install anyway: Walnut", form)).toBeVisible();
  const installs = () => app.evaluate(() => (globalThis as unknown as { installs: unknown[][] }).installs);
  expect(await installs()).toEqual([]);
  await button("Install anyway: Walnut", form).click();
  await expect.poll(installs).toHaveLength(1);
  expect((await installs())[0]).toEqual(["walnut", expect.objectContaining({ allowUnverified: true })]);
  await expect(walnut).toContainText("Installed");
  while (await page.locator("dialog[open]").count()) {
    await page.keyboard.press("Escape");
    await page.waitForTimeout(100);
  }
});

test("a new chat runs on the engine picked for it", async () => {
  await newChat();
  await picker().click();
  await expect(page.locator(".select-section")).toHaveText(["Pengby", "External engines"]);
  await expect(page.getByRole("option", { name: /Opus 5\.6/ })).toBeVisible();
  await expect(page.getByRole("option", { name: /GPT Main/ }).first()).toBeVisible();
  // Nothing to hand off yet, so nothing says so.
  await expect(page.locator(".select-tag")).toHaveCount(0);
  await expect(page.locator(".engine-quota")).toHaveText("84% used");
  await shoot("model-picker-engines");
  await page.getByRole("option", { name: /Opus 5\.6/ }).click();
  await closePicker();
  await expect(picker()).toContainText("Opus 5.6");
  // Pengby's agents do not go along; its way of planning first does.
  await expect(page.getByRole("combobox", { name: "Agent", exact: true })).toHaveCount(0);
  await expect(page.getByRole("combobox", { name: "Mode", exact: true })).toBeVisible();

  await send("Plant the pear trees");
  await expect(page.locator(".transcript")).toContainText("Claude stand-in heard: Plant the pear trees");
  await idle();
  const thread = await threadOf("Plant the pear trees");
  expect(thread.engine).toMatchObject({ type: "external", instanceId: "claude-code" });
  expect(thread.model).toBe("opus");
  // Another model of the same engine is only another model.
  await picker().click();
  await expect(page.getByRole("option", { name: /Haiku 5\.5/ }).locator(".select-tag")).toHaveCount(0);
  await expect(page.getByRole("option", { name: /GPT Small/ }).locator(".select-tag")).toHaveText("Handoff");
  await page.getByRole("option", { name: /Haiku 5\.5/ }).click();
  await expect.poll(async () => (await threadOf("Plant the pear trees")).model).toBe("haiku");
  await closePicker();
  await expect(page.locator("dialog.handoff-dialog")).toHaveCount(0);
});

test("a chat goes to another engine only when the person says so, whole or as a fork", async () => {
  await newChat();
  await pickModel("Echo 1");
  await closePicker();
  await send("Prune the plum tree");
  await expect(page.locator(".transcript")).toContainText("Echo: Prune the plum tree");
  await idle();
  const before = await threadOf("Prune the plum tree");

  await pickModel(/Opus 5\.6/);
  const dialog = page.getByRole("dialog", { name: "Switch to Claude Code", exact: true });
  await expect(dialog).toContainText("Starts a new Claude Code session with a summary of recent messages.");
  await expect(dialog).toContainText("Earlier messages stay readable through Pengby's transcript tool.");
  await shoot("handoff-dialog");
  await button("Cancel", dialog).click();
  await expect(dialog).toHaveCount(0);
  expect((await threadOf("Prune the plum tree")).engine?.type ?? "native").toBe("native");

  await pickModel(/Opus 5\.6/);
  await button("Fork into Claude Code", dialog).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".handoff")).toContainText("Handed off from Pengby to Claude Code");
  const all = await threads();
  const fork = all.find((thread) => thread.id !== before.id && thread.engine?.type === "external" && thread.parentId === before.id)!;
  expect(fork).toBeTruthy();
  expect(all.find((thread) => thread.id === before.id)!.engine?.type ?? "native").toBe("native");

  // The chat itself, handed over and then back.
  await page.locator(".sidebar").getByText("Prune the plum tree").last().click();
  await expect(page.locator(".handoff")).toHaveCount(0);
  await pickModel(/^GPT Main/);
  await button("Hand off this chat", page.getByRole("dialog", { name: "Switch to Codex", exact: true })).click();
  const divider = button(/Handed off from Pengby to Codex/);
  await expect(divider).toHaveAttribute("aria-expanded", "false");
  await divider.click();
  await expect(page.locator(".handoff-note")).toContainText("Prune the plum tree");
  await send("And the quince");
  await expect(page.locator(".transcript")).toContainText("Codex stand-in heard: And the quince");
  await idle();
  await pickModel("Echo 1");
  const back = page.getByRole("dialog", { name: "Switch to Pengby", exact: true });
  await expect(back).toContainText("Goes on with Pengby's own agent");
  await button("Hand off this chat", back).click();
  await expect(page.locator(".handoff").last()).toContainText("Handed off from Codex to Pengby");
  await send("Back home");
  await expect(page.locator(".transcript")).toContainText("Echo: Back home");
  await idle();
});

test("@ names an engine, whose work shows as a task with its approvals in this chat", async () => {
  await rm(release, { force: true });
  await newChat();
  await pickModel(/house-1/i);
  await closePicker();
  await composer().pressSequentially("@cla");
  const option = page.getByRole("option", { name: /claude-code/ });
  await expect(option).toContainText("External engine");
  await option.click();
  await expect(composer()).toHaveValue("@claude-code ");
  await expect(page.locator(".prompt-context-item")).toHaveCount(0);

  await composer().pressSequentially("check the tests before we tag the release");
  await button("Send message").click();
  // Handing work over is itself asked about in Review.
  await expect(card()).toContainText("Hand work to an external engine");
  await expect(card()).toContainText("Run the whole test suite and hold until it ends.");
  await button("Allow once", card()).click();
  const row = task("Check the orchard tests");
  await expect(row.locator(".agent-task")).toHaveAttribute("data-status", "running");
  await expect(row.locator(".agent-task-engine")).toHaveText(/Claude Code/);
  await expect(row.getByRole("button", { name: /^Stop agent task/ })).toBeVisible();
  await expect(row.getByRole("button", { name: /^Continue in/ })).toHaveCount(0);
  await writeFile(release, "");
  await expect(row.locator(".agent-task")).toHaveAttribute("data-status", "completed");
  await expect(row.locator(".agent-task-detail")).toContainText("1 step");
  await idle();
});

test("an approval of handed-over work names who asks, shows what hides in it, and returns the engine's own answer", async () => {
  await send("@claude-code make a clean build too");
  await expect(card()).toContainText("Hand work to an external engine");
  await button("Allow once", card()).click();
  await expect(card().locator(".prompt-title")).toHaveText("Claude Code wants to run a command");
  await expect(card().locator(".prompt-agent")).toContainText("Clean and build");
  await expect(card().locator(".named-character")).toHaveText(["[U+202E RLO]", "[U+202C PDF]", "[U+200B ZWSP]"]);
  await expect(card()).toContainText("This command deletes files.");
  await expect(button("View agent chat", card())).toBeVisible();
  await shoot("approval-card");
  const lasting = card().getByRole("button", { name: /from now on|for this session/ });
  if (await lasting.count()) await lasting.click();
  else {
    await button("More options", card()).click();
    await page.getByRole("menuitem", { name: /from now on|for this session/ }).click();
  }
  await expect(card()).toHaveCount(0);
  const row = task("Clean and build");
  await expect(row.locator(".agent-task")).toHaveAttribute("data-status", "completed");
  await idle();
  const child = await row.locator(".agent-task").getAttribute("data-child-id");
  const said = (await api<Item[]>("listItems", child)).flatMap((item) => (item.data.type === "assistant_message" ? [item.data.text] : []));
  expect(said.at(-1)).toBe("Answered allow from now on.");
});

test("a finished task goes on as a chat of its own on its engine", async () => {
  const row = task("Clean and build");
  const child = (await row.locator(".agent-task").getAttribute("data-child-id"))!;
  await row.locator(".agent-task").click();
  await expect(page.locator(".transcript")).toContainText("Answered allow from now on.");
  await expect(composer()).toHaveCount(0);
  await button(/^Return to parent|^Back to/).first().click();
  // The chat it was handed over from can itself go to another engine.
  await pickModel(/^GPT Main/);
  await button("Hand off this chat", page.getByRole("dialog", { name: "Switch to Codex", exact: true })).click();
  await expect(page.locator(".handoff")).toContainText("Handed off from Pengby to Codex");
  await send("Now draft the release notes");
  await expect(page.locator(".transcript")).toContainText("Codex stand-in heard: Now draft the release notes");
  await idle();
  await shoot("delegation-and-handoff");
  await row.getByRole("button", { name: /^Continue in Claude Code/ }).click();
  await expect(composer()).toBeEnabled();
  await expect(page.locator(".transcript")).toContainText("Answered allow from now on.");
  expect((await threads()).find((thread) => thread.id === child)).toMatchObject({ isSubagent: false, engine: { instanceId: "claude-code" } });
  await send("Now water it");
  await expect(page.locator(".transcript")).toContainText("Claude stand-in heard: Now water it");
  await idle();
});

test("in Auto what an engine leaves to a person says why, and Yolo answers it and the next one", async () => {
  await claudeCodeOn();
  await newChat();
  await pickModel(/Opus 5\.6/);
  await closePicker();
  await send("Look around");
  // A new chat's turn takes a moment to begin, so its reply is waited for first.
  await expect(page.locator(".transcript")).toContainText("Claude stand-in heard: Look around");
  await idle();
  const approvals = async (mode: "Auto" | "Yolo") => {
    await button(/^Approvals: /).click();
    await page.getByRole("menuitemradio", { name: new RegExp("^" + mode) }).click();
    await expect(button("Approvals: " + mode)).toBeVisible();
  };
  await approvals("Auto");
  await send("Please approve this");
  await expect(card()).toBeVisible();
  await button("Why am I being asked?", card()).click();
  await expect(card().locator(".asked-because-note")).toContainText("Claude Code asks for this even in Auto: This command deletes files.");
  await shoot("asked-because");
  await page.keyboard.press("Escape");
  await expect(card().locator(".asked-because-note")).toHaveCount(0);
  await expect(card()).toBeVisible();
  // Too long for a button, so it is in the menu, where all of it can be read.
  await button("More options", card()).click();
  const lasting = page.getByRole("menuitem", { name: "Allow Bash(npm run build:*) for this session" });
  await expect(lasting).toBeVisible();
  expect(await lasting.evaluate((item) => item.scrollWidth <= item.clientWidth && item.scrollHeight <= item.clientHeight)).toBe(true);
  await shoot("approval-options");
  await page.keyboard.press("Escape");
  await expect(card()).toBeVisible();
  // Yolo answers what waits, once, and what the engine asks from then on.
  await approvals("Yolo");
  await expect(button("Approvals: Yolo")).toHaveClass(/yolo/);
  await expect(card()).toHaveCount(0);
  const answered = page.locator(".transcript").getByText("Answered allow.", { exact: true });
  await expect(answered).toHaveCount(1);
  await idle();
  await send("Please approve this");
  await expect(answered).toHaveCount(2);
  await expect(card()).toHaveCount(0);
  await expect(button("Approvals: Yolo")).toBeVisible();
  await idle();
});

test("a used-up plan says when it starts over and where the chat can go meanwhile", async () => {
  await send("Run into the limit");
  const banner = page.locator(".engine-limit");
  await expect(banner).toContainText("The five-hour limit of this Claude Code plan is used up.");
  await expect(banner).toContainText("Resets");
  await idle();
  await shoot("limit-banner");
  await button("Switch engine", banner).click();
  await page.getByRole("menuitem", { name: /^Codex/ }).click();
  const dialog = page.getByRole("dialog", { name: "Switch to Codex", exact: true });
  await expect(dialog).toBeVisible();
  await button("Cancel", dialog).click();
  await button("Dismiss", banner).click();
  await expect(banner).toHaveCount(0);
});

test("on an engine that can do less, the chat offers only that and says what undoing costs", async () => {
  await rm(release, { force: true });
  await api("addEngine", {
    id: "house-agent",
    config: { name: "House agent", protocol: "acp", command: join(root, "house-agent"), enabled: true },
  });
  await expect.poll(async () => (await engineNamed("House agent"))?.enabled).toBe(true);
  expect((await engineNamed("House agent")).capabilities).toMatchObject({ steer: false, btw: false, compact: false, rollbackConversation: false });
  await newChat();
  await pickModel("Echo 1");
  await closePicker();
  await composer().fill("/");
  const command = (name: string) => page.getByRole("option", { name: new RegExp("^/" + name + "\\b") });
  await expect(command("btw")).toHaveCount(1);
  await expect(command("compact")).toHaveCount(1);
  await composer().fill("");
  await pickModel(/House agent default/);
  await closePicker();
  await composer().fill("/");
  await expect(command("undo")).toHaveCount(1);
  await expect(command("btw")).toHaveCount(0);
  await expect(command("compact")).toHaveCount(0);

  // Its own answers, as it words them, with the ones that last in the menu.
  await send("Please approve a look");
  await expect(card().locator(".prompt-title")).toContainText("House agent");
  await expect(button("Leave it", card())).toBeVisible();
  await expect(button("Look it up", card())).toBeVisible();
  await button("More options", card()).click();
  await expect(page.getByRole("menuitem")).toHaveText([
    "Always look up tickets",
    "Never look up tickets",
    // Pengby's own, which answers this request and changes the chat's mode.
    /^Allow once, then Auto/,
  ]);
  await page.getByRole("menuitem", { name: "Always look up tickets" }).click();
  await expect(page.locator(".transcript")).toContainText("Answered yes-all.");
  await idle();
  // Pengby sees only what this one asks, and the pill says so.
  await expect(button(/^Approvals: /)).toHaveAttribute("title", /Pengby checks the requests House agent sends, not what it does without asking\./);

  // A message sent meanwhile waits; nothing offers to push it in.
  await send("Please hold on");
  await expect(button("Stop response")).toBeVisible();
  await expect(composer()).toHaveAttribute("placeholder", "Queue a message for when this is done…");
  await composer().fill("Then sweep up");
  await expect(button("Send message")).toHaveAttribute("title", "Queue message");
  await button("Send message").click();
  const queued = page.locator(".input-queue");
  await expect(queued).toContainText("Then sweep up");
  await expect(button("Edit queued message", queued)).toBeVisible();
  await expect(button("Steer now", queued)).toHaveCount(0);
  await writeFile(release, "");
  await expect(page.locator(".transcript")).toContainText("Agent stand-in heard: Then sweep up");
  await expect(queued).toHaveCount(0);
  await idle();

  await send("/undo");
  const ask = page.getByRole("dialog", { name: "Undo the last turn?" });
  await expect(ask).toContainText("Restores your files and starts a fresh House agent session on your next message.");
  await button("Cancel", ask).click();
  await expect(page.locator(".conversation-history-notice")).toHaveCount(0);
  await send("/undo");
  await button("Undo last turn", ask).click();
  await expect(page.locator(".conversation-history-notice", { hasText: "House agent starts a fresh session with your next message." })).toBeVisible();
  await expect(composer()).toHaveValue("Then sweep up");
});

test("a server without engines shows nothing about them", async () => {
  await app.evaluate(({ ipcMain }) => {
    const handlers = (ipcMain as unknown as { _invokeHandlers: Map<string, (...args: unknown[]) => Promise<any>> })._invokeHandlers;
    const without = (info: any) =>
      info?.capabilities ? { ...info, capabilities: info.capabilities.filter((name: string) => name !== "engines.v1") } : info;
    const connect = handlers.get("haarness:connect")!;
    handlers.set("haarness:connect", async (...args) => {
      const result = await connect(...args);
      return result.ok && result.value?.info ? { ...result, value: { ...result.value, info: without(result.value.info) } } : result;
    });
    const real = handlers.get("haarness:api")!;
    const shared = globalThis as unknown as { engineCalls: string[] };
    shared.engineCalls = [];
    handlers.set("haarness:api", async (event, raw) => {
      const { method } = raw as { method: string };
      if (/engine/i.test(method)) shared.engineCalls.push(method);
      const result = await real(event, raw);
      return result.ok && method === "info" ? { ...result, value: without(result.value) } : result;
    });
  });
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  await newChat();
  await picker().click();
  await expect(page.getByRole("option", { name: "Echo 1" })).toBeVisible();
  await expect(page.locator(".select-section")).toHaveCount(0);
  await expect(button(/^Connect Claude Code/)).toHaveCount(0);
  await closePicker();
  await button("Settings").click();
  const dialog = page.locator("dialog.settings-dialog");
  await expect(button("Providers", dialog)).toBeVisible();
  await expect(button("Engines", dialog)).toHaveCount(0);
  await page.keyboard.press("Escape");
  await composer().pressSequentially("@cla");
  await expect(page.getByRole("option", { name: /claude-code/ })).toHaveCount(0);
  expect(await app.evaluate(() => (globalThis as unknown as { engineCalls: string[] }).engineCalls)).toEqual([]);
});

test("nothing went wrong in the window along the way", () => {
  expect(errors).toEqual([]);
});
