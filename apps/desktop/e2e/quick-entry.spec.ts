import { test, expect, _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { chmod, mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";

// Quick Entry, the server shortcuts and tidied dictation, in the real app with
// real daemons and the echo provider. On macOS the windows stay off the screen
// of whoever runs this. HAARNESS_SCREENSHOTS keeps pictures, light and dark.

const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const shots = process.env.HAARNESS_SCREENSHOTS;
const mac = process.platform === "darwin";

interface Inspection {
  open: boolean;
  bounds?: { x: number; y: number; width: number; height: number };
  area: { x: number; y: number; width: number; height: number };
  onTop: boolean;
  everywhere: boolean;
}
type Hook = { haarnessQuickEntry: { toggle(): Promise<void>; inspect(): Inspection } };

let app: ElectronApplication | undefined;
let page: Page;
let temporary: string;
let env: Record<string, string>;
let projects: string[];
const errors: string[] = [];

test.beforeEach(async () => {
  test.setTimeout(180_000);
  temporary = await realpath(await mkdtemp(join(tmpdir(), "haarness-quick-")));
  projects = ["atlas", "harbor"].map((name) => join(temporary, name));
  for (const folder of [...projects, join(temporary, "desktop"), join(temporary, "home")]) await mkdir(folder);
  errors.length = 0;
  env = {
    ...isolatedEnv(["ELECTRON_RUN_AS_NODE", "ELECTRON_RENDERER_URL"]),
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(temporary, "haarness"),
    HAARNESS_DATA_DIR: join(temporary, "data"),
    HAARNESS_DESKTOP_DATA: join(temporary, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
    HAARNESS_VOICE_TEST_HELPER: join(temporary, "voice"),
    HOME: join(temporary, "home"),
  };
});
test.afterEach(async () => {
  await app?.close().catch(() => {});
  app = undefined;
  for (const project of projects)
    try {
      execFileSync(binary, ["--workspace", project, "serve", "--stop"], { env, stdio: "ignore", timeout: 30_000 });
    } catch {}
  stopChatHome(binary, env);
  await rm(temporary, { recursive: true, force: true });
  expect(errors).toEqual([]);
});

/** Desktop with both projects saved, `atlas` open. */
async function launch(servers: { id: string; label: string; url?: string }[] = []) {
  await writeFile(
    join(temporary, "desktop", "desktop.json"),
    JSON.stringify({
      preferences: { theme: "dark" },
      recent: projects.map((workspace) => ({
        id: "local:" + workspace,
        label: workspace.split("/").at(-1),
        workspace,
        remote: false,
        trust: true,
      })),
      servers,
      values: { "active-project": "local:" + projects[0], "active-server": "local" },
      credentials: {},
    }),
  );
  app = await electron.launch({ args: ["."], env, timeout: 120_000 });
  page = await app.firstWindow();
  page.on("pageerror", (error) => errors.push(error.message));
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].setContentSize(1280, 820));
  await ready();
}
const ready = () =>
  expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 90_000 });
const composer = () => page.getByRole("textbox", { name: "Message", exact: true });
const folder = (name: string) => page.getByRole("button", { name: "Folder for new chat: " + name, exact: true });
/** A project's own + in the sidebar. */
async function newChatIn(name: string) {
  await page.getByRole("button", { name: "New chat in " + name, exact: true }).click({ force: true });
  await expect(folder(name)).toBeVisible();
  await ready();
}
const preferences = (value: Record<string, unknown>) =>
  page.evaluate((input) => window.haarness.preferences(input as never), value);
const inspect = () => app!.evaluate(() => (globalThis as unknown as Hook).haarnessQuickEntry.inspect());
/** What the global shortcut does. */
const toggle = () => app!.evaluate(() => (globalThis as unknown as Hook).haarnessQuickEntry.toggle());
async function quickPage() {
  const find = () => app!.windows().find((item) => item.url().endsWith("/quick-entry.html"));
  await expect.poll(() => !!find()).toBe(true);
  const quick = find()!;
  quick.on("pageerror", (error) => errors.push(error.message));
  return quick;
}
async function shoot(target: Page, name: string) {
  if (!shots) return;
  await mkdir(shots, { recursive: true });
  for (const theme of ["light", "dark"]) {
    await preferences({ theme });
    await expect(target.locator("html")).toHaveAttribute("data-theme", theme);
    await target.waitForTimeout(250);
    await target.screenshot({ path: join(shots, `${name}-${theme}.png`), omitBackground: true });
  }
}

