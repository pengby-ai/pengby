import { test, expect, _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { chmod, mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { WebSocketServer, type WebSocket } from "ws";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";

/*
 * Yolo holds back remote sharing: the real window, the real server and the
 * real connector processes, against a Pengby Cloud this test plays, which
 * knows a computer is reachable only while its connector holds the relay.
 *
 * HAARNESS_YOLO_SHOTS=<folder> keeps the light, dark, French and Arabic shots.
 */
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const shots = process.env.HAARNESS_YOLO_SHOTS;
const account = "00000000-0000-4000-8000-00000000d001";
// One window goes through them all, turning access and approvals on and off.
test.describe.configure({ mode: "serial" });
let app: ElectronApplication;
let page: Page;
let root: string;
let project: string;
let env: Record<string, string>;
let cloud: Awaited<ReturnType<typeof playCloud>>;
let settingsFile: string;

/** Accounts, registrations and the relay, as far as a connector needs them. */
async function playCloud() {
  const links = new Map<string, WebSocket>();
  const chats = new Map<string, { host: string; title: string }>();
  let opened = 0;
  const json = (response: ServerResponse, status: number, body?: unknown) => {
    response.writeHead(status, { "Content-Type": "application/json" });
    response.end(body === undefined ? undefined : JSON.stringify(body));
  };
  const server = createServer(async (request: IncomingMessage, response: ServerResponse) => {
    const path = new URL(request.url!, "http://cloud").pathname;
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(Buffer.from(chunk));
    const body = chunks.length && request.headers["content-type"]?.includes("json") ? JSON.parse(Buffer.concat(chunks).toString()) : {};
    if (path === "/oauth/token") return json(response, 200, { access_token: "renewed", refresh_token: "again", expires_in: 3600 });
    if (path === "/api/v1/me")
      return json(response, 200, {
        user: { id: "u1", displayName: "Sharing test", email: "sharing@fixture.invalid" },
        accounts: [{ id: account, name: "Sharing test", role: "owner", kind: "personal" }],
        defaultAccountId: account,
      });
    if (path === "/api/v1/remote-hosts" && request.method === "POST") return json(response, 200, { id: body.id });
    const publish = /^\/api\/v1\/remote-hosts\/([^/]+)\/sessions$/.exec(path);
    if (publish) {
      const known = [...chats].find(([, chat]) => chat.host === publish[1]);
      const id = known?.[0] ?? randomUUID();
      chats.set(id, { host: publish[1], title: body.title });
      return json(response, 200, { id, title: body.title });
    }
    const item = /^\/api\/v1\/remote-(hosts|sessions)\/([^/]+)$/.exec(path);
    if (item && request.method === "DELETE") {
      if (item[1] === "sessions") chats.delete(item[2]);
      return json(response, 204);
    }
    if (item?.[1] === "hosts") return json(response, 200, { id: item[2], connected: links.has(item[2]) });
    if (item) {
      const chat = chats.get(item[2]);
      return chat ? json(response, 200, { id: item[2], connected: links.has(chat.host) }) : json(response, 404, {});
    }
    json(response, 404, { error: { code: "not_found", message: "Not found" } });
  });
  const sockets = new WebSocketServer({ noServer: true });
  server.on("upgrade", (request, socket, head) => {
    const host = /^\/api\/v1\/remote-hosts\/([^/]+)\/connect$/.exec(request.url ?? "")?.[1];
    if (!host) return socket.destroy();
    sockets.handleUpgrade(request, socket, head, (link) => {
      opened++;
      links.set(host, link);
      link.on("close", () => links.get(host) === link && links.delete(host));
      link.on("error", () => {});
      link.send(JSON.stringify({ type: "ready", version: 1 }));
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return {
    url: `http://127.0.0.1:${(server.address() as { port: number }).port}`,
    /** How many connectors hold the relay now, and how many ever did. */
    links: () => links.size,
    opened: () => opened,
    close: () => {
      for (const link of links.values()) link.terminate();
      server.closeAllConnections();
      server.close();
    },
  };
}

const control = () => page.locator(".titlebar").getByRole("button", { name: /^(Remote access|Accès à distance|الوصول عن بُعد)$/ });
const notice = () => page.locator(".sharing-notice");
const dialog = () => page.locator(".remote-dialog");
const preferences = (value: Record<string, unknown>) =>
  page.evaluate((next) => window.haarness.preferences(next as never), value);
const approvals = (mode: string) => writeFile(settingsFile, JSON.stringify({ defaults: { approval_mode: mode } }));
const saved = async () => JSON.parse(await readFile(settingsFile, "utf8")).defaults.approval_mode;
const rpc = (input: object) =>
  JSON.parse(execFileSync(binary, ["account", "--rpc"], { env, encoding: "utf8", input: JSON.stringify(input), timeout: 30000 }));
const red = async () => {
  const dot = control().locator(".icon-button-dot");
  await expect(dot).toBeVisible();
  return dot.evaluate((element) => {
    const probe = document.body.appendChild(document.createElement("i"));
    probe.style.color = "var(--danger)";
    const wanted = getComputedStyle(probe).color;
    probe.remove();
    return getComputedStyle(element).backgroundColor === wanted;
  });
};

/** Every word of the notice is inside it, and it is inside the window. */
async function whole(selector: string) {
  const problems = await page.locator(selector).evaluate((element) => {
    const found: string[] = [];
    const box = element.getBoundingClientRect();
    if (box.left < 0 || box.right > innerWidth || box.bottom > innerHeight) found.push("outside the window");
    if (element.scrollWidth > element.clientWidth + 1) found.push("scrolls sideways");
    for (const item of element.querySelectorAll<HTMLElement>(".sharing-paused p, .sharing-paused button")) {
      const inner = item.getBoundingClientRect();
      if (inner.left < box.left || inner.right > box.right || inner.bottom > box.bottom) found.push("cut off: " + item.textContent);
      if (item.scrollWidth > item.clientWidth + 1 || item.scrollHeight > item.clientHeight + 1) found.push("clipped: " + item.textContent);
    }
    return found;
  });
  expect(problems).toEqual([]);
}
async function shoot(name: string) {
  if (!shots) return;
  await mkdir(shots, { recursive: true });
  await page.mouse.move(0, 0);
  await expect(page.locator(".toast")).toHaveCount(0, { timeout: 15000 });
  await page.waitForTimeout(250);
  await page.screenshot({ path: join(shots, name + ".png") });
}

test.beforeAll(async () => {
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-yolo-sharing-")));
  project = join(root, "project");
  const [data, cloudFolder] = [join(root, "data"), join(root, "account")];
  for (const folder of [join(project, ".haarness"), join(data, "config"), cloudFolder]) await mkdir(folder, { recursive: true });
  await writeFile(join(project, ".haarness/config.toml"), '[defaults]\nprovider="echo"\nmodel="echo-1"\n[lsp]\nenabled=false\n');
  settingsFile = join(data, "config/pengby.json");
  cloud = await playCloud();
  const credentials = join(cloudFolder, "credentials.json");
  await writeFile(credentials, JSON.stringify({ apiUrl: cloud.url + "/", accessToken: "first", accessExpiresAt: new Date(Date.now() + 3_600_000).toISOString(), refreshToken: "refresh" }));
  await chmod(credentials, 0o600);
  await approvals("yolo");
  env = {
    ...isolatedEnv(["ELECTRON_RUN_AS_NODE", "ELECTRON_RENDERER_URL"]),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "home"),
    HAARNESS_DATA_DIR: data,
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_CLOUD_CONFIG_DIR: cloudFolder,
    HAARNESS_CLOUD_API_URL: cloud.url,
    HAARNESS_CLOUD_WEB_ORIGIN: cloud.url,
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
  };
  app = await electron.launch({ args: ["."], env, timeout: 60000 });
  await app.evaluate(({ dialog, BrowserWindow }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
    BrowserWindow.getAllWindows()[0]?.setSize(1280, 820);
  }, project);
  page = await app.firstWindow();
  page.setDefaultTimeout(10000);
  await page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60000 });
});

test.afterAll(async () => {
  test.setTimeout(120000);
  try { rpc({ action: "remote-access", change: "off" }); } catch {}
  await app?.evaluate(({ BrowserWindow }) => {
    for (const window of BrowserWindow.getAllWindows()) window.destroy();
  }).catch(() => {});
  await app?.close().catch(() => {});
  try {
    const { items } = JSON.parse(execFileSync(binary, ["--workspace", project, "remote", "status", "--json"], { env, encoding: "utf8", timeout: 30000 }));
    for (const item of items as { id: string; running: boolean }[])
      if (item.running) execFileSync(binary, ["--workspace", project, "remote", "disable", item.id], { env, stdio: "ignore", timeout: 30000 });
  } catch {}
  try { execFileSync(binary, ["--workspace", project, "serve", "--stop"], { env, stdio: "ignore", timeout: 30000 }); } catch {}
  stopChatHome(binary, env);
  cloud?.close();
  if (root) await rm(root, { recursive: true, force: true, maxRetries: 10 }).catch(() => {});
});

test("remote access turned on in Yolo is held back, says why, and one press lets it go on", async () => {
  await expect(control().locator(".icon-button-dot")).toHaveCount(0);
  await control().click();
  // Turned on, but out of reach: the reason opens by itself.
  await expect(notice()).toBeVisible({ timeout: 40000 });
  await expect(notice()).toHaveAttribute("role", "dialog");
  await expect(notice()).toContainText("Sharing is paused");
  await expect(notice()).toContainText("Yolo approves every request without asking, so nobody can reach this computer");
  const auto = notice().getByRole("button", { name: "Switch to Auto", exact: true });
  await expect(auto).toBeFocused();
  await expect(control()).toHaveClass(/\bblocked\b/);
  await expect(control()).toHaveAttribute("aria-description", "Sharing is paused while approvals are on Yolo.");
  await expect(control()).toHaveAttribute("title", /Sharing is paused while approvals are on Yolo\./);
  await expect(control()).toHaveAttribute("aria-expanded", "true");
  expect(await red()).toBe(true);
  // The computer never reached Cloud, and every program can read why.
  expect(cloud.opened()).toBe(0);
  expect(rpc({ action: "remote-access" })).toMatchObject({ state: "connecting", sharingBlockedReason: "yolo" });
  expect(execFileSync(binary, ["--workspace", project, "remote", "status"], { env, encoding: "utf8" })).toMatch(/ paused .*\n\s+Sharing is paused while approvals are on Yolo/);

  for (const theme of ["dark", "light"] as const) {
    await preferences({ theme });
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await whole(".sharing-notice");
    await shoot(`yolo-sharing-notice-${theme}`);
  }
  // Escape closes the notice only: the dot stays, and a press opens it again.
  await page.keyboard.press("Escape");
  await expect(notice()).toHaveCount(0);
  await expect(control()).toBeFocused();
  expect(await red()).toBe(true);
  await control().click();
  await auto.click();
  await expect(page.locator(".toast").filter({ hasText: "Approvals are on Auto. Sharing goes on." })).toBeVisible({ timeout: 20000 });
  await expect(notice()).toHaveCount(0);
  await expect(control()).toHaveClass(/\bon\b/);
  await expect(control()).toHaveAttribute("aria-pressed", "true");
  expect(await red()).toBe(false);
  expect(await saved()).toBe("auto");
  expect(cloud.links()).toBe(1);
});

test("Yolo turned on later drops the link, and Review brings it back by itself", async () => {
  await approvals("yolo");
  await expect.poll(() => cloud.links(), { timeout: 10000 }).toBe(0);
  await expect(control()).toHaveClass(/\bblocked\b/, { timeout: 15000 });
  // Nobody asked just now, so the notice waits for a press.
  await expect(notice()).toHaveCount(0);
  await approvals("review");
  await expect.poll(() => cloud.links(), { timeout: 10000 }).toBe(1);
  await expect(control()).toHaveClass(/\bon\b/, { timeout: 15000 });
});

test("a shared chat waits too, and its dialog has the way on", async () => {
  await page.getByRole("textbox", { name: "Message" }).fill("share this");
  await page.getByRole("textbox", { name: "Message" }).press("Enter");
  await expect(page.locator(".transcript")).toContainText("Echo: share this", { timeout: 60000 });
  await page.getByRole("textbox", { name: "Message" }).fill("/remote-control");
  // Enter takes the command from the list first, then sends it.
  if (await page.locator("#slash-commands").isVisible()) await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect(dialog()).toContainText("Live in Pengby Cloud", { timeout: 40000 });
  await expect(dialog().locator(".remote-qr")).toBeVisible();
  await approvals("yolo");
  await expect(dialog()).toContainText("Sharing is paused", { timeout: 20000 });
  await expect(dialog()).toContainText("nobody can reach this chat from elsewhere");
  // A code and a link that lead nowhere for now are not offered.
  await expect(dialog().locator(".remote-qr, .remote-link")).toHaveCount(0);
  await expect.poll(() => cloud.links(), { timeout: 10000 }).toBe(0);
  await whole(".remote-dialog");
  await shoot("yolo-sharing-dialog-light");
  await dialog().getByRole("button", { name: "Switch to Review", exact: true }).click();
  await expect(dialog()).toContainText("Live in Pengby Cloud", { timeout: 30000 });
  await expect(dialog().locator(".remote-qr")).toBeVisible();
  expect(await saved()).toBe("review");
  await expect.poll(() => cloud.links(), { timeout: 10000 }).toBe(2);
  await dialog().getByRole("button", { name: "Stop sharing", exact: true }).click();
  await expect(dialog()).toContainText("Share it to get a link", { timeout: 30000 });
  await page.keyboard.press("Escape");
  await expect(dialog()).toHaveCount(0);
});

test("the notice reads well in French and Arabic, and in a narrow window", async () => {
  // The control still catches up with the Review picked just before: its late
  // answer would close the notice again.
  await expect(control()).toHaveClass(/\bon\b/, { timeout: 40000 });
  await approvals("yolo");
  await expect(control()).toHaveClass(/\bblocked\b/, { timeout: 20000 });
  for (const language of ["fr", "ar"]) {
    await preferences({ language, theme: "light" });
    await expect(page.locator("html")).toHaveAttribute("lang", language);
    const rtl = language === "ar";
    await expect(page.locator("html")).toHaveAttribute("dir", rtl ? "rtl" : "ltr");
    await control().click();
    await expect(notice()).toContainText(rtl ? "المشاركة متوقفة مؤقتًا" : "Le partage est en pause");
    expect(await notice().evaluate((element) => getComputedStyle(element).direction)).toBe(rtl ? "rtl" : "ltr");
    await whole(".sharing-notice");
    await shoot(rtl ? "yolo-sharing-notice-ar-rtl" : "yolo-sharing-notice-fr");
    if (rtl) {
      // The dot leads the title from the right.
      const [dot, title] = await Promise.all([notice().locator(".remote-dot").boundingBox(), notice().locator(".sharing-paused-title").boundingBox()]);
      expect(dot!.x).toBeGreaterThan(title!.x + title!.width / 2);
    }
    await page.keyboard.press("Escape");
  }
  // The narrowest a window gets: 900 pixels, zoomed to twice the size.
  await page.setViewportSize({ width: 450, height: 400 });
  for (const language of ["ar", "fr"]) {
    await preferences({ language });
    await expect(page.locator("html")).toHaveAttribute("lang", language);
    await control().click();
    await expect(notice()).toBeVisible();
    expect(await page.evaluate(() => innerWidth)).toBe(450);
    await whole(".sharing-notice");
    await shoot(`yolo-sharing-notice-${language}-narrow`);
    await page.keyboard.press("Escape");
  }
  await page.setViewportSize({ width: 1280, height: 820 });
  // Turning access off is one press away as well, and clears the dot.
  await preferences({ language: "en" });
  await control().click();
  await notice().getByRole("button", { name: "Turn off remote access", exact: true }).click();
  await expect(page.locator(".toast").filter({ hasText: "Remote access is off" })).toBeVisible({ timeout: 20000 });
  await expect(control().locator(".icon-button-dot")).toHaveCount(0);
  expect(await saved()).toBe("yolo");
});
