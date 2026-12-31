import { test, expect, _electron as electron, type ElectronApplication, type Page, type Locator } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { mkdtemp, mkdir, writeFile, readFile, realpath, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { stopChatHome } from "./fixtures/chat-home";

// MCP servers in Desktop: a server that failed says why under its name (a remote one whose url names an unset
// variable in one sentence that leaves the url out), one that left out a tool that is not valid MCP says so
// quietly, the model's resource tools read in
// plain words, a server's interactive apps turn off from its page's options or its row in Settings (and back
// on with Undo) unless the server comes from a plugin, a server slow to start reads connecting and then
// connected in open Settings, a server's settings are changed in a form that keeps what it does not touch, a
// settings file that no longer parses is named in a quiet notice until it does, and a secret-looking value is kept in the keychain with
// a click, never replacing another entry and taken out again when the server cannot be added. The keychain is
// a test file (HAARNESS_TEST_KEYCHAIN_FILE, which only debug builds read), so the system's is never touched:
// with a release build (CI's), the tests that store a secret are skipped.
test.describe.configure({ mode: "serial" });

let app: ElectronApplication, page: Page, client: Pengby;
let temporary: string, workspace: string, binary: string, env: Record<string, string>, keychain: string;
let thread = "";
let testKeychain = false;
const errors: string[] = [];
const fixtures = resolve("../../crates/haarness-mcp/tests/fixtures");
const shots = process.env.HAARNESS_SCREENSHOTS;
const tracker = () => ({
  command: "python3",
  args: [join(fixtures, "names.py"), "--label", "tracker"],
  env: { LABEL: "tracker", TOOLS: JSON.stringify(["search"]), API_TOKEN: "e2e-saved-secret" },
  cwd: "tools",
  timeout: 90,
  "x-team-note": "keep me",
});
const settingsFile = () => join(workspace, ".haarness/haarness.json");

test.beforeAll(async () => {
  test.setTimeout(240000);
  temporary = await realpath(await mkdtemp(join(process.env.HAARNESS_E2E_DIR ?? tmpdir(), "haarness-mcp-servers-")));
  workspace = join(temporary, "workspace");
  keychain = join(temporary, "keychain.json");
  await mkdir(join(workspace, ".haarness"), { recursive: true });
  const server = (fixture: string, extra: Record<string, unknown> = {}) => ({
    command: "python3",
    args: [join(fixtures, fixture)],
    ...extra,
  });
  await mkdir(join(workspace, "tools"), { recursive: true });
  // A project plugin's server: Pengby does not edit its settings.
  await mkdir(join(workspace, ".haarness/plugins/kit/.claude-plugin"), { recursive: true });
  await writeFile(
    join(workspace, ".haarness/plugins/kit/.claude-plugin/plugin.json"),
    JSON.stringify({ name: "kit", description: "Plugin fixture", mcpServers: { weather: server("app.py") } }),
  );
  await writeFile(
    settingsFile(),
    JSON.stringify(
      {
        model: "echo/echo-1",
        mcp: {
          app: server("app.py"),
          docs: server("resources.py"),
          // Floods its handshake: stopped at once, and says why.
          flood: server("flood.py", { env: { FLOOD_INIT: "1" } }),
          // Its host is a variable that is not set: the url is read once, when the server starts.
          badurl: { type: "http", url: "https://${HAARNESS_E2E_UNSET_HOST}/mcp?api_key=e2e-url-secret" },
          // Lists a tool without an inputSchema beside a good one.
          shelf: server("names.py", {
            env: { LABEL: "shelf", TOOLS: JSON.stringify(["first"]), LISTED: JSON.stringify([{ name: "broken" }]) },
          }),
          // Has settings the form shows, hides and does not know.
          tracker: tracker(),
        },
      },
      null,
      2,
    ),
  );
  binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
  env = {
    ...(process.env as Record<string, string>),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(temporary, "home"),
    HAARNESS_DATA_DIR: join(temporary, "data"),
    HAARNESS_DESKTOP_DATA: join(temporary, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
    HAARNESS_TEST_KEYCHAIN_FILE: keychain,
  };
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  testKeychain =
    JSON.parse(
      execFileSync(binary, ["telemetry", "preview"], {
        env: { ...env, HAARNESS_DATA_DIR: join(temporary, "build-probe") },
        encoding: "utf8",
      }),
    ).client.build === "debug";
  app = await electron.launch({ args: ["."], env, timeout: 60000 });
  page = await app.firstWindow();
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1400, height: 950 });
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
  await expect
    .poll(async () => Object.fromEntries((await client.mcpServers()).map((server) => [server.name, server.status])), { timeout: 30000 })
    .toEqual({
      app: "connected",
      badurl: "failed",
      docs: "connected",
      flood: "failed",
      shelf: "connected",
      tracker: "connected",
      weather: "connected",
    });
  thread = (await client.createThread({ title: "MCP servers", provider: "echo", model: "echo-1" })).id;
  await page.locator(".sessions").getByRole("button", { name: "MCP servers", exact: true }).click();
});

