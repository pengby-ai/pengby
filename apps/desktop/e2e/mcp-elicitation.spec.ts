import { test, expect, _electron as electron, type ElectronApplication, type Locator, type Page } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { mkdtemp, mkdir, readdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";

// What an MCP server asks the person for while its tool runs, in a real Desktop against a real server and a
// local stdio MCP server that asks: a form filled in by hand and by keyboard, a page opened in the browser, and
// what becomes of each when it is declined, put away, left half filled or given up by its server. What is typed
// reaches the MCP server alone: no event, no log and no other window has it.
test.describe.configure({ mode: "serial" });

let app: ElectronApplication, page: Page, client: Pengby;
let root: string, workspace: string, calls: string, thread: string;
let env: Record<string, string>;
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const fixture = resolve("../../crates/haarness-mcp/tests/fixtures/asks.py");
const shots = process.env.HAARNESS_SCREENSHOTS;
const SECRET = "tulip-Harbor-49";
const errors: string[] = [];
/** Every event the server sent while the tests ran, as any client gets them. */
const heard: string[] = [];
const listening = new AbortController();

test.beforeAll(async () => {
  test.setTimeout(240000);
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-elicitation-ui-")));
  workspace = join(root, "project");
  calls = join(root, "calls.log");
  await mkdir(join(workspace, ".haarness"), { recursive: true });
  await writeFile(calls, "");
  await writeFile(
    join(workspace, ".haarness/config.toml"),
    '[defaults]\nprovider="echo"\nmodel="echo-1"\napproval_mode="review"\n[permissions]\nbash="ask"\n"mcp__*"="allow"\n',
  );
  await writeFile(
    join(workspace, ".haarness/haarness.json"),
    JSON.stringify({ mcp: { launchpad: { command: "python3", args: [fixture], env: { CALL_LOG: calls } } } }),
  );
  env = isolatedEnv();
  Object.assign(env, {
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "home"),
    HAARNESS_DATA_DIR: join(root, "data"),
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
    RUST_LOG: "debug",
  });
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  app = await electron.launch({ args: ["."], env, timeout: 60000 });
  page = await app.firstWindow();
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1280, height: 860 });
  await app.evaluate(({ dialog, shell }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
    const opened = ((globalThis as any).opened = [] as string[]);
    shell.openExternal = async (url: string) => {
      if (url.includes("no-browser")) throw new Error("No application is set to open this link");
      opened.push(url);
    };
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
  void (async () => {
    for await (const event of client.events({ signal: listening.signal })) heard.push(JSON.stringify(event));
  })().catch(() => {});
  await expect.poll(async () => (await client.mcpServers()).map((server) => server.status), { timeout: 30000 }).toEqual(["connected"]);
  thread = (await client.createThread({ title: "Ship the staging build", provider: "echo", model: "echo-1" })).id;
  await client.createThread({ title: "Another chat", provider: "echo", model: "echo-1" });
  await client.createThread({ title: "Link the release account", provider: "echo", model: "echo-1" });
  await chat("Ship the staging build");
});

test.afterAll(async () => {
  listening.abort();
  client?.close();
  await app?.close();
  try {
    execFileSync(binary, ["--workspace", workspace, "--trust-project", "serve", "--stop"], { env, stdio: "ignore", timeout: 30000 });
  } catch {}
  stopChatHome(binary, env);
  if (root) await rm(root, { recursive: true, force: true }).catch(() => {});
});