test("Quick Entry opens ready to type, keeps the keyboard and the message, follows the text size, and starts its chat in the main window", async () => {
  await launch();
  await preferences({ globalShortcut: { enabled: true, keys: "Ctrl+Alt+Shift+F6", opens: "quick-entry" } });
  // Unsent words in the project the chat will start in, which must survive it.
  await newChatIn("harbor");
  await composer().fill("My own unsent words");
  await newChatIn("atlas");
  await expect(composer()).toHaveValue("");

  await toggle();
  const quick = await quickPage();
  const box = quick.getByRole("textbox", { name: "Message", exact: true });
  await expect(box).toBeFocused();
  await expect(box).toHaveAttribute("placeholder", "Ask Pengby anything…");
  const opened = await inspect();
  expect(opened).toMatchObject({ open: true, onTop: true });
  if (process.platform !== "win32") expect(opened.everywhere).toBe(true);
  // Centered, in the upper middle of the display's free area.
  const bounds = opened.bounds!;
  const area = opened.area;
  expect(Math.abs(bounds.x + bounds.width / 2 - (area.x + area.width / 2))).toBeLessThanOrEqual(1);
  expect(bounds.y).toBeGreaterThan(area.y);
  expect(bounds.y).toBeLessThan(area.y + area.height / 3);

  // The project picker is worked with the mouse and the keys, and the
  // keyboard stays in the message all along.
  await quick.keyboard.type("Plan the harbor");
  const picker = quick.getByRole("button", { name: /^Folder for new chat: / });
  await expect(picker).toHaveAccessibleName("Folder for new chat: atlas");
  await picker.click();
  const list = quick.getByRole("listbox", { name: "Choose a folder", exact: true });
  await expect(list.getByRole("option")).toHaveText(["No folder", "atlas", "harbor"]);
  await expect(box).toBeFocused();
  // The window grew downward with the list.
  await expect.poll(async () => (await inspect()).bounds!.height).toBeGreaterThan(bounds.height + 60);
  expect((await inspect()).bounds).toMatchObject({ x: bounds.x, y: bounds.y, width: bounds.width });
  await shoot(quick, "quick-entry-list");
  await quick.keyboard.press("ArrowDown");
  await quick.keyboard.press("Enter");
  await expect(list).toHaveCount(0);
  await expect(picker).toHaveAccessibleName("Folder for new chat: harbor");
  // Escape closes the list first, then Quick Entry.
  await picker.click();
  await expect(list).toBeVisible();
  await quick.keyboard.press("Escape");
  await expect(list).toHaveCount(0);
  expect((await inspect()).open).toBe(true);
  // Typing goes on in the message, whatever is open.
  await picker.click();
  await quick.keyboard.type(" walls");
  await expect(list).toHaveCount(0);
  await expect(box).toHaveValue("Plan the harbor walls");
  await expect(box).toBeFocused();

  // The text size chosen in Settings scales it whole, window included, while it is open.
  const size = () => box.evaluate((element) => parseFloat(getComputedStyle(element).fontSize));
  expect(await size()).toBe(16);
  await preferences({ fontSize: 21 });
  await expect.poll(size).toBe(24);
  await expect.poll(async () => (await inspect()).bounds!.width).toBe(Math.min(960, area.width - 32));
  expect(await quick.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await preferences({ fontSize: 14 });
  await expect.poll(size).toBe(16);
  await shoot(quick, "quick-entry-box");

  // Put away unsent, it opens again with the message and its project.
  await quick.keyboard.press("Escape");
  await expect.poll(async () => (await inspect()).open).toBe(false);
  await toggle();
  expect((await inspect()).open).toBe(true);
  await expect(box).toHaveValue("Plan the harbor walls");
  await expect(picker).toHaveAccessibleName("Folder for new chat: harbor");
  await expect(box).toBeFocused();
  await quick.keyboard.press("Shift+Enter");
  await quick.keyboard.type("and the gate");
  await expect(box).toHaveValue("Plan the harbor walls\nand the gate");

  // The main window is in Settings; the chat takes it over.
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await expect(settings).toBeVisible();
  await quick.keyboard.press("Enter");
  await expect.poll(async () => (await inspect()).open).toBe(false);
  await expect(box).toHaveValue("");
  await expect(page.locator(".transcript")).toContainText("Echo: Plan the harbor walls", { timeout: 60_000 });
  await expect(page.locator(".transcript")).toContainText("and the gate");
  await expect(settings).toHaveCount(0);
  expect(await page.evaluate(() => window.haarness.storage("active-project"))).toBe("local:" + projects[1]);
  // Its message box is empty, and the words that waited are back where they were typed.
  await expect(composer()).toHaveValue("");
  await newChatIn("harbor");
  await expect(composer()).toHaveValue("My own unsent words");

  // The next chat starts where the last one did, unless another project is chosen.
  await toggle();
  await expect(picker).toHaveAccessibleName("Folder for new chat: harbor");
  await toggle();
  expect((await inspect()).open).toBe(false);
});

test("a message sent with no window open opens one on its chat, and one that needs no folder starts there", async () => {
  test.skip(!mac, "Elsewhere the app ends with its last window");
  await launch();
  await toggle();
  const quick = await quickPage();
  const box = quick.getByRole("textbox", { name: "Message", exact: true });
  await quick.getByRole("button", { name: "Folder for new chat: atlas", exact: true }).click();
  await quick.getByRole("option", { name: "No folder", exact: true }).click();
  await app!.evaluate(({ BrowserWindow }) =>
    BrowserWindow.getAllWindows()
      .find((win) => !win.webContents.getURL().endsWith("/quick-entry.html"))!
      .close(),
  );
  await expect.poll(() => app!.windows().length).toBe(1);
  await expect(box).toBeFocused();
  await quick.keyboard.type("Hello from nowhere");
  const opening = app!.waitForEvent("window");
  await quick.keyboard.press("Enter");
  page = await opening;
  page.on("pageerror", (error) => errors.push(error.message));
  await expect(page.locator(".transcript")).toContainText("Echo: Hello from nowhere", { timeout: 90_000 });
  const home = await page.evaluate(async () => (await window.haarness.boot()).recent.find((item) => item.chatHome)?.id);
  expect(home).toBeTruthy();
  expect(await page.evaluate(() => window.haarness.storage("active-project"))).toBe(home);
  await expect(composer()).toHaveValue("");
});

test("Settings chooses what the global shortcut opens", async () => {
  await launch();
  await preferences({ globalShortcut: { enabled: false, keys: "Ctrl+Alt+Shift+F5", opens: "quick-entry" } });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: "Keyboard shortcuts", exact: true }).click();
  const action = settings.getByRole("combobox", { name: "Global shortcut action", exact: true });
  await expect(action).toBeDisabled();
  await expect(action).toContainText("Quick entry");
  await settings.getByRole("switch", { name: "Show and hide Pengby from any app", exact: true }).click();
  await expect(action).toBeEnabled();
  // On, its window is made ahead of the first use, and stays out of sight.
  await quickPage();
  expect((await inspect()).open).toBe(false);
  await action.scrollIntoViewIfNeeded();
  await shoot(page, "quick-entry-settings");
  await action.click();
  await page.getByRole("option", { name: "Show main window", exact: true }).click();
  await expect(action).toContainText("Show main window");
  expect(await page.evaluate(async () => (await window.haarness.boot()).preferences.globalShortcut)).toMatchObject({
    enabled: true,
    opens: "window",
  });
});