test.afterAll(async () => {
  client?.close();
  await app?.close();
  if (workspace)
    try {
      execFileSync(binary, ["--workspace", workspace, "--trust-project", "serve", "--stop"], {
        env,
        stdio: "ignore",
        timeout: 30_000,
      });
    } catch {}
  stopChatHome(binary, env);
  if (temporary) await rm(temporary, { recursive: true, force: true }).catch(() => {});
});

const settings = () => page.getByRole("dialog", { name: "Settings", exact: true });
async function settled() {
  await expect.poll(async () => (await client.activeTurns()).length, { timeout: 30000 }).toBe(0);
}
async function tool(text: string) {
  await settled();
  const turn = await client.startTurn(thread, { requestId: crypto.randomUUID(), text: `!tool ${text}` });
  await client.waitTurn(turn.id);
}
/** Light and dark pictures of `target` (or of the window around several), kept for the report when HAARNESS_SCREENSHOTS names a folder. */
async function pictures(target: Locator | Locator[], name: string) {
  for (const theme of ["light", "dark"] as const) {
    await page.evaluate((theme) => window.haarness.preferences({ theme }), theme);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    if (!shots) continue;
    const path = join(shots, `${name}-${theme}.png`);
    if (!Array.isArray(target)) {
      await target.screenshot({ path });
      continue;
    }
    const boxes = (await Promise.all(target.map((item) => item.boundingBox()))).filter((box) => !!box);
    const x = Math.min(...boxes.map((box) => box.x)) - 8;
    const y = Math.min(...boxes.map((box) => box.y)) - 8;
    const right = Math.max(...boxes.map((box) => box.x + box.width)) + 8;
    const bottom = Math.max(...boxes.map((box) => box.y + box.height)) + 8;
    await page.screenshot({ path, clip: { x, y, width: right - x, height: bottom - y } });
  }
  await page.evaluate(() => window.haarness.preferences({ theme: "light" }));
}
async function openMcpSettings() {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settings().getByRole("button", { name: "MCP servers", exact: true }).click();
}
async function closeSettings() {
  await page.keyboard.press("Escape");
  await expect(settings()).toHaveCount(0);
}
const block = (name: string) => settings().locator(".setting-block").filter({ has: page.locator(`[data-setting="mcp:${name}"]`) });

test("a server stopped for an oversized reply says why under its name", async () => {
  await openMcpSettings();
  const flood = block("flood");
  await expect(flood.locator(".mcp-server-detail")).toHaveText(
    "Its reply was larger than 64 MB, so Pengby stopped it. Reconnect it to use it again.",
  );
  // A server that connected shows no line of its own.
  await expect(block("docs").locator(".mcp-server-detail")).toHaveCount(0);
  await pictures(flood, "mcp-failed-detail");
  await closeSettings();
});

test("a remote server whose url cannot be asked says so in one sentence, without the url", async () => {
  await openMcpSettings();
  const bad = block("badurl");
  await expect(bad.locator(".mcp-server-detail")).toHaveText(
    "Its URL names an environment variable that is not set: HAARNESS_E2E_UNSET_HOST.",
  );
  await expect(bad).not.toContainText("e2e-url-secret");
  await pictures(bad, "mcp-bad-url-detail");
  await closeSettings();
});

