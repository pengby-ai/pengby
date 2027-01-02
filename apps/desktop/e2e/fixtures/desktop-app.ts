import { expect, _electron as electron, type CDPSession, type ElectronApplication, type Page } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { stopChatHome } from "./chat-home";
import { scriptedModel, type Line } from "./scripted-model";

/**
 * The built app on a project of its own. Its model plays `lines`, or repeats
 * each message when there are none. Everything it writes is in one temporary
 * folder, removed by `stop`.
 */
export interface DesktopApp {
  app: ElectronApplication;
  page: Page;
  client: Pengby;
  api: { url: string; token: string };
  env: Record<string, string>;
  temporary: string;
  workspace: string;
  /** Errors the page threw. */
  errors: string[];
  /** What the scripted model was asked: the messages of each request. */
  asked: string[];
  open(title: string): Promise<string>;
  /** Sends a message and waits for its reply to end. */
  send(text: string): Promise<void>;
  /** Waits until no chat works and nothing on the page still moves. */
  settled(): Promise<void>;
  shot(name: string): Promise<void>;
  look(theme: "dark" | "light"): Promise<void>;
  /** `closed` runs once the app is gone, while its folder is still there: the
   * place to stop other servers, which an open app would start again. */
  stop(closed?: () => void): Promise<void>;
}

/** HAARNESS_SHOTS=<folder> keeps the specs' pictures there, at twice the size of the page. */
const shots = process.env.HAARNESS_SHOTS;

const sessions = new WeakMap<Page, CDPSession>();
/** Draws the page at two pixels a point, whatever screen this runs on. */
async function sharp(page: Page) {
  const session = sessions.get(page) ?? (await page.context().newCDPSession(page));
  sessions.set(page, session);
  if ((await page.evaluate(() => devicePixelRatio)) !== 2)
    await session.send("Emulation.setDeviceMetricsOverride", { ...page.viewportSize()!, deviceScaleFactor: 2, mobile: false });
  return session;
}

export async function startDesktopApp(
  name: string,
  options: {
    lines?: Line[];
    /** Ids its model is listed under too. */
    models?: string[];
    /** The project folder's name. */
    project?: string;
    env?: (temporary: string) => Record<string, string>;
    files?: Record<string, string>;
    /** Added to the project's config.toml. */
    config?: string;
  } = {},
): Promise<DesktopApp> {
  const temporary = await realpath(await mkdtemp(join(process.env.HAARNESS_E2E_DIR ?? tmpdir(), `haarness-${name}-`)));
  const workspace = join(temporary, options.project ?? "workspace");
  const scripted = options.lines && (await scriptedModel(options.lines, options.models));
  const model = scripted ? { provider: "house", model: "house-1" } : { provider: "echo", model: "echo-1" };
  const files = {
    ".pengby/config.toml":
      `[defaults]\nprovider="${model.provider}"\nmodel="${model.model}"\n` +
      (scripted
        ? `[providers.house]\nname="House models"\nprotocol="openai-chat-completions"\nbase_url="http://127.0.0.1:${scripted.port}/v1"\nrequires_auth=false\ntools=true\n`
        : "") +
      (options.config ?? ""),
    ...options.files,
  };
  for (const [path, text] of Object.entries(files)) {
    await mkdir(join(workspace, path, ".."), { recursive: true });
    await writeFile(join(workspace, path), text);
  }
  const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
  const env: Record<string, string> = {
    ...(process.env as Record<string, string>),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(temporary, "home"),
    HAARNESS_DATA_DIR: join(temporary, "data"),
    HAARNESS_DESKTOP_DATA: join(temporary, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
    ...options.env?.(temporary),
  };
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  const app = await electron.launch({ args: ["."], env, timeout: 60_000 });
  const page = await app.firstWindow();
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1280, height: 900 });
  // From the start: a page that changes its scale closes its menus.
  if (shots) await sharp(page);
  await app.evaluate(({ dialog }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
  }, workspace);
  await page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 90_000 });
  const api = JSON.parse(
    execFileSync(binary, ["--workspace", workspace, "--trust-project", "desktop"], {
      env,
      input: '{"action":"connect"}',
      encoding: "utf8",
      timeout: 120_000,
    }),
  ) as { url: string; token: string };
  const client = new Pengby({ baseUrl: api.url, token: api.token });
  const settled = async () => {
    await expect.poll(async () => (await client.activeTurns()).length, { timeout: 60_000 }).toBe(0);
    await expect(page.locator(".assistant-activity")).toHaveCount(0);
    await still();
  };
  const still = () =>
    page.evaluate(async () => {
      const running = document.getAnimations().filter((item) => item.effect?.getComputedTiming().iterations !== Infinity);
      await Promise.all(running.map((item) => item.finished.catch(() => {})));
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
  return {
    app, page, client, api, env, temporary, workspace, errors,
    asked: scripted?.asked ?? [],
    async open(title) {
      const { id } = await client.createThread({ title, ...model });
      await page.locator(".sessions").getByRole("button", { name: title, exact: true }).click();
      await expect(page.locator(".composer textarea")).toBeEditable();
      return id;
    },
    async send(text) {
      await page.locator(".composer textarea").fill(text);
      await page.locator(".composer textarea").press("Enter");
      await expect(page.locator(".message.user").last()).toContainText(text.slice(0, 20));
      await settled();
    },
    settled,
    async shot(file) {
      if (!shots) return;
      await mkdir(shots, { recursive: true });
      const session = await sharp(page);
      await still();
      const { data } = await session.send("Page.captureScreenshot", { format: "png" });
      await writeFile(join(shots, file), Buffer.from(data, "base64"));
    },
    async look(theme) {
      await page.evaluate((value) => window.haarness.preferences({ theme: value }), theme);
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    },
    async stop(closed) {
      client.close();
      scripted?.server.closeAllConnections();
      scripted?.server.close();
      await app.close().catch(() => {});
      closed?.();
      try {
        execFileSync(binary, ["--workspace", workspace, "--trust-project", "serve", "--stop"], {
          env,
          stdio: "ignore",
          timeout: 30_000,
        });
      } catch {}
      stopChatHome(binary, env);
      await rm(temporary, { recursive: true, force: true }).catch(() => {});
    },
  };
}
