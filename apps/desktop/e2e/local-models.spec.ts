import { test, expect, _electron as electron, type ElectronApplication, type Locator, type Page } from "@playwright/test";
import { chmod, mkdtemp, mkdir, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { ProviderInfo, RunnerStatus, Thread } from "@haarness/sdk";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";

/*
 * Settings → Local models and the chats its models answer, in the real window
 * with the real server. Pengby Model Runner is a stand-in program
 * (sdks/tests/model_runner.py) that the server starts and stops, so nothing
 * here downloads or runs a model.
 */
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
let app: ElectronApplication, page: Page, root: string, project: string;
let env: Record<string, string>;
const errors: string[] = [];
test.describe.configure({ mode: "serial" });

const api = <R,>(method: string, ...args: unknown[]): Promise<R> =>
  page.evaluate(
    ({ connection, method, args }) => window.haarness.api(connection, method, args) as Promise<never>,
    { connection: "local:" + project, method, args },
  );
const button = (name: string | RegExp, within: Page | Locator = page) =>
  within.getByRole("button", { name, exact: typeof name === "string" });
const dialog = () => page.locator("dialog.settings-dialog");
const row = (model: string) => dialog().locator(`[data-model="${model}"]`);
const picker = () => page.getByRole("combobox", { name: "Model", exact: true });

async function openLocalModels() {
  await button("Settings").click();
  await button("Local models", dialog()).click();
  await expect(dialog().getByRole("heading", { name: "Pengby Model Runner" })).toBeVisible();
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
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-local-models-")));
  project = join(root, "orchard");
  await mkdir(join(project, ".haarness"), { recursive: true });
  await writeFile(join(project, ".haarness/config.toml"), '[defaults]\nprovider="echo"\nmodel="echo-1"\n');
  const program = join(root, "pengby-runner");
  await writeFile(program, `#!/bin/sh\nexec python3 "${resolve("../../sdks/tests/model_runner.py")}" "$@"\n`);
  await chmod(program, 0o755);
  const port = await new Promise<number>((done) => {
    const free = createServer().listen(0, "127.0.0.1", () => {
      const { port } = free.address() as { port: number };
      free.close(() => done(port));
    });
  });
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
    PENGBY_RUNNER_BIN: program,
    PENGBY_RUNNER_URL: `http://127.0.0.1:${port}`,
    PENGBY_RUNNER_HOME: join(root, "runner"),
    // Long enough to look at a download, and to cancel one.
    STAND_IN_DOWNLOAD_SECONDS: "8",
  });
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  app = await electron.launch({ args: ["."], env, timeout: 60_000 });
  page = await app.firstWindow();
  page.setDefaultTimeout(15_000);
  page.on("pageerror", (error) => errors.push(error.message));
  await app.evaluate(({ dialog, shell }, path) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
    // Where the dashboard would have opened.
    shell.openExternal = async (url) => { (globalThis as { opened?: string }).opened = url; };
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
  for (const args of [["runner", "stop"], ["--workspace", project, "serve", "--stop"]])
    try {
      execFileSync(binary, args, { env, cwd: project, stdio: "ignore", timeout: 30_000 });
    } catch { /* Already stopped. */ }
  stopChatHome(binary, env);
  await rm(root, { recursive: true, force: true, maxRetries: 5 });
});

test("the runner is started from its page, which shows the computer, its models and the hub", async () => {
  await openLocalModels();
  await expect(dialog().getByText("Stopped", { exact: true })).toBeVisible();
  await expect(dialog().getByRole("heading", { name: "Pengby Model Hub" })).toHaveCount(0);
  await shoot("local-models-stopped");
  await button("Start", dialog()).click();
  await expect(dialog().getByText("Running", { exact: true })).toBeVisible({ timeout: 40_000 });
  await expect(dialog().getByText("Apple M5 Max · 128 GB memory")).toBeVisible();
  await expect(row("qwen3:4b")).toContainText("In memory");
  await expect(row("gpt-oss:20b")).toContainText("Fits tight");
  await expect(row("deepseek-r1:671b")).toContainText("Too large");
  await expect(dialog().getByText("1 paired computer")).toBeVisible();
  await expect(dialog().getByText("studio-linux")).toBeVisible();
  await shoot("local-models");
  await button("Open dashboard", dialog()).click();
  await expect.poll(() => app.evaluate(() => (globalThis as { opened?: string }).opened)).toBe(env.PENGBY_RUNNER_URL + "/ui");
});

