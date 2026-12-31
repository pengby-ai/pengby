import { test, expect, _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { copyFile, mkdtemp, mkdir, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { EngineInfo, Turn } from "@haarness/sdk";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";
import { writeEngine } from "./fixtures/mock-engine.mjs";

/*
 * Passive auto-enable + calm New-Chat discovery strip: engines installed and
 * signed in on this computer come on by themselves, appear once quietly under
 * the composer with one-click toggles, never block chat, and never return once
 * dismissed or sent past unless another engine appears later.
 */
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const reviewDir = process.env.REVIEW_SHOTS_DIR;
let app: ElectronApplication, page: Page, root: string, project: string, home: string;
let env: Record<string, string>;
/** The environment of the window with nothing connected, once there is one. */
let bareEnv: Record<string, string> | undefined;
const errors: string[] = [];
test.describe.configure({ mode: "serial" });

const api = <R,>(method: string, ...args: unknown[]): Promise<R> =>
  page.evaluate(
    ({ connection, method, args }) => window.haarness.api(connection, method, args) as Promise<never>,
    { connection: "local:" + project, method, args },
  );
const button = (name: string | RegExp) =>
  page.getByRole("button", { name, exact: typeof name === "string" });
const composer = () => page.getByRole("textbox", { name: "Message", exact: true });
const picker = () => page.getByRole("combobox", { name: "Model", exact: true });
const strip = () => page.getByRole("group", { name: "Ready on this computer", exact: true });
const chip = (name: string) => strip().getByRole("checkbox", { name, exact: true });
const idle = () =>
  expect.poll(async () => (await api<Turn[]>("activeTurns")).length, { timeout: 30_000 }).toBe(0);
const engines = () => api<EngineInfo[]>("listEngines");
const engineNamed = async (id: string) => (await engines()).find((item) => item.id === id)!;

async function shot(filename: string, scheme: "dark" | "light") {
  await expect(page.locator(".toast")).toHaveCount(0, { timeout: 20_000 });
  await app.evaluate(({ nativeTheme }, value) => { nativeTheme.themeSource = value; }, scheme);
  await page.emulateMedia({ colorScheme: scheme });
  await expect.poll(() => page.evaluate(() => matchMedia("(prefers-color-scheme: dark)").matches)).toBe(scheme === "dark");
  await page.waitForTimeout(300);
  const out = test.info().outputPath(filename);
  await page.screenshot({ path: out });
  if (reviewDir) {
    await mkdir(reviewDir, { recursive: true });
    await copyFile(out, join(reviewDir, filename));
  }
  await app.evaluate(({ nativeTheme }) => { nativeTheme.themeSource = "system"; });
  await page.emulateMedia({ colorScheme: null });
}

test.beforeAll(async () => {
  test.setTimeout(120_000);
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-engine-discovery-")));
  project = join(root, "meadow");
  home = join(root, "home");
  await mkdir(join(project, ".haarness"), { recursive: true });
  await mkdir(join(home, ".codex"), { recursive: true });
  await mkdir(join(home, ".gemini", "antigravity-cli"), { recursive: true });

  await writeFile(
    join(project, ".haarness/config.toml"),
    '[defaults]\nprovider="echo"\nmodel="echo-1"\napproval_mode="review"\n',
  );
  await writeFile(join(project, "readme.md"), "# Meadow\n");
  const git = (...args: string[]) => execFileSync("git", args, { cwd: project, stdio: "ignore" });
  git("init", "-b", "main");
  git("add", ".");
  git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "-m", "fixture");

  // Passive sign-in marks on disk for Claude Code, Codex, and Antigravity.
  await writeFile(join(home, ".claude.json"), JSON.stringify({ oauthAccount: { emailAddress: "a@example.test" } }));
  await writeFile(join(home, ".codex", "auth.json"), JSON.stringify({ tokens: { access_token: "test" } }));
  await writeFile(join(home, ".gemini", "antigravity-cli", "antigravity-oauth-token"), "token");

  const program = (name: string, kind: "claude" | "codex" | "acp") => {
    const file = join(root, name);
    writeEngine(file, kind);
    return file;
  };
  env = isolatedEnv();
  Object.assign(env, {
    HOME: home,
    XDG_CONFIG_HOME: join(home, ".config"),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "pengby-home"),
    HAARNESS_DATA_DIR: join(root, "data"),
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
    PENGBY_CLAUDE_CODE_PATH: program("claude", "claude"),
    PENGBY_CODEX_PATH: program("codex", "codex"),
    PENGBY_ANTIGRAVITY_PATH: program("agy", "acp"),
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

test.afterAll(async () => {
  if (app) {
    await app.evaluate(({ BrowserWindow }) => {
      for (const win of BrowserWindow.getAllWindows()) win.destroy();
    }).catch(() => {});
    await app.close().catch(() => {});
  }
  if (!root) return;
  for (const [folder, of] of [[join(root, "meadow"), env], [join(root, "bare"), bareEnv]] as const) {
    if (!of) continue;
    try {
      execFileSync(binary, ["--workspace", folder, "serve", "--stop"], { env: of, stdio: "ignore", timeout: 30_000 });
    } catch { /* Already stopped. */ }
    stopChatHome(binary, of);
  }
  await rm(root, { recursive: true, force: true, maxRetries: 5 });
});

test("signed-in built-in engines auto-enable quietly while Pengby Native remains default", async () => {
  await expect(strip()).toBeVisible();
  // Pengby Native stays the default selection when configured.
  await expect(picker()).toContainText("Echo 1");
  await expect(chip("Claude Code")).toHaveAttribute("aria-checked", "true");
  await expect(chip("Codex")).toHaveAttribute("aria-checked", "true");
  await expect(chip("Antigravity")).toHaveAttribute("aria-checked", "true");

  const list = await engines();
  for (const id of ["claude-code", "codex", "antigravity"]) {
    const info = list.find((item) => item.id === id)!;
    expect(info.enabled).toBe(true);
    expect(info.autoEnabled).toBe(true);
    expect(info.autoDelegate).toBe(false);
  }

  await shot("discovery-strip-dark.png", "dark");
  await shot("discovery-strip-light.png", "light");
});

test("clicking a chip disables and re-enables immediately, and fits narrow windows cleanly", async () => {
  await chip("Codex").click();
  await expect(chip("Codex")).toHaveAttribute("aria-checked", "false");
  // Chip stays visible in the strip so an accidental click is reversible.
  await expect(chip("Codex")).toBeVisible();
  await expect.poll(async () => (await engineNamed("codex")).enabled).toBe(false);
  expect((await engineNamed("codex")).autoEnabled).toBe(false);
  expect((await engineNamed("claude-code")).enabled).toBe(true);

  await shot("discovery-strip-unchecked-dark.png", "dark");

  // Verify narrow window wraps cleanly without horizontal overflow.
  const before = page.viewportSize() ?? { width: 1200, height: 820 };
  await page.setViewportSize({ width: 720, height: 760 });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  expect(overflow).toBeLessThanOrEqual(0);
  await page.setViewportSize(before);

  // Re-enabling works in one click.
  await chip("Codex").click();
  await expect(chip("Codex")).toHaveAttribute("aria-checked", "true");
  await expect.poll(async () => (await engineNamed("codex")).enabled).toBe(true);

  // Turn Codex off again before dismissing so we verify persistence across reload.
  await chip("Codex").click();
  await expect(chip("Codex")).toHaveAttribute("aria-checked", "false");
  await expect.poll(async () => (await engineNamed("codex")).enabled).toBe(false);

  await strip().getByRole("button", { name: "Dismiss", exact: true }).click();
  await expect(strip()).toHaveCount(0);

  // Reload: strip stays gone and Codex stays permanently off.
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  await expect(strip()).toHaveCount(0);
  expect((await engineNamed("codex")).enabled).toBe(false);
  expect((await engineNamed("claude-code")).enabled).toBe(true);
});

test("opening the Model Picker shows auto-enabled engines and lazily loads models without blocking", async () => {
  await picker().click();
  await expect(page.getByRole("option", { name: /Claude Code/ })).toBeVisible();
  await expect(page.getByRole("option", { name: /Antigravity/ })).toBeVisible();
  await expect(page.getByRole("option", { name: /Codex/ })).toHaveCount(0);
  // Lazy probe populates real models in the background.
  await expect.poll(async () => (await engineNamed("claude-code")).models?.length ?? 0, { timeout: 15_000 }).toBeGreaterThan(0);
  await button("Done").click();
  await expect(page.getByRole("listbox")).toHaveCount(0);
});

test("a newly discovered engine later surfaces alone, and sending a message acknowledges it permanently", async () => {
  // Simulate Antigravity arriving after Claude Code & Codex were already acknowledged.
  await page.evaluate(async () => {
    const key = "pengby:engines-acknowledged:v1";
    const stored = (await window.haarness.storage(key)) as Record<string, string[]>;
    const next = Object.fromEntries(
      Object.entries(stored).map(([server, ids]) => [server, ids.filter((id) => id !== "antigravity")]),
    );
    await window.haarness.storage(key, next);
  });
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  await expect(strip()).toBeVisible();
  await expect(chip("Antigravity")).toBeVisible();
  await expect(chip("Claude Code")).toHaveCount(0);

  // Sending a message auto-acknowledges the strip permanently.
  await composer().fill("Hello from auto-enable test");
  await button("Send message").click();
  await idle();
  await button("New chat").click();
  await expect(composer()).toBeEnabled();
  await expect(strip()).toHaveCount(0);
});

test("with no provider, the first thing typed goes to an engine, and turning engines off never asks for one", async () => {
  // Another project, of a person who has connected nothing.
  await app.close();
  const bare = join(root, "bare");
  await mkdir(bare);
  bareEnv = { ...env, HAARNESS_HOME: join(root, "bare-home"), HAARNESS_DATA_DIR: join(root, "bare-data"), HAARNESS_DESKTOP_DATA: join(root, "bare-desktop") };
  delete bareEnv.HAARNESS_TEST_PROVIDER;
  const slow = join(root, "slow");
  await mkdir(slow);
  bareEnv.MOCK_ENGINE_SLOW = slow;
  app = await electron.launch({ args: ["."], env: bareEnv, timeout: 60_000 });
  page = await app.firstWindow();
  page.setDefaultTimeout(15_000);
  page.on("pageerror", (error) => errors.push(error.message));
  await expect(composer()).toBeFocused();
  await app.evaluate(({ dialog }, path) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [path] });
  }, bare);
  await button("Open another project").click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  project = bare;
  await expect(composer()).toBeFocused();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect(picker()).toContainText("Claude Code default");

  // In a narrow window the strip's buttons stay beside its words, with the chips
  // under them, and no control of the message box is cut off by the engine's name.
  const before = page.viewportSize() ?? { width: 1200, height: 820 };
  for (const width of [760, 700, 640]) {
    await page.setViewportSize({ width, height: 760 });
    await expect.poll(() => page.evaluate(() => {
      const box = (selector: string) => document.querySelector(selector)!.getBoundingClientRect();
      const [words, end, chips, row] = [".engine-strip-label", ".engine-strip-end", ".engine-chips", ".composer-leading"].map(box);
      const controls = [...document.querySelectorAll(".composer-leading > *")].map((item) => item.getBoundingClientRect());
      return {
        beside: end.top < words.bottom && end.left >= words.right,
        under: chips.top >= Math.max(words.bottom, end.bottom) - 1,
        whole: controls.every((item) => item.left >= row.left - 1 && item.right <= row.right + 1),
      };
    }), { message: `${width} pixels wide` }).toEqual({ beside: true, under: true, whole: true });
  }
  await page.setViewportSize(before);

  // The composer goes on to the next engine at once, and asks for nothing when none is left.
  const settled = (name: string) => expect(chip(name)).not.toHaveAttribute("aria-busy", "true", { timeout: 30_000 });
  await chip("Claude Code").click();
  await expect(picker()).toContainText("Codex default");
  await chip("Codex").click();
  await expect(picker()).toContainText("Antigravity default");
  await chip("Antigravity").click();
  await expect(button("Connect a provider")).toBeVisible();
  for (const name of ["Claude Code", "Codex", "Antigravity"]) await settled(name);
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  for (const name of ["Antigravity", "Codex", "Claude Code"]) await chip(name).click();
  await expect(picker()).toContainText("Claude Code default", { timeout: 30_000 });

  // Two presses faster than the server answers: the last one counts.
  await settled("Codex");
  await chip("Codex").evaluate((chip: HTMLElement) => { chip.click(); chip.click(); });
  await settled("Codex");
  await expect(chip("Codex")).toHaveAttribute("aria-checked", "true");
  expect((await engineNamed("codex")).enabled).toBe(true);

  // Models that arrive while the picker is open, one engine's after another's,
  // move neither it nor the row in use.
  for (const kind of ["claude", "codex", "acp"]) await writeFile(join(slow, kind), "");
  await picker().click();
  const popover = page.locator(".select-popover");
  await page.keyboard.press("ArrowDown");
  const row = popover.locator(".select-option.highlighted");
  await expect(row).toContainText("Codex default");
  const [box, at] = [await popover.boundingBox(), (await row.boundingBox())!.y];
  for (const [kind, model] of [["claude", /Opus 5\.6/], ["codex", /^GPT Small/], ["acp", /Carbon/]] as const) {
    await rm(join(slow, kind));
    await expect(popover.getByRole("option", { name: model })).toHaveCount(1, { timeout: 30_000 });
    await expect(row).toContainText("Codex default");
    expect(await popover.boundingBox(), kind).toEqual(box);
    expect(Math.abs((await row.boundingBox())!.y - at), kind).toBeLessThanOrEqual(1);
  }
  await expect(popover.getByText("Loading models…")).toHaveCount(0, { timeout: 30_000 });

  // One chosen in the picker, then turned off, leaves the chat to the next; back on, it is chosen again.
  await page.keyboard.press("Enter");
  await button("Done").click();
  await expect(picker()).toContainText("Codex");
  await chip("Codex").click();
  await expect(picker()).toContainText("Claude Code default");
  await settled("Codex");
  await chip("Codex").click();
  await expect(picker()).toContainText("Codex", { timeout: 30_000 });

  await composer().fill("Hello with nothing connected");
  await composer().press("Enter");
  await expect(page.locator(".transcript")).toContainText("Hello with nothing connected");
  await idle();
  await expect(strip()).toHaveCount(0);
});

test("nothing went wrong in the window", () => {
  expect(errors).toEqual([]);
});