test("a working server that left a tool out says so quietly under its name", async () => {
  await openMcpSettings();
  const shelf = block("shelf");
  const note = shelf.locator(".mcp-server-detail.quiet");
  await expect(note).toHaveText('Left out as not valid MCP tools: "broken"');
  // In the theme's quiet text colour, where a failure's reason reads in the text colour.
  const colour = (token: string) =>
    page.evaluate((token) => {
      const probe = document.createElement("span");
      probe.style.color = `var(${token})`;
      document.body.append(probe);
      const color = getComputedStyle(probe).color;
      probe.remove();
      return color;
    }, token);
  const [muted, text] = [await colour("--muted"), await colour("--text")];
  expect(muted).not.toBe(text);
  await expect(note).toHaveCSS("color", muted);
  await expect(block("badurl").locator(".mcp-server-detail")).toHaveCSS("color", text);
  await pictures(shelf, "mcp-left-out-tools");
  await closeSettings();
});

test("the model's resource tools read as what they did", async () => {
  await tool('mcp_resource_list {"server":"docs"}');
  await tool('mcp_resource_read {"server":"docs","uri":"docs://setup"}');
  const rows = page.locator(".message.step > .tool-call > summary");
  await expect(rows.nth(-2)).toHaveText(/^Listed MCP resources\s*docs$/);
  await expect(rows.last()).toHaveText(/^Read an MCP resource\s*docs:\/\/setup$/);
  await rows.last().click();
  await expect(page.locator(".tool-call[open] .tool-output").last()).toContainText("# Setup");
  await pictures(page.locator(".message.step").last(), "mcp-resource-rows");
  await rows.last().click();
});

test("a server's interactive apps turn off from its page, with Undo, and from its row in Settings", async () => {
  await tool('mcp__app__show_weather {"city":"Porto"}');
  const view = page.locator(".mcp-app").last();
  await expect(view).toHaveAttribute("data-state", "ready", { timeout: 30000 });
  // The options button stays out of the page's way until it is pointed at.
  const options = view.getByRole("button", { name: "Show the weather app options", exact: true });
  const corner = view.locator(".mcp-app-menu");
  await page.mouse.move(5, 300);
  await expect(corner).toHaveCSS("opacity", "0");
  // Pointing at the page itself shows them, though the window cannot see past its frame.
  await view.locator("iframe").hover();
  await expect(corner).toHaveCSS("opacity", "1");
  await options.click();
  await pictures([view, page.getByRole("menu")], "mcp-app-options");
  await page.getByRole("menuitem", { name: "Turn off interactive apps for app", exact: true }).click();
  // The page turns to text at once, and says so where it was.
  const notice = page.locator(".mcp-app-off");
  await expect(notice).toContainText("Interactive apps are off for app. Its tools show as text.");
  await expect(page.locator(".mcp-app[data-mcp-app]")).toHaveCount(0);
  await expect.poll(async () => JSON.parse(await readFile(settingsFile(), "utf8")).mcp.app.apps).toBe(false);
  await pictures(page.locator(".message.step").last(), "mcp-app-turned-off");
  await expect.poll(async () => (await client.mcpServers()).find((server) => server.name === "app")?.apps, { timeout: 30000 }).toBe(false);
  // Undo puts it back, and drops the setting rather than writing the default.
  await notice.getByRole("button", { name: "Undo", exact: true }).click();
  await expect(page.locator(".mcp-app[data-mcp-app]").last()).toHaveAttribute("data-state", "ready", { timeout: 30000 });
  await expect(notice).toHaveCount(0);
  await expect.poll(async () => "apps" in JSON.parse(await readFile(settingsFile(), "utf8")).mcp.app).toBe(false);
  await expect.poll(async () => (await client.mcpServers()).find((server) => server.name === "app")?.appTools, { timeout: 30000 }).toBe(1);

  // In Settings the switch belongs to the server that has pages; the others show none.
  await openMcpSettings();
  const toggle = block("app").getByRole("switch", { name: "Interactive apps for app", exact: true });
  await expect(toggle).toBeChecked();
  await expect(block("docs").getByRole("switch", { name: /^Interactive apps/ })).toHaveCount(0);
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  await expect.poll(async () => JSON.parse(await readFile(settingsFile(), "utf8")).mcp.app.apps).toBe(false);
  await pictures(block("app"), "mcp-apps-switch-off");
  await closeSettings();
  // Every page of that server shows as the plain tool, the older one too.
  await expect(page.locator(".mcp-app[data-mcp-app]")).toHaveCount(0);
  await openMcpSettings();
  await block("app").getByRole("switch", { name: "Interactive apps for app", exact: true }).click();
  await expect.poll(async () => "apps" in JSON.parse(await readFile(settingsFile(), "utf8")).mcp.app).toBe(false);
  await pictures(block("app"), "mcp-apps-switch-on");
  await closeSettings();
  await expect(page.locator(".mcp-app[data-mcp-app]").last()).toHaveAttribute("data-state", "ready", { timeout: 30000 });
});