const card = () => page.getByRole("form", { name: "launchpad needs your input" });
const button = (name: string) => card().getByRole("button", { name, exact: true });
const composer = () => page.locator("[data-composer-input]");
const chat = (title: string) => page.locator(".sessions").getByRole("button", { name: title, exact: true }).click();
async function settled() {
  await expect.poll(async () => (await client.activeTurns()).length, { timeout: 30000 }).toBe(0);
}
/** Has the agent call one of the MCP server's tools, and waits for what it asks. */
async function ask(tool: string, args: Record<string, unknown> = {}) {
  await settled();
  await writeFile(calls, "");
  await client.startTurn(thread, { requestId: crypto.randomUUID(), text: `!tool mcp__launchpad__${tool} ${JSON.stringify(args)}` });
  await expect(card()).toBeVisible();
}
/** What the MCP server was answered. */
async function answer(): Promise<any> {
  const line = async () => (await readFile(calls, "utf8")).split("\n").find((line) => line.startsWith("answer "));
  await expect.poll(line).toBeTruthy();
  return JSON.parse((await line())!.slice("answer ".length));
}
async function select(control: Locator, name: string) {
  await control.click();
  await page.getByRole("option", { name, exact: true }).click();
}
/** Light and dark pictures of the window, kept when HAARNESS_SCREENSHOTS names a folder. */
async function pictures(name: string) {
  for (const theme of ["dark", "light"] as const) {
    await page.evaluate((theme) => window.haarness.preferences({ theme }), theme);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    // Colours ease in.
    await page.waitForTimeout(300);
    if (shots) await page.screenshot({ path: join(shots, `${name}-${theme}.png`) });
  }
}

test("a form is filled in above the message box and sent to its server alone", async () => {
  await ask("deploy");
  // The chat, its message box and what is typed there stay as they were.
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect(composer()).toBeEditable();
  await expect(card()).toContainText("The staging build is ready. Where should it go?");
  await expect(card().getByLabel("Replicas")).toHaveValue("2");
  await expect(card().getByRole("checkbox", { name: /Open a preview link/ })).toBeChecked();
  await expect(card().locator(".elicitation-required")).toHaveCount(4);

  // Nothing is sent while something is missing: the first such field has the keyboard.
  await button("Submit").click();
  const project = card().getByRole("textbox", { name: "Project name" });
  await expect(project).toBeFocused();
  await expect(card().getByText("Fill this in", { exact: true })).toHaveCount(3);
  await expect(card().getByRole("group", { name: "Tell the team on" })).toHaveAccessibleDescription("Pick at least 1");
  expect(await readFile(calls, "utf8")).not.toContain("answer");

  // A field says what is wrong once it is left, and stops saying so as it is changed.
  await project.fill("a");
  await page.keyboard.press("Tab");
  await expect(project).toHaveAccessibleDescription("Write at least 2 characters");
  await project.press("ArrowDown");
  await project.pressSequentially("tlas", { delay: 0 });
  await expect(project).toHaveValue("atlas");
  await expect(project).not.toHaveAttribute("aria-invalid", "true");
  await select(card().getByRole("combobox", { name: /Region/ }), "Europe (Dublin)");
  const replicas = card().getByLabel("Replicas");
  await replicas.fill("40");
  await replicas.press("Tab");
  await expect(replicas).toHaveAccessibleDescription("Enter 20 or less");
  await replicas.fill("3");

  // The token is hidden until the person looks.
  const token = card().locator("input[data-field='3']");
  await expect(token).toHaveAttribute("type", "password");
  await token.fill(SECRET);
  await button("Show password").click();
  await expect(token).toHaveAttribute("type", "text");
  await button("Hide password").click();
  await expect(token).toHaveAttribute("type", "password");
  await card().getByRole("checkbox", { name: "chat", exact: true }).check();
  await card().getByRole("checkbox", { name: "email", exact: true }).check();
  await expect(card().locator(".elicitation-problem")).toHaveCount(0);
  await token.blur();
  await pictures("elicit-form");

  await project.focus();
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(card()).toHaveCount(0);
  expect(await answer()).toEqual({
    action: "accept",
    content: { project: "atlas", region: "eu-west", replicas: 3, token: SECRET, alerts: ["email", "chat"], preview: true },
  });
  // The keyboard is back where messages are written.
  await expect(composer()).toBeFocused();
  await settled();
});

