import { test, expect, _electron as electron, type ElectronApplication, type Locator, type Page } from "@playwright/test";
import { chmod, mkdtemp, mkdir, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import type { Item } from "@haarness/sdk";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";

/*
 * What a person set up in Pengby once, used from a chat on Claude Code: a
 * skill, an MCP server and Codex. The window, the server, the skill and the
 * MCP server are real; the two engines are played by the script the server's
 * own tests use (crates/haarness-cli/tests/fixtures/host_bridge).
 */
test.skip(process.platform === "win32", "the engines' stand-ins are shell scripts");
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const fixtures = resolve("../../crates/haarness-cli/tests/fixtures/host_bridge");
let app: ElectronApplication, page: Page, root: string, project: string, go: string;
let env: Record<string, string>;
const errors: string[] = [];
test.describe.configure({ mode: "serial" });

const button = (name: string | RegExp, within: Page | Locator = page) =>
  within.getByRole("button", { name, exact: typeof name === "string" });
const composer = () => page.getByRole("textbox", { name: "Message", exact: true });
const card = () => page.locator(".prompt-dock.approval");
const row = (words: string) => page.locator(".transcript .tool-call", { hasText: words });
const work = () => page.locator(".agent-task-row", { hasText: "Check the harbour note" });
const items = (thread: string) =>
  page.evaluate(
    ({ connection, thread }) => window.haarness.api(connection, "listItems", [thread]) as Promise<never>,
    { connection: "local:" + project, thread },
  ) as Promise<Item[]>;
async function write(path: string, text: string) {
  await mkdir(dirname(path), { recursive: true });
  await writeFile(path, text);
}
/** The window as it is, in both themes. */
async function shoot(name: string) {
  await expect(page.locator(".toast")).toHaveCount(0, { timeout: 20_000 });
  for (const scheme of ["light", "dark"] as const) {
    await app.evaluate(({ nativeTheme }, value) => { nativeTheme.themeSource = value; }, scheme);
    await page.emulateMedia({ colorScheme: scheme });
    // The theme fades in.
    await page.waitForTimeout(300);
    await page.screenshot({ path: test.info().outputPath(`${name}-${scheme}.png`) });
  }
}

test.beforeAll(async () => {
  test.setTimeout(120_000);
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-host-bridge-")));
  project = join(root, "harbour");
  go = join(root, "go");
  await write(join(project, "fact.txt"), "The tide turns at noon.\n");
  await write(
    join(project, ".pengby/skills/harbour-notes/SKILL.md"),
    "---\nname: harbour-notes\ndescription: How notes about the harbour are written.\n---\nOne line, in the past tense.\n",
  );
  const use = (tool: string, given: object) => ({ use: tool, with: given });
  const lab = (tool: string, given: object) => use("pengby_mcp_call", { tool, arguments: given });
  const task = { engine: "codex", description: "Check the harbour note", prompt: "Read the note and say whether it is right." };
  await write(
    join(root, "script.json"),
    JSON.stringify([
      {
        when: "have codex check it",
        steps: [
          use("pengby_skill", { name: "harbour-notes" }),
          use("pengby_mcp_tools", { server: "lab", query: "token" }),
          lab("mcp__lab__get_magic_token", { colour: "blue" }),
          lab("bash", { command: "ls" }),
          use("delegate_harness", task),
        ],
        say: "The note follows the house style, and Codex found nothing to change.",
      },
      {
        when: "say whether it is right",
        steps: [use("pengby_skill", { name: "harbour-notes" }), { wait: go }, lab("mcp_resource_read", { server: "lab", uri: "lab://tides" })],
        say: "The note is right: the tide turned at noon.",
      },
    ]),
  );
  await write(
    join(root, "data/config/pengby.json"),
    JSON.stringify({
      defaults: { approval_mode: "review" },
      engines: { "claude-code": { enabled: true }, codex: { enabled: true } },
      lsp: { enabled: false },
      mcp: { lab: { command: "python3", args: [join(fixtures, "tools.py")], env: { NOTES: join(root, "notes") } } },
    }),
  );
  const program = async (id: string) => {
    const path = join(root, "bin", id);
    await write(path, `#!/bin/sh\nexec python3 '${fixtures}/engine.py' ${id} "$@"\n`);
    await chmod(path, 0o755);
    return path;
  };
  const home = join(root, "user-home");
  await mkdir(home, { recursive: true });
  env = isolatedEnv();
  Object.assign(env, {
    HOME: home,
    XDG_CONFIG_HOME: join(home, ".config"),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "home"),
    HAARNESS_DATA_DIR: join(root, "data"),
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_DESKTOP_TEST: "1",
    ENGINE_SCRIPT: join(root, "script.json"),
    PENGBY_CLAUDE_CODE_PATH: await program("claude-code"),
    PENGBY_CODEX_PATH: await program("codex"),
  });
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
  if (!root) return;
  try {
    execFileSync(binary, ["--workspace", project, "serve", "--stop"], { env, stdio: "ignore", timeout: 30_000 });
  } catch { /* Already stopped. */ }
  stopChatHome(binary, env);
  await rm(root, { recursive: true, force: true, maxRetries: 5 });
});