test("Option, Command and a number switches servers, and the switcher shows the numbers", async () => {
  const held = mac ? ["Alt", "Meta"] : ["Control", "Alt"];
  const press = async (key: string) => {
    for (const name of held) await page.keyboard.down(name);
    await page.keyboard.press(key);
    for (const name of [...held].reverse()) await page.keyboard.up(name);
  };
  await launch([
    { id: "remote:http://127.0.0.1:9", label: "Build box", url: "http://127.0.0.1:9" },
    { id: "remote:http://127.0.0.1:19", label: "Staging", url: "http://127.0.0.1:19" },
  ]);
  const switcher = page.getByRole("button", { name: "Switch server", exact: true });
  await expect(switcher).toContainText("This computer");
  await switcher.click();
  const menu = page.getByRole("menu", { name: "Switch server", exact: true });
  const badges = menu.locator(".menu-shortcut");
  await expect(badges).toHaveText([1, 2, 3].map((number) => (mac ? "⌥⌘" : "Ctrl+Alt+") + number));
  await expect(menu.getByRole("menuitem", { name: "Build box", exact: true })).toHaveAttribute(
    "aria-keyshortcuts",
    mac ? "Alt+Meta+2" : "Control+Alt+2",
  );
  await expect(menu.getByRole("menuitem").last()).toHaveAccessibleName("Manage servers");
  await expect(menu.getByRole("menuitem").last().locator(".menu-shortcut")).toHaveCount(0);
  await shoot(page, "server-switcher-shortcuts");
  // Held, only the numbers are left, also on the switcher; let go, they are gone.
  const number = switcher.locator(".server-number");
  await expect(number).toHaveCount(0);
  for (const name of held) await page.keyboard.down(name);
  await expect(number).toHaveText("1");
  await expect.poll(() => badges.allInnerTexts()).toEqual(["1", "2", "3"]);
  await shoot(page, "server-switcher-held");
  await page.keyboard.up(held[0]);
  await expect(number).toHaveCount(0);
  await page.keyboard.up(held[1]);
  for (const name of held) await page.keyboard.down(name);
  await expect(number).toHaveCount(1);
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(number).toHaveCount(0);
  for (const name of held) await page.keyboard.up(name);

  // The number switches from the open menu, which it closes, and from the page.
  await press("Digit2");
  await expect(menu).toHaveCount(0);
  await expect(switcher).toContainText("Build box");
  await press("Digit3");
  await expect(switcher).toContainText("Staging");
  // One no server has does nothing.
  await press("Digit7");
  await expect(switcher).toContainText("Staging");
  await press("Digit1");
  await expect(switcher).toContainText("This computer");
  await ready();
  // From the message box, the server shown stays as it is.
  await composer().fill("Kept while switching");
  await press("Digit1");
  await expect(composer()).toHaveValue("Kept while switching");
  // A shortcut of the person's own goes first.
  await page.evaluate(async (keys) => {
    const { shortcuts } = (await window.haarness.boot()).preferences;
    await window.haarness.preferences({ shortcuts: { ...shortcuts, files: keys } });
  }, "Mod+Alt+2");
  await press("Digit2");
  await page.waitForTimeout(300);
  await expect(switcher).toContainText("This computer");
});