test("another engine is chosen, and one this computer cannot run is not offered", async () => {
  await dialog().getByRole("combobox", { name: "Engine" }).click();
  await expect(page.getByRole("option", { name: /Rack/ })).toBeDisabled();
  await page.getByRole("option", { name: /GGML/ }).click();
  await expect.poll(async () => (await api<RunnerStatus>("runnerStatus")).engine).toBe("ggml");
  await expect(dialog().getByRole("combobox", { name: "Engine" })).toContainText("GGML");
});

test("a model is found in the hub and downloaded, and a download can be cancelled", async () => {
  const search = dialog().getByRole("searchbox", { name: "Search models" });
  await search.fill("vision");
  await expect(row("gemma3:12b")).toBeVisible();
  await expect(row("gpt-oss:20b")).toHaveCount(0);
  await search.fill("");
  await button("Download gpt-oss:20b", dialog()).click();
  await expect(row("gpt-oss:20b").getByRole("progressbar")).toBeVisible();
  await button("Cancel download", row("gpt-oss:20b")).click();
  await expect(button("Download gpt-oss:20b", dialog())).toBeVisible();

  await button("Download gemma3:12b", dialog()).click();
  await expect(row("gemma3:12b")).toContainText(/ of 8\.1 GB · .* left/);
  // Far enough along to see its bar.
  await expect
    .poll(async () => Number(await row("gemma3:12b").getByRole("progressbar").getAttribute("aria-valuenow")))
    .toBeGreaterThan(20);
  await shoot("local-models-download");
  // It moves to the models on the computer by itself.
  await expect(button("Use model", row("gemma3:12b"))).toBeVisible({ timeout: 20_000 });
  await expect(page.locator(".toast")).toContainText("gemma3:12b is ready");
  await expect(row("gemma3:12b")).toHaveCount(1);
  await expect(row("gpt-oss:20b").getByRole("progressbar")).toHaveCount(0);
});

test("Use model gives the chat on screen that model, and it answers", async () => {
  await button("Use model", row("gemma3:12b")).click();
  await expect(dialog()).toHaveCount(0, { timeout: 30_000 });
  await expect(picker()).toContainText(/gemma/i);
  await page.getByRole("textbox", { name: "Message", exact: true }).fill("Hello from Desktop");
  await button("Send message").click();
  await expect(page.getByText("Local: Hello from Desktop").first()).toBeVisible({ timeout: 30_000 });
  const threads = await api<Thread[]>("listThreads");
  expect(threads.map((thread) => [thread.provider, thread.model])).toContainEqual(["pengby-runner", "gemma3:12b"]);
  // In the picker the runner has a name and a mark of its own.
  await picker().click();
  await expect(page.getByRole("option", { name: /qwen3/i }).first()).toBeVisible();
  await expect(page.locator('[data-provider-icon="runner"]').first()).toBeVisible();
  await shoot("local-models-picker");
  await page.keyboard.press("Escape");
});

test("a model is unloaded, and deleted once that is confirmed", async () => {
  await openLocalModels();
  await button("Unload", row("qwen3:4b")).click();
  await expect(row("qwen3:4b")).not.toContainText("In memory");
  const files = async () => (await api<{ models: { id: string }[] }>("runnerModels")).models.map((model) => model.id);
  await button("Delete qwen3:4b", row("qwen3:4b")).click();
  const question = page.getByRole("alertdialog").or(page.getByRole("dialog", { name: /Delete/ })).last();
  await expect(question).toContainText("You can download it again later");
  await button("Cancel", question).click();
  expect(await files()).toContain("qwen3:4b");
  await button("Delete qwen3:4b", row("qwen3:4b")).click();
  await button("Delete", question).click();
  // Its row is the hub's again.
  await expect(button("Download qwen3:4b", dialog())).toBeVisible();
  expect(await files()).toEqual(["gemma3:12b"]);
});

test("stopping the runner takes its models out of the lists by itself", async () => {
  await button("Stop", dialog()).click();
  await expect(dialog().getByText("Stopped", { exact: true })).toBeVisible({ timeout: 30_000 });
  await expect(dialog().locator("[data-model]")).toHaveCount(0);
  await expect
    .poll(async () => (await api<ProviderInfo[]>("providers")).some((provider) => provider.id === "pengby-runner"), { timeout: 40_000 })
    .toBe(false);
  expect(errors).toEqual([]);
});