test("Settings says what sharing Pengby's tools gives an engine", async () => {
  await button("Settings").click();
  const dialog = page.locator("dialog.settings-dialog");
  await button("Engines", dialog).click();
  await dialog.locator(".engine-row", { hasText: "Claude Code" }).getByRole("button").first().click();
  const shared = dialog.getByRole("switch", { name: "Share Pengby's tools" });
  await expect(shared).toBeChecked();
  await shared.scrollIntoViewIfNeeded();
  await expect(dialog).toContainText("previews, skills, MCP servers, memory, chat history and other engines.");
  await shoot("settings-engines");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});

test("what an engine does with Pengby's tools reads as in any other chat", async () => {
  await button("New chat").click();
  await page.getByRole("combobox", { name: "Model", exact: true }).click();
  await page.getByRole("option", { name: /haiku/i }).click();
  await button("Done").click();
  await composer().fill("Write the harbour note with the lab's token, then have codex check it.");
  await button("Send message").click();

  // Handing work over is asked about once, and nothing before it was.
  await expect(card()).toContainText("Hand work to an external engine");
  await expect(card()).toContainText("Read the note and say whether it is right.");
  await button("Allow once", card()).click();
  await expect(card()).toHaveCount(0);

  await expect(row("Loaded skill")).toContainText("harbour-notes");
  await expect(row("Searched MCP tools")).toContainText("token in lab");
  // The tool by its own name; the call around it is not the reader's concern.
  const token = row("lab · get_magic_token");
  await token.locator("summary").click();
  await expect(token.locator(".tool-input")).toHaveText("Colour: blue");
  await expect(token.locator(".tool-output")).toContainText("token-blue-4711");
  await expect(token.locator(".tool-image img")).toHaveAttribute("src", /^data:image\/png/);
  await expect(row("Tried to use an MCP tool")).toHaveAttribute("data-status", "failed");
  await expect(page.locator(".transcript")).not.toContainText("pengby_");

  // The work is the card any chat has for it, and names who does it.
  await expect(work().locator(".agent-task")).toHaveAttribute("data-status", "running");
  await expect(work().locator(".agent-task-engine")).toHaveText(/Codex$/);
  await expect(work().locator(".agent-task-detail")).toHaveText("Using a skill");
  await expect(button(/^Stop agent task/, work())).toBeVisible();
  await shoot("delegation-running");
});

test("the work opens as a chat of its own, and its card says how it ended", async () => {
  await work().locator(".agent-task").click();
  await expect(row("Loaded skill")).toContainText("harbour-notes");
  await shoot("delegation-drawer");
  await writeFile(go, "");
  await expect(row("Read an MCP resource")).toContainText("lab://tides");
  await expect(page.locator(".transcript")).toContainText("the tide turned at noon");
  await button(/^Return to parent|^Back to/).first().click();

  await expect(work().locator(".agent-task")).toHaveAttribute("data-status", "completed");
  await expect(work().locator(".agent-task-engine")).toHaveText(/Codex$/);
  await expect(work().locator(".agent-task-detail")).toContainText("2 steps");
  await expect(page.locator(".transcript")).toContainText("Codex found nothing to change");
  await expect(card()).toHaveCount(0);
  await shoot("delegation-done");
  const child = (await work().locator(".agent-task").getAttribute("data-child-id"))!;
  const made = (await items(child)).flatMap((item) => (item.data.type === "tool_call" ? [item.data.name] : []));
  expect(made).toEqual(["pengby_skill", "pengby_mcp_call"]);
});

test("nothing went wrong in the window along the way", () => {
  expect(errors).toEqual([]);
});