test("nothing that was filled in is in an event, a listing, a log or the chat", async () => {
  await expect.poll(() => heard.some((event) => event.includes("elicitation.resolved"))).toBe(true);
  const resolved = JSON.parse(heard.find((event) => event.includes("elicitation.resolved"))!);
  expect(Object.keys(resolved.payload).sort()).toEqual(["action", "id", "threadId"]);
  expect(heard.join("\n")).not.toContain(SECRET);
  expect(JSON.stringify(await client.listItems(thread))).not.toContain(SECRET);
  expect(await client.listElicitations()).toEqual([]);
  expect(await page.locator("body").innerText()).not.toContain(SECRET);
  const holding: string[] = [];
  let read = 0;
  for (const folder of ["data", "desktop", "home"]) {
    const entries = await readdir(join(root, folder), { recursive: true, withFileTypes: true }).catch(() => []);
    for (const entry of entries) {
      if (!entry.isFile()) continue;
      const path = join(entry.parentPath, entry.name);
      const bytes = await readFile(path).catch(() => undefined);
      if (!bytes) continue;
      read += 1;
      if (bytes.includes(SECRET)) holding.push(path);
    }
  }
  expect(read).toBeGreaterThan(5);
  expect(holding).toEqual([]);
});

test("half a form is kept in another chat, and Escape asks before it is dropped", async () => {
  await composer().fill("");
  await ask("deploy");
  const project = () => card().getByRole("textbox", { name: "Project name" });
  // The message box keeps the keyboard it had.
  await project().click();
  await project().fill("half writ");
  // Enter goes on to the next field rather than sending the form.
  await page.keyboard.press("Enter");
  await expect(card()).toBeVisible();
  await expect(card().getByRole("combobox", { name: "Region" })).toBeFocused();
  await chat("Another chat");
  await expect(card()).toHaveCount(0);
  const row = page.locator(".sessions").getByRole("button", { name: "Ship the staging build", exact: true });
  await expect(page.locator(".sessions").getByText("Needs an answer")).toBeVisible();
  await row.click();
  await expect(project()).toHaveValue("half writ");

  await project().focus();
  await page.keyboard.press("Escape");
  await expect(card().getByRole("status")).toHaveText("Press Esc again to cancel. What you filled in will be lost.");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.type("!");
  await expect(card().getByRole("status")).toHaveText("");
  await expect(project()).toHaveValue("half writ!");
  await page.keyboard.press("Escape");
  await expect(card()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(card()).toHaveCount(0);
  expect(await answer()).toEqual({ action: "cancel" });
});

test("a form declined tells its server so", async () => {
  await ask("unlock");
  await button("Decline").click();
  await expect(card()).toHaveCount(0);
  expect(await answer()).toEqual({ action: "decline" });
});

test("a form its server gives up on goes away, and what is typed next lands nowhere", async () => {
  await ask("gives_up", { after: 2 });
  const guest = card().getByRole("textbox", { name: "Guest" });
  await guest.click();
  await page.keyboard.type("Ad");
  await expect(card()).toHaveCount(0);
  await expect(page.getByText("launchpad no longer needs your input")).toBeVisible();
  await page.keyboard.type("a Lovelace");
  await expect(composer()).toHaveValue("");
  await settled();
});

test("an approval waits behind a form being typed in, and takes its place once the form is left", async () => {
  await settled();
  await writeFile(calls, "");
  const start = (text: string) => client.startTurn(thread, { requestId: crypto.randomUUID(), text });
  // A background agent's MCP call asks, so the chat itself can go on.
  await start(
    `!tool task ${JSON.stringify({
      description: "Book the rooms",
      agent: "general",
      background: true,
      prompt: "!tool mcp__launchpad__book {}",
    })}`,
  );
  // The card names the agent it is for, as an approval does.
  await expect(card().locator(".prompt-agent")).toBeVisible();
  await expect.poll(() => client.activeTurn(thread)).toBeNull();
  const guest = card().getByRole("textbox", { name: "Guest" });
  await guest.click();
  await page.keyboard.type("Ada ");
  await start('!tool bash {"command":"echo together"}');
  await expect.poll(async () => (await client.listPermissions()).length).toBe(1);
  await expect(card().getByText("1 of 2", { exact: true })).toBeVisible();
  await page.keyboard.type("Lovelace");
  await expect(guest).toHaveValue("Ada Lovelace");
  // Left for the message box, the form makes way for what blocks the chat.
  await composer().click();
  await expect(card()).toHaveCount(0);
  await expect(page.locator(".prompt-dock")).toContainText("echo together");
  await client.replyPermission((await client.listPermissions())[0]!.permissionId, { decision: "once" });
  await expect(guest).toHaveValue("Ada Lovelace");
  await expect(composer()).toHaveValue("");
  await button("Decline").click();
  expect(await answer()).toEqual({ action: "decline" });
  await settled();
});

test("a small window in a right-to-left language keeps the answers in reach", async () => {
  await page.evaluate(() => window.haarness.preferences({ language: "ar", theme: "dark" }));
  await page.setViewportSize({ width: 760, height: 600 });
  await settled();
  await client.startTurn(thread, { requestId: crypto.randomUUID(), text: "!tool mcp__launchpad__deploy {}" });
  const dock = page.locator("form.elicitation");
  await expect(dock).toBeVisible();
  await expect(dock.locator("button[type=submit]")).toBeInViewport({ ratio: 1 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: test.info().outputPath("small-rtl.png") });
  await dock.getByRole("button", { name: "إلغاء", exact: true }).click();
  await expect(dock).toHaveCount(0);
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("a page is opened only by the person, who then goes on", async () => {
  const chats = await client.listThreads();
  thread = chats.find((item) => item.title === "Link the release account")!.id;
  await chat("Link the release account");
  await expect(page.getByText("launchpad no longer needs your input")).toHaveCount(0);
  await ask("page", {
    message: "Sign in to link your release account. The code is already in the address.",
    url: "https://auth.example.com/device?code=WXYZ-1234",
  });
  await expect(card()).toContainText("Opens https://auth.example.com in your browser");
  await expect(card()).toContainText("https://auth.example.com/device?code=WXYZ-1234");
  const opened = () => app.evaluate(() => (globalThis as any).opened as string[]);
  expect(await opened()).toEqual([]);
  await pictures("elicit-url");
  await button("Open link").click();
  await expect(card().getByRole("status")).toHaveText("Finish in your browser, then continue");
  expect(await opened()).toEqual(["https://auth.example.com/device?code=WXYZ-1234"]);
  // Opening it is not an answer.
  expect(await readFile(calls, "utf8")).not.toContain("answer");
  await button("Continue").click();
  await expect(card()).toHaveCount(0);
  expect((await answer()).action).toBe("accept");
});

test("a page on this computer opens too, one that cannot be opened says so, and it can be cancelled", async () => {
  await ask("page", { url: "http://127.0.0.1:9/no-browser" });
  await expect(card()).toContainText("Opens http://127.0.0.1:9 in your browser");
  await button("Open link").click();
  await expect(card().getByRole("status")).toHaveText("The browser did not open. Copy the link instead.");
  await button("Cancel").click();
  await expect(card()).toHaveCount(0);
  expect(await answer()).toEqual({ action: "cancel" });
});

test("an address that is no web page never reaches the person", async () => {
  for (const url of ["javascript:alert(1)", "file:///etc/hosts", "http://example.com/plain"]) {
    await settled();
    await writeFile(calls, "");
    const turn = await client.startTurn(thread, {
      requestId: crypto.randomUUID(),
      text: `!tool mcp__launchpad__page ${JSON.stringify({ url })}`,
    });
    await client.waitTurn(turn.id);
    await expect(card()).toHaveCount(0);
    expect((await answer()).action, url).not.toBe("accept");
  }
});

test("the window had no error", () => {
  expect(errors).toEqual([]);
});
