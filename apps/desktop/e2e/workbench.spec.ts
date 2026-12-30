import { Pengby } from "@haarness/sdk";
import { test, expect, _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { stopChatHome } from "./fixtures/chat-home";
import type { BrowserSettingsValue } from "../src/browser-settings";

// Things beside the chat: a file saved out of the project, a project in a
// window of its own, and a site an agent was kept from, allowed where the
// person sees it. Only the native dialogs are given an answer.
let app: ElectronApplication;
let page: Page;
let client: Pengby;
let site: Server;
let temporary: string, workspace: string, siteUrl: string;
let env: Record<string, string>;
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const errors: string[] = [];
const button = (name: string) => page.getByRole("button", { name, exact: true });
/** Not valid UTF-8 and with a zero byte, so nothing may pass it on as text. */
const BYTES = Buffer.from([0x89, 0x50, 0x00, 0xff, 0xfe, 0x0d, 0x0a, 0x80]);

test.beforeAll(async () => {
  test.setTimeout(240000);
  temporary = await realpath(await mkdtemp(join(tmpdir(), "haarness-workbench-")));
  workspace = join(temporary, "harbor");
  await mkdir(join(workspace, ".haarness"), { recursive: true });
  await writeFile(join(workspace, ".haarness/config.toml"), '[defaults]\nprovider="echo"\nmodel="echo-1"\n');
  await writeFile(join(workspace, "notes.md"), "# Notes\r\nKept as written.\r\n");
  await writeFile(join(workspace, "blob.bin"), BYTES);
  site = createServer((_, response) => {
    response.setHeader("Content-Type", "text/html");
    response.end("<!doctype html><title>Harbor site</title><h1>Harbor site</h1>");
  });
  await new Promise<void>((done) => site.listen(0, "127.0.0.1", done));
  siteUrl = `http://127.0.0.1:${(site.address() as AddressInfo).port}`;
  env = {
    ...(process.env as Record<string, string>),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(temporary, "home"),
    HAARNESS_DATA_DIR: join(temporary, "data"),
    HAARNESS_DESKTOP_DATA: join(temporary, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
  };
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  app = await electron.launch({ args: ["."], env, timeout: 60000 });
  page = await app.firstWindow();
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1440, height: 900 });
  await app.evaluate(({ dialog }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
  }, workspace);
  await button("Open another project").click();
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
  site?.closeAllConnections();
  site?.close();
  try {
    execFileSync(binary, ["--workspace", workspace, "--trust-project", "serve", "--stop"], { env, stdio: "ignore", timeout: 30000 });
  } catch {}
  stopChatHome(binary, env);
  if (temporary) await rm(temporary, { recursive: true, force: true, maxRetries: 10 }).catch(() => {});
});

/** Opens a panel beside the chat, with the side panel shut or on another one. */
async function openPanel(name: string) {
  if (await button("Show side panel").isVisible()) await button("Show side panel").click();
  if (await button("Open panel").isVisible()) await button("Open panel").click();
  await button("Open " + name).click();
}

/** Answers the next save dialogs with `path`, or cancels them. */
const saveTo = (path?: string) =>
  app.evaluate(({ dialog }, path) => {
    dialog.showSaveDialog = async (...input: unknown[]) => {
      (globalThis as { saveDialogs?: unknown[] }).saveDialogs = [input.at(-1)];
      return { canceled: !path, filePath: path ?? "" };
    };
  }, path);

