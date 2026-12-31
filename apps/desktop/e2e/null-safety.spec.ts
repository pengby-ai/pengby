import { expect, test, type Locator } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { chatHomeFolder } from "./fixtures/chat-home";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { keepMenus, lastMenu, pickNative } from "./fixtures/main-process";
import { watchProgramErrors, type ProgramErrors } from "./fixtures/program-errors";

/*
 * Chats, projects, terminals and connections that go away while the window is
 * still busy with them: a row archived while its chat works, a menu or a
 * dialog left open on something another client took away, a project closed
 * under a terminal, a server that stops. Each step also has to do what it
 * says, and after each the window must have told of no mistake of its own:
 * nothing thrown, nothing logged, no banner.
 */
test.describe.configure({ mode: "serial" });

const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const mod = process.platform === "darwin" ? "Meta" : "Control";
let desktop: DesktopApp;
let problems: ProgramErrors;
let harbour: Pengby;
const clients: Pengby[] = [];

const git = (folder: string, ...args: string[]) =>
  execFileSync("git", ["-c", "user.name=Ada", "-c", "user.email=ada@example.invalid", ...args], { cwd: folder, stdio: "ignore" });
/** Another client of the server for `folder`, as a terminal beside Desktop would be. */
function connect(folder: string, ...flags: string[]) {
  const { url, token } = JSON.parse(
    execFileSync(binary, ["--workspace", folder, ...flags, "desktop"], {
      env: desktop.env, input: '{"action":"connect"}', encoding: "utf8", timeout: 120_000,
    }),
  ) as { url: string; token: string };
  const client = new Pengby({ baseUrl: url, token });
  clients.push(client);
  return client;
}
const folder = (name: string) => join(desktop.temporary, name);
const ready = () => expect(desktop.page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
const caption = () => desktop.page.locator(".titlebar-caption");
const composer = () => desktop.page.getByRole("textbox", { name: "Message", exact: true });
const computer = () => desktop.page.getByRole("region", { name: "This computer", exact: true });
const project = (name: string) => desktop.page.getByRole("region", { name: `Project ${name}`, exact: true });
const rows = (place: Locator) => place.locator(".session-row > button[aria-current]");
const row = (place: Locator, title: string) => place.locator(".session-row").filter({ has: desktop.page.locator(`button[title="${title}"]`) });
/** Opens a project from its heading, which on the open one would fold its chats. */
async function go(name: string) {
  if ((await caption().textContent()) === name) return;
  await desktop.page.locator(".project-list .project-heading").filter({ hasText: new RegExp(`^${name}$`) }).click();
}
async function send(text: string) {
  await composer().fill(text);
  await composer().press("Enter");
}
async function openProject(name: string) {
  await desktop.app.evaluate(({ dialog }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
  }, folder(name));
  await desktop.page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(caption()).toHaveText(name);
  await ready();
}
/** The window is still whole: it told of no mistake, and takes a message. */
async function sound() {
  await ready();
  await expect(composer()).toBeEditable();
  await expect(desktop.page.locator(".error-banner")).toHaveCount(0);
  await problems.none();
}

test.beforeAll(async () => {
  test.setTimeout(300_000);
  desktop = await startDesktopApp("null-safety", { project: "orchard" });
  desktop.page.setDefaultTimeout(20_000);
  problems = await watchProgramErrors(desktop.page);
  mkdirSync(join(folder("harbour"), ".pengby"), { recursive: true });
  writeFileSync(join(folder("harbour"), ".pengby/config.toml"), '[defaults]\nprovider="echo"\nmodel="echo-1"\n');
  writeFileSync(join(folder("harbour"), "README.md"), "# Harbour\n");
  git(folder("harbour"), "init", "-q", "-b", "main");
  git(folder("harbour"), "add", ".");
  git(folder("harbour"), "commit", "-qm", "Start");
  await openProject("harbour");
  harbour = connect(folder("harbour"), "--trust-project");
});
test.afterAll(async () => {
  test.setTimeout(300_000);
  // Nothing is left at work, or closing the window would wait for it.
  for (const client of [desktop?.client, ...clients])
    for (const turn of (await client?.activeTurns().catch(() => [])) ?? []) await client!.interruptTurn(turn.id).catch(() => {});
  for (const client of clients) client.close();
  await desktop?.stop(() => {
    try {
      execFileSync(binary, ["--workspace", folder("harbour"), "--trust-project", "serve", "--stop"], { env: desktop.env, stdio: "ignore", timeout: 30_000 });
    } catch {}
  });
});

test("a chat at work is archived from its row, open or behind, while the project changes", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  const add = computer().getByRole("button", { name: "New chat in This computer", exact: true });
  const start = async (text: string) => {
    const before = await rows(computer()).count();
    await add.click();
    await expect(caption()).toHaveText("This computer");
    await ready();
    await send("!linger 60000 " + text);
    await expect(rows(computer())).toHaveCount(before + 1, { timeout: 60_000 });
    await expect(computer().locator(".session-status.running")).toHaveCount(before + 1);
  };
  const archive = async (at: number) => {
    const before = await rows(computer()).count();
    const item = computer().locator(".session-row").nth(at);
    await item.hover();
    await item.getByRole("button", { name: /^Archive chat/ }).click();
    return () => expect(rows(computer())).toHaveCount(before - 1);
  };
  await start("Busy at quit");
  await problems.none();
  // Away to a project and back, with the chat at work behind it.
  await go("orchard");
  await expect(caption()).toHaveText("orchard");
  await ready();
  await expect(computer().locator(".session-status.running")).toHaveCount(1);
  await rows(computer()).first().click();
  await expect(caption()).toHaveText("This computer");
  await sound();
  // The open one, then one behind it, then one as the window leaves for a
  // project: its row goes before the server has answered.
  const home = connect(chatHomeFolder(join(desktop.temporary, "desktop")), "--chat-home");
  await (await archive(0))();
  await expect.poll(async () => (await home.listThreads({ archived: true })).filter((item) => item.archived).length).toBe(1);
  await sound();
  await start("Second");
  await start("Third");
  await (await archive(1))();
  await sound();
  for (let round = 0; round < 3; round++) {
    const gone = await archive(0);
    await go(round % 2 ? "harbour" : "orchard");
    await gone();
    await expect(caption()).toHaveText(round % 2 ? "harbour" : "orchard");
    await sound();
    await start("Round " + round);
  }
  // Every archive reached the server, not only the list.
  await expect.poll(async () => (await home.listThreads({ archived: true })).filter((item) => item.archived).length).toBe(5);
  await sound();
  for (const turn of await home.activeTurns()) await home.interruptTurn(turn.id);
  await expect(computer().locator(".session-status.running")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await sound();
});

test("chats are made, switched, pinned and archived at speed across projects and a worktree", async () => {
  test.setTimeout(240_000);
  const { client } = desktop;
  await go("harbour");
  await expect(caption()).toHaveText("harbour");
  await ready();
  const { workspace } = await harbour.createWorkspace({ name: "tides", branch: "tide-tables" });
  const make = (at: Pengby, name: string) => at.createThread({ title: name, provider: "echo", model: "echo-1" });
  const names = ["One", "Two", "Three", "Four", "Five"];
  const [apples, ships] = await Promise.all([
    Promise.all(names.map((name) => make(client, "Apple " + name))),
    Promise.all(names.map((name) => make(harbour, "Ship " + name))),
  ]);
  await expect(rows(project("orchard"))).toHaveCount(5);
  await expect(rows(project("harbour"))).toHaveCount(5);
  // Every chat is at work while the window goes from one to the next, and
  // others take them away and pin them meanwhile.
  await Promise.all([
    ...apples.map((chat) => client.startTurn(chat.id, { requestId: crypto.randomUUID(), text: "!linger 4000 Ripe" })),
    ...ships.map((chat) => harbour.startTurn(chat.id, { requestId: crypto.randomUUID(), text: "!linger 4000 Ahoy" })),
  ]);
  for (const [index, name] of names.slice(0, 3).entries()) {
    await row(project("orchard"), "Apple " + name).locator("button[aria-current]").click();
    void harbour.updateThread(ships[index].id, { pinned: true });
    await row(project("harbour"), "Ship " + name).locator("button[aria-current]").click();
    // The chat just chosen, and the one before it, leave at once.
    await Promise.all([
      harbour.updateThread(ships[index].id, { archived: true }),
      client.updateThread(apples[index].id, { archived: true }),
    ]);
  }
  await expect(rows(project("orchard"))).toHaveCount(2);
  await expect(rows(project("harbour"))).toHaveCount(2);
  await sound();

  // A native menu left open on a chat that goes: what is picked then still
  // has its chat.
  const four = row(project("harbour"), "Ship Four");
  const pick = async (label: string) => {
    await expect.poll(async () => (await lastMenu(desktop)).includes(label)).toBe(true);
    await desktop.app.evaluate((_, wanted) => {
      const menus = (globalThis as unknown as { haarnessContextMenus: Electron.Menu[] }).haarnessContextMenus;
      menus.at(-1)!.items.find((item) => item.label === wanted)!.click();
    }, label);
  };
  await keepMenus(desktop);
  await four.click({ button: "right" });
  await expect.poll(async () => (await lastMenu(desktop)).length).toBeGreaterThan(0);
  await harbour.updateThread(ships[3].id, { archived: true });
  await expect(four).toHaveCount(0);
  await pick("Pin");
  await expect.poll(async () => (await harbour.getThread(ships[3].id)).pinned).toBe(true);
  await sound();
  // And a dialog asked from such a menu, answered after its chat went.
  const five = row(project("harbour"), "Ship Five");
  await pickNative(desktop, () => five.click({ button: "right" }), "Rename…");
  const rename = desktop.page.getByRole("dialog", { name: "Rename chat", exact: true });
  await rename.getByLabel("Title", { exact: true }).fill("Ship renamed late");
  await harbour.updateThread(ships[4].id, { archived: true });
  await expect(five).toHaveCount(0);
  await rename.getByRole("button", { name: "Save", exact: true }).click();
  await expect(rename).toHaveCount(0);
  await expect.poll(async () => (await harbour.getThread(ships[4].id)).title).toBe("Ship renamed late");
  await sound();

  // A worktree removed from its project's list while its chat is on screen.
  await desktop.app.evaluate(({ dialog }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
  }, workspace.path);
  await desktop.page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(desktop.page.locator(".titlebar .checkout-badge")).toBeVisible();
  await ready();
  await send("hello from the worktree");
  await expect(desktop.page.locator(".transcript")).toContainText("Echo: hello from the worktree");
  await expect.poll(async () => (await harbour.activeTurns()).length).toBe(0);
  await project("harbour").getByRole("button", { name: "Project options for harbour", exact: true }).click();
  await desktop.page.getByRole("menuitem", { name: "Manage worktrees…", exact: true }).click();
  const worktrees = desktop.page.getByRole("dialog", { name: "Worktrees", exact: true });
  await worktrees.getByRole("button", { name: "Remove worktree tides", exact: true }).click();
  await expect(worktrees.getByRole("button", { name: "Remove worktree tides", exact: true })).toHaveCount(0, { timeout: 60_000 });
  await desktop.page.keyboard.press("Escape");
  await expect(worktrees).toHaveCount(0);
  await expect(desktop.page.locator(".titlebar .checkout-badge")).toHaveCount(0);
  await problems.none();
  await go("orchard");
  await expect(caption()).toHaveText("orchard");
  await sound();
});

test("terminals, the side chat, Settings and Search come and go while chats update", async () => {
  test.setTimeout(240_000);
  const { page, client } = desktop;
  await go("orchard");
  await expect(caption()).toHaveText("orchard");
  const chats = await Promise.all(["Red", "Green"].map((name) => client.createThread({ title: "Pear " + name, provider: "echo", model: "echo-1" })));
  await row(project("orchard"), "Pear Red").locator("button[aria-current]").click();
  await sound();
  // Both chats keep changing under everything below.
  let going = true;
  const updates = (async () => {
    for (let count = 0; going; count++) {
      const turn = await client.startTurn(chats[count % 2].id, { requestId: crypto.randomUUID(), text: `!linger 300 Update ${count}` });
      await client.waitTurn(turn.id);
      await client.updateThread(chats[(count + 1) % 2].id, { pinned: count % 4 < 2 });
    }
  })();
  const terminals = page.locator(".terminal-tabs > div > button:first-child");
  try {
    await page.getByRole("button", { name: "Toggle terminal", exact: true }).click();
    await expect(page.locator(".xterm-screen")).toBeVisible();
    await expect.poll(async () => (await client.listPtys()).length).toBe(1);
    for (let round = 0; round < 3; round++) {
      const more = page.getByRole("button", { name: "New terminal", exact: true });
      await more.click();
      await more.click();
      await expect.poll(async () => (await client.listPtys()).length).toBe(3);
      await expect(terminals).toHaveCount(3);
      // One is closed from its tab as another client ends the other.
      const [ended, closed] = (await client.listPtys()).slice(-2);
      await client.updatePty(closed.id, { title: `Closing ${round}` });
      await Promise.all([
        page.getByRole("button", { name: `Close terminal Closing ${round}`, exact: true }).click(),
        client.deletePty(ended.id),
      ]);
      await expect(terminals).toHaveCount(1);
      await expect.poll(async () => (await client.listPtys()).length).toBe(1);
    }
    await page.getByRole("button", { name: "Toggle terminal", exact: true }).click();
    await expect(page.locator(".terminal-tabs")).toBeHidden();
    await problems.none();

    for (const title of ["Pear Green", "Pear Red", "Pear Green"]) {
      await page.keyboard.press(`${mod}+Shift+J`);
      await expect(page.locator(".side-chat-header")).toBeVisible();
      // The chat it sits beside changes with it open.
      await row(project("orchard"), title).locator("button[aria-current]").click();
      await page.locator("[data-search-button]").click();
      const search = page.getByRole("combobox", { name: "Search Pengby", exact: true });
      await search.fill("Pear");
      await expect(page.getByRole("option").filter({ hasText: "Pear Red" }).first()).toBeVisible();
      await search.press("Escape");
      await expect(search).toHaveCount(0);
      await page.locator(".sidebar").getByRole("button", { name: "Settings", exact: true }).click();
      await page.getByRole("button", { name: "Close settings", exact: true }).click();
      if (await page.locator(".side-chat-header").isVisible()) await page.locator(".side-chat-hide").click();
      await expect(page.locator(".side-chat-header")).toBeHidden();
    }
  } finally {
    going = false;
    await updates;
  }
  await sound();
});

test("a dialog, a terminal and a menu outlive their project and its server", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  await go("harbour");
  await expect(caption()).toHaveText("harbour");
  await ready();
  await harbour.createThread({ title: "Lighthouse", provider: "echo", model: "echo-1" });
  await row(project("harbour"), "Lighthouse").locator("button[aria-current]").click();
  await send("first light");
  await expect(page.locator(".transcript")).toContainText("Echo: first light");
  await page.getByRole("button", { name: "Toggle terminal", exact: true }).click();
  await expect(page.locator(".xterm-screen")).toBeVisible();

  // The header's rename dialog is open when a notification or another window
  // brings a different project: a dialog covers the sidebar, so its row is
  // pressed from here.
  await page.getByRole("button", { name: "Chat actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Rename", exact: true }).click();
  const rename = page.getByRole("dialog", { name: "Rename chat", exact: true });
  await rename.getByLabel("Title", { exact: true }).fill("Lighthouse at night");
  await row(project("orchard"), "Pear Red").locator("button[aria-current]").dispatchEvent("click");
  await expect(caption()).toHaveText("orchard");
  await rename.getByRole("button", { name: "Save", exact: true }).click();
  await expect(rename).toHaveCount(0);
  await expect(row(project("harbour"), "Lighthouse at night")).toHaveCount(1);
  await sound();

  // The server stops with a terminal, a menu and a chat of it on screen. The
  // window says it is gone, and carries on once it is back.
  await row(project("harbour"), "Lighthouse at night").locator("button[aria-current]").click();
  await expect(caption()).toHaveText("harbour");
  await ready();
  await page.getByRole("button", { name: "Chat actions", exact: true }).click();
  execFileSync(binary, ["--workspace", folder("harbour"), "--trust-project", "serve", "--stop"], { env: desktop.env, stdio: "ignore", timeout: 30_000 });
  await page.keyboard.press("Escape");
  await go("orchard");
  await expect(caption()).toHaveText("orchard");
  await go("harbour");
  await expect(caption()).toHaveText("harbour");
  await ready();
  await problems.none();
  await row(project("harbour"), "Lighthouse at night").locator("button[aria-current]").click();
  await send("second light");
  await expect(page.locator(".transcript")).toContainText("Echo: second light", { timeout: 60_000 });
  await problems.none();

  // Removed from the sidebar with its terminal open.
  await go("harbour");
  await project("harbour").getByRole("button", { name: "Project options for harbour", exact: true }).click();
  await page.getByRole("menuitem", { name: "Remove project", exact: true }).click();
  await page.getByRole("dialog", { name: "Remove harbour from the sidebar?", exact: true }).getByRole("button", { name: "Remove project", exact: true }).click();
  await expect(project("harbour")).toHaveCount(0);
  await problems.none();
  await go("orchard");
  await expect(caption()).toHaveText("orchard");
  await sound();
});