test("a plugin's server shows its apps state but neither its switch nor its page turns them off", async () => {
  await openMcpSettings();
  const toggle = block("weather").getByRole("switch", { name: "Interactive apps for weather", exact: true });
  await expect(toggle).toBeChecked();
  await expect(toggle).toBeDisabled();
  await expect(block("weather").locator(".mcp-apps-switch")).toHaveAttribute("title", "Set outside your settings");
  await pictures(block("weather"), "mcp-apps-switch-read-only");
  await closeSettings();
  await tool('mcp__weather__show_weather {"city":"Faro"}');
  const view = page.locator(".mcp-app[data-mcp-app]").last();
  await expect(view).toHaveAttribute("data-state", "ready", { timeout: 30000 });
  await view.locator("iframe").hover();
  await expect(view.locator(".mcp-app-menu")).toHaveCount(0);
  // The app server's own page still offers it.
  await expect(page.locator(".mcp-app[data-mcp-app]").first().locator(".mcp-app-menu")).toHaveCount(1);
});

test("a server slow to start reads connecting in Settings, then connected, while Settings stays open", async () => {
  await openMcpSettings();
  const written = JSON.parse(await readFile(settingsFile(), "utf8"));
  written.mcp.slow = { command: "python3", args: [join(fixtures, "recovery.py")], env: { INIT_DELAY: "5" } };
  await writeFile(settingsFile(), JSON.stringify(written, null, 2));
  // The configuration applies before the server has started, and its row says so.
  const badge = block("slow").locator(".badge");
  await expect(badge).toHaveText("connecting", { timeout: 30000 });
  await pictures(block("slow"), "mcp-server-connecting");
  await expect(badge).toHaveText("connected", { timeout: 30000 });
  await pictures(block("slow"), "mcp-server-connected");
  await closeSettings();
});