test("a file is saved out of the project from its row and from its toolbar, byte for byte", async () => {
  await openPanel("Files");
  const row = page.locator(".file-row", { hasText: "blob.bin" });
  const save = row.getByRole("button", { name: "Save a copy of blob.bin", exact: true });
  await saveTo(join(temporary, "saved.bin"));
  await row.hover();
  await expect(save).toBeVisible();
  await save.click();
  await expect(page.getByText("Saved a copy of blob.bin")).toBeVisible();
  expect(await readFile(join(temporary, "saved.bin"))).toEqual(BYTES);
  // The dialog proposes the file's own name.
  const asked = await app.evaluate(() => (globalThis as { saveDialogs?: { defaultPath?: string }[] }).saveDialogs?.[0]);
  expect(asked?.defaultPath).toMatch(/[\\/]blob\.bin$/);
  // The open file has the same in its toolbar; its line ends stay as they are.
  await page.locator(".file-row", { hasText: "notes.md" }).locator(".file-entry").click();
  const toolbar = page.locator(".explorer").getByRole("button", { name: "Save a copy of notes.md", exact: true }).last();
  await expect(toolbar).toBeVisible();
  await saveTo(join(temporary, "saved.md"));
  await toolbar.click();
  await expect.poll(() => readFile(join(temporary, "saved.md"), "utf8").catch(() => "")).toBe("# Notes\r\nKept as written.\r\n");
  // Closed without a choice, nothing is saved and nothing is said.
  await saveTo();
  await toolbar.click();
  await page.waitForTimeout(500);
  await expect(page.locator(".file-error, .toast.error")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("a project opens in a new window that is already on it, beside this one", async () => {
  await page.locator(".sidebar").getByText("harbor", { exact: true }).first().hover();
  await button("Project options for harbor").click();
  const opened = app.waitForEvent("window");
  await page.getByRole("menuitem", { name: "Open in a new window", exact: true }).click();
  const second = await opened;
  second.on("pageerror", (error) => errors.push(error.message));
  await expect(second.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60000 });
  await expect(second.locator(".conversation-empty")).toContainText("harbor");
  // This window stays where it was, and each has a message box of its own.
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true");
  const box = second.getByRole("textbox", { name: "Message", exact: true });
  await box.fill("Only in the new window");
  await expect(page.getByRole("textbox", { name: "Message", exact: true })).toHaveValue("");
  await box.fill("");
  await second.close();
  expect(errors).toEqual([]);
});

test("a site the agent was kept from is allowed from the browser panel, and the agent then opens it", async () => {
  const settings = async (input: Record<string, unknown>) =>
    (await client.manageResource("browser-settings", { ...input, scope: "project" } as never)) as unknown as { data: BrowserSettingsValue };
  const input = page.getByRole("textbox", { name: "Message", exact: true });
  const open = async () => {
    await input.fill(`!tool browser_tabs_open {"url":"${siteUrl}/"}`);
    await input.press("Enter");
  };
  // The chat's browser joins once there is a chat and its panel is open.
  await input.fill("Look at the harbor site");
  await input.press("Enter");
  await expect(page.locator(".transcript")).toContainText("Echo: Look at the harbor site");
  await openPanel("Browser");
  await expect(page.locator(".browser-panel")).toBeVisible();
  const [chat] = await client.listThreads();
  await expect
    .poll(async () => {
      const result = await client.callBrowserTool(chat.id, { name: "browser_tabs_list", arguments: {} });
      if (result.isError) return false;
      const { browsers = [] } = JSON.parse(result.output) as { browsers?: { browser: string; available?: boolean }[] };
      return browsers.every((entry) => entry.browser !== "haarness" || entry.available !== false);
    })
    .toBe(true);
  const { data } = await settings({ action: "get" });
  const policy = structuredClone(data.scopePolicy ?? data.inheritedPolicy);
  policy.enabled = true;
  policy.sites = [];
  policy.defaults.browsing = "deny";
  await settings({ action: "set", policy, revision: data.revision });
  await open();
  const notice = page.locator(".browser-blocked");
  await expect(notice).toContainText("Agents can’t open " + siteUrl.replace(/^https:\/\//, ""), { timeout: 30000 });
  for (const theme of ["light", "dark"] as const) {
    await page.evaluate((theme) => window.haarness.preferences({ theme }), theme);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await page.screenshot({ path: test.info().outputPath(`blocked-site-${theme}.png`) });
  }
  await notice.getByRole("button", { name: "Allow this site", exact: true }).click();
  await expect(notice).toHaveCount(0);
  const after = (await settings({ action: "get" })).data;
  expect(after.policy.defaults.browsing).toBe("deny");
  expect(after.policy.sites).toHaveLength(1);
  expect(after.policy.sites[0]).toMatchObject({ browsing: "allow" });
  await expect(button("Stop response")).toHaveCount(0);
  await open();
  await expect(page.locator(".transcript")).toContainText("Opened a tab", { timeout: 60000 });
  await expect(notice).toHaveCount(0);
  expect(errors).toEqual([]);
});