test("dictated words are tidied in place, and left alone once they are edited or sent", async () => {
  test.skip(!mac, "Native dictation uses macOS Speech");
  // Says the words in `words`, once told to stop.
  await writeFile(
    join(temporary, "voice"),
    `#!/usr/bin/env python3
import json, pathlib, sys
print(json.dumps({'type':'started'}), flush=True)
if sys.stdin.readline().strip() == 'stop':
    words = (pathlib.Path(__file__).parent / 'words').read_text()
    print(json.dumps({'type':'transcript','text':words,'isFinal':True}), flush=True)
print(json.dumps({'type':'ended'}), flush=True)
`,
  );
  await chmod(join(temporary, "voice"), 0o755);
  await launch();
  // Holds the answer until the test lets it go, on its real way through the app.
  await app!.evaluate(({ ipcMain }) => {
    const handlers = (ipcMain as unknown as { _invokeHandlers: Map<string, (...args: unknown[]) => unknown> })
      ._invokeHandlers;
    const api = handlers.get("haarness:api")!;
    const gate = { open: () => {} };
    Object.assign(globalThis, { polishGate: gate });
    handlers.set("haarness:api", async (...args) => {
      const answer = await api(...args);
      if ((args[1] as { method?: string }).method === "polishDictation")
        await new Promise<void>((done) => (gate.open = done));
      return answer;
    });
  });
  const answer = () =>
    app!.evaluate(() => (globalThis as unknown as { polishGate: { open(): void } }).polishGate.open());
  const start = page.getByRole("button", { name: "Start dictation", exact: true });
  const polishing = page.getByRole("status").filter({ hasText: /^Polishing…$/ });
  const caret = () =>
    composer().evaluate((element: HTMLTextAreaElement) => [element.selectionStart, element.selectionEnd]);
  const dictate = async (words: string) => {
    await writeFile(join(temporary, "words"), words);
    await start.click();
    await page.getByRole("button", { name: "Stop dictation", exact: true }).click();
    await expect(composer()).toHaveValue(new RegExp(words));
    await expect(polishing).toBeVisible();
    await page.waitForTimeout(300);
  };

  // Writing goes on before the words, and the caret stays where it is.
  await dictate("their going to open src/main.rs today");
  await expect(page.getByRole("button", { name: "Send message", exact: true })).toBeEnabled();
  await composer().evaluate((element: HTMLTextAreaElement) => element.setSelectionRange(0, 0));
  await page.keyboard.type("Hi! ");
  if (shots) await page.screenshot({ path: join(shots, "dictation-polishing-dark.png") });
  await answer();
  await expect(composer()).toHaveValue("Hi! They're going to open src/main.rs today.");
  await expect(polishing).toHaveCount(0);
  expect(await caret()).toEqual([4, 4]);
  await expect(composer()).toBeFocused();
  // Undo brings back what was heard.
  await page.keyboard.press("Meta+z");
  await expect(composer()).toHaveValue("Hi! their going to open src/main.rs today");

  // An edit of the words keeps them as they are.
  await composer().fill("");
  await dictate("we should look at it");
  await page.keyboard.press("Backspace");
  await expect(polishing).toHaveCount(0);
  await answer();
  await page.waitForTimeout(300);
  await expect(composer()).toHaveValue("we should look at i");

  // Sent before the answer, they go as they were heard.
  await composer().fill("");
  await dictate("send this as it is");
  await page.keyboard.press("Enter");
  await expect(page.locator(".transcript")).toContainText("Echo: send this as it is", { timeout: 60_000 });
  await answer();
  await page.waitForTimeout(300);
  await expect(composer()).toHaveValue("");
  await expect(page.locator(".transcript")).not.toContainText("Send this as it is.");
});