test("a server's settings are changed in a form that leaves the others as they are", async () => {
  await openMcpSettings();
  // A plugin's server is changed in its plugin.
  await expect(block("tracker").getByRole("button", { name: "Edit tracker", exact: true })).toBeVisible();
  await expect(block("weather").getByRole("button", { name: "Edit weather", exact: true })).toHaveCount(0);
  await pictures(block("tracker"), "mcp-edit-row");
  await block("tracker").getByRole("button", { name: "Edit tracker", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Edit tracker", exact: true });
  await expect(form.getByRole("textbox", { name: "Executable", exact: true })).toHaveValue("python3");
  await expect(form.getByRole("textbox", { name: "Argument 2", exact: true })).toHaveValue("--label");
  await expect(form.getByRole("textbox", { name: "Argument 2 value", exact: true })).toHaveValue("tracker");
  await expect(form.getByRole("textbox", { name: "Folder it runs in" })).toHaveValue("tools");
  // The general limit of 90 s governs the start until one of its own is set.
  await expect(form.getByRole("textbox", { name: "Start limit in seconds" })).toHaveAttribute("placeholder", "90");
  // A saved value is not shown, only that there is one.
  const token = form.getByLabel("environment variable 1 value", { exact: true });
  await expect(form.getByRole("textbox", { name: "Variable name 1", exact: true })).toHaveValue("API_TOKEN");
  await expect(token).toHaveValue("");
  await expect(token).toHaveAttribute("placeholder", "Saved, not shown");
  await expect(form).not.toContainText("e2e-saved-secret");
  // Nothing changed: nothing is written.
  const before = await readFile(settingsFile(), "utf8");
  await form.getByRole("button", { name: "Save changes", exact: true }).click();
  await expect(form).toHaveCount(0);
  expect(await readFile(settingsFile(), "utf8")).toBe(before);
  await block("tracker").getByRole("button", { name: "Edit tracker", exact: true }).click();
  await form.getByRole("textbox", { name: "Tool call limit in seconds" }).fill("600");
  // The buttons stay in reach in a window too short for the whole form.
  await page.setViewportSize({ width: 1400, height: 640 });
  await expect(form.getByRole("button", { name: "Save changes", exact: true })).toBeInViewport({ ratio: 1 });
  await page.setViewportSize({ width: 1400, height: 1100 });
  await pictures(form, "mcp-edit");
  await page.setViewportSize({ width: 1400, height: 950 });
  await form.getByRole("button", { name: "Save changes", exact: true }).click();
  await expect(form).toHaveCount(0);
  expect(JSON.parse(await readFile(settingsFile(), "utf8")).mcp.tracker).toEqual({
    ...tracker(),
    executionTimeoutMs: 600_000,
  });
  await expect(block("tracker").locator(".badge")).toHaveText("connected", { timeout: 30000 });
  await closeSettings();
});

test("a settings file that stops parsing is named in a quiet notice until it reads again", async () => {
  const working = await readFile(settingsFile(), "utf8");
  const notice = page.locator(".config-notice");
  await expect(notice).toHaveCount(0);
  await writeFile(settingsFile(), working.replace('"model":', '"model"'));
  await expect(notice).toBeVisible({ timeout: 30000 });
  await expect(notice.locator("strong")).toHaveText("haarness.json cannot be read");
  await expect(notice.locator(".config-notice-path")).toContainText(".haarness");
  await expect(notice.locator(".config-notice-reason")).toContainText("line 2");
  await expect(notice).not.toContainText("e2e-saved-secret");
  // A window that opens meanwhile learns it from the server's info.
  expect((await client.info()).configErrors?.map((error) => error.path)).toEqual([settingsFile()]);
  await pictures(page.locator(".application"), "config-error");
  await pictures(notice, "config-error-notice");
  // Nothing waits for it: the message box takes the keyboard, and the settings from before stay in use.
  await expect(page.locator(".composer-area [contenteditable='true'], .composer-area textarea").first()).toBeEnabled();
  expect((await client.mcpServers()).find((server) => server.name === "tracker")?.status).toBe("connected");
  await app.evaluate(({ shell }) => {
    shell.showItemInFolder = (path) => {
      (globalThis as { revealed?: string }).revealed = path;
    };
  });
  await notice.getByRole("button", { name: /Reveal in Finder|Show in Explorer|Show in file manager/ }).click();
  await expect.poll(() => app.evaluate(() => (globalThis as { revealed?: string }).revealed)).toBe(settingsFile());
  // Settings covers the window, so the notice comes along.
  await notice.getByRole("button", { name: "Open settings", exact: true }).click();
  await expect(settings().locator(".config-notice")).toBeVisible();
  await settings().getByRole("button", { name: "Dismiss", exact: true }).click();
  await expect(notice).toHaveCount(0);
  await closeSettings();
  await expect(notice).toHaveCount(0);
  // Another mistake is news; the file put right ends it by itself, though nothing changed from before.
  await writeFile(settingsFile(), working.replace(/\}\s*$/, ""));
  await expect(notice).toBeVisible({ timeout: 30000 });
  await writeFile(settingsFile(), working);
  await expect(notice).toHaveCount(0, { timeout: 30000 });
  expect((await client.info()).configErrors ?? []).toEqual([]);
});

test("a server that cannot be added takes the secrets it stored out again", async () => {
  test.skip(!testKeychain, "only a debug build keeps secrets in the test keychain file");
  await writeFile(keychain, JSON.stringify({ kept: "unrelated" }));
  await openMcpSettings();
  await settings().getByRole("button", { name: "Add MCP server", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Add MCP server", exact: true });
  // `app` is already a server of this project.
  await form.getByRole("textbox", { name: "Name", exact: true }).fill("app");
  await form.getByRole("textbox", { name: "Executable", exact: true }).fill("python3");
  const scope = form.getByRole("combobox", { name: "Available in" });
  await scope.click();
  await form.getByRole("option", { name: "This project", exact: true }).click();
  await form.getByRole("button", { name: "Add environment variable", exact: true }).click();
  await form.getByRole("textbox", { name: "Variable name 1", exact: true }).fill("API_KEY");
  await form.getByLabel("environment variable 1 value", { exact: true }).fill("never-kept");
  await form.getByRole("button", { name: /^Store in (Keychain|Credential Manager|keyring): API_KEY$/ }).click();
  await form.getByRole("button", { name: "Add server", exact: true }).click();
  await expect(form.getByRole("alert")).toContainText("already exists");
  expect(JSON.parse(await readFile(keychain, "utf8"))).toEqual({ kept: "unrelated" });
  await form.getByRole("button", { name: "Cancel", exact: true }).click();
  await closeSettings();
});

test("a secret-looking value is kept in the keychain and the settings name it", async () => {
  test.skip(!testKeychain, "only a debug build keeps secrets in the test keychain file");
  // Another server's entry by the same name stays as it is.
  await writeFile(keychain, JSON.stringify({ "keyed-GITHUB_TOKEN": "another-server" }));
  const secret = 'ghp_desk"top\\e2e-secret';
  await openMcpSettings();
  await settings().getByRole("button", { name: "Add MCP server", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Add MCP server", exact: true });
  await form.getByRole("textbox", { name: "Name", exact: true }).fill("keyed");
  await form.getByRole("textbox", { name: "Executable", exact: true }).fill("python3");
  await form.getByRole("button", { name: "Add argument", exact: true }).click();
  await form.getByRole("textbox", { name: "Argument 1", exact: true }).fill(join(fixtures, "env.py"));
  const scope = form.getByRole("combobox", { name: "Available in" });
  await scope.click();
  await form.getByRole("option", { name: "This project", exact: true }).click();
  await form.getByRole("button", { name: "Add environment variable", exact: true }).click();
  await form.getByRole("textbox", { name: "Variable name 1", exact: true }).fill("LOG_LEVEL");
  await form.getByLabel("environment variable 1 value", { exact: true }).fill("debug");
  // Nothing to keep yet: the toggle's place stays empty, so the fields never move.
  const keep = form.getByRole("button", { name: /^Store in (Keychain|Credential Manager|keyring): GITHUB_TOKEN$/ });
  await expect(form.locator("[data-mcp-pair] .mcp-keep")).toHaveCount(0);
  await form.getByRole("button", { name: "Add environment variable", exact: true }).click();
  await form.getByRole("textbox", { name: "Variable name 2", exact: true }).fill("GITHUB_TOKEN");
  await form.getByLabel("environment variable 2 value", { exact: true }).fill(secret);
  await expect(keep).toHaveAttribute("aria-pressed", "false");
  await keep.click();
  await expect(keep).toHaveAttribute("aria-pressed", "true");
  await pictures(form, "mcp-keychain-toggle");
  await form.getByRole("button", { name: "Add server", exact: true }).click();
  await expect(form).toHaveCount(0);
  expect(JSON.parse(await readFile(keychain, "utf8"))).toEqual({
    "keyed-GITHUB_TOKEN": "another-server",
    "keyed-GITHUB_TOKEN-2": secret,
  });
  const written = JSON.parse(await readFile(settingsFile(), "utf8")).mcp.keyed;
  expect(written.env ?? written.environment).toEqual({ LOG_LEVEL: "debug", GITHUB_TOKEN: "${keychain:keyed-GITHUB_TOKEN-2}" });
  expect(await readFile(settingsFile(), "utf8")).not.toContain("ghp_desk");
  await expect
    .poll(async () => (await client.mcpServers()).find((server) => server.name === "keyed")?.status, { timeout: 30000 })
    .toBe("connected");
  const output = await client.callMcpTool("keyed", "env", { name: "GITHUB_TOKEN" });
  expect(output.text).toBe(secret);
  await closeSettings();
  expect(errors).toEqual([]);
});