test("Quick Entry and the side chat take dictation, Quick Entry takes files too, and a picked model reaches the server", async () => {
  test.skip(!mac, "Native dictation uses macOS Speech");
  await writeFile(
    join(temporary, "voice"),
    `#!/usr/bin/env python3
import json, pathlib, sys
print(json.dumps({'type':'started'}), flush=True)
said = sys.stdin.readline().strip()
if said == 'stop':
    words = (pathlib.Path(__file__).parent / 'words').read_text()
    print(json.dumps({'type':'transcript','text':words,'isFinal':True}), flush=True)
print(json.dumps({'type':'ended'}), flush=True)
`,
  );
  await chmod(join(temporary, "voice"), 0o755);
  await launch();
  const say = async (target: Page | ReturnType<Page["locator"]>, words: string) => {
    await writeFile(join(temporary, "words"), words);
    await target.getByRole("button", { name: "Start dictation", exact: true }).click();
    await target.getByRole("button", { name: "Stop dictation", exact: true }).click();
  };

  await toggle();
  const quick = await quickPage();
  const box = quick.getByRole("textbox", { name: "Message", exact: true });
  await expect(box).toBeFocused();
  await say(quick, "look at this");
  await expect(box).toHaveValue("look at this");
  await expect(box).toBeFocused();
  // A picture pasted into the box waits there, and can be taken out again.
  const paste = () =>
    box.evaluate((element) => {
      const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
      const files = new DataTransfer();
      files.items.add(
        new File([Uint8Array.from(atob(png), (char) => char.charCodeAt(0))], "dot.png", { type: "image/png" }),
      );
      element.dispatchEvent(new ClipboardEvent("paste", { clipboardData: files, bubbles: true, cancelable: true }));
    });
  await paste();
  const file = quick.locator(".quick-entry-file");
  await expect(file).toHaveText("dot.png");
  await quick.getByRole("button", { name: "Remove dot.png", exact: true }).click();
  await expect(file).toHaveCount(0);
  await paste();
  await expect(file).toHaveCount(1);
  await shoot(quick, "quick-entry-files");
  // Put away while it listens, it stops, and keeps the message.
  await quick.getByRole("button", { name: "Start dictation", exact: true }).click();
  await expect(quick.getByRole("button", { name: "Stop dictation", exact: true })).toBeVisible();
  await quick.keyboard.press("Escape");
  await expect.poll(async () => (await inspect()).open).toBe(false);
  await toggle();
  await expect(quick.getByRole("button", { name: "Start dictation", exact: true })).toBeVisible();
  await expect(box).toHaveValue("look at this");
  await expect(file).toHaveCount(1);
  await box.press("Enter");
  await expect(page.locator(".transcript")).toContainText("Echo: look at this", { timeout: 60_000 });
  await expect(page.locator(".transcript .message.user img")).toHaveCount(1);
  await expect(file).toHaveCount(0);

  // The side chat has a microphone of its own; the shortcut goes to the box in use.
  await composer().fill("/btw what is this?");
  await page.keyboard.press("Enter");
  const side = page.locator(".side-chat-panel");
  const question = side.getByRole("textbox", { name: "Ask a side question", exact: true });
  await expect(question).toBeFocused();
  await say(side, "and why");
  await expect(question).toHaveValue("and why");
  await expect(composer()).toHaveValue("");
  await writeFile(join(temporary, "words"), "so");
  await page.keyboard.press("Meta+Shift+KeyM");
  await expect(side.getByRole("button", { name: "Stop dictation", exact: true })).toBeVisible();
  await shoot(page, "side-chat-listening");
  await page.keyboard.press("Meta+Shift+KeyM");
  await expect(question).toHaveValue("and why so");
  await expect(composer()).toHaveValue("");
  await composer().focus();
  await page.keyboard.press("Meta+Shift+KeyM");
  await page.keyboard.press("Meta+Shift+KeyM");
  await expect(composer()).toHaveValue("so");
  await expect(question).toHaveValue("and why so");
  // Escape ends dictation first, in either box, and Settings end it as well.
  for (const field of [composer(), question]) {
    await field.focus();
    await page.keyboard.press("Meta+Shift+KeyM");
    const stop = page.getByRole("button", { name: "Stop dictation", exact: true });
    await expect(stop).toHaveCount(1);
    await page.keyboard.press("Escape");
    await expect(stop).toHaveCount(0);
    await expect(field).toBeFocused();
  }
  await expect(composer()).toHaveValue("so");
  await expect(question).toHaveValue("and why so");
  await page.keyboard.press("Meta+Shift+KeyM");
  await expect(side.getByRole("button", { name: "Stop dictation", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("button", { name: "Stop dictation", exact: true, includeHidden: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Close settings", exact: true }).click();
  await expect(side.getByRole("button", { name: "Start dictation", exact: true })).toBeVisible();

  // A model picked here is the one the server tells its other clients.
  const connection = "local:" + projects[0];
  const ask = (method: string) =>
    page.evaluate(([id, name]) => window.haarness.api(id, name, []), [connection, method] as const) as Promise<
      Record<string, unknown>
    >;
  expect((await ask("modelPreference")).preference).toBeNull();
  await page.getByRole("combobox", { name: "Model", exact: true }).click();
  await page.locator('[role="option"][data-value="echo/echo-1"]').click();
  await expect.poll(async () => (await ask("modelPreference")).preference).not.toBeNull();
  expect((await ask("modelPreference")).preference).toEqual({ provider: "echo", model: "echo-1" });
  expect(await ask("info")).toMatchObject({ selectedProvider: "echo", selectedModel: "echo-1" });
});
