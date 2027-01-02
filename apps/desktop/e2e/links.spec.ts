import { test, expect, _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { mkdtemp, mkdir, writeFile, realpath, rm, symlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { stopChatHome } from "./fixtures/chat-home";

// Links a model writes, in a reply or a Markdown file, and haarness:// links
// from outside: a file link opens in the Files panel or not at all, nothing
// reaches the system's file opener, and no link trusts a folder by itself.
test.describe.configure({ mode: "serial" });

let app: ElectronApplication, page: Page, client: Pengby;
let temporary: string, workspace: string, other: string;
let binary: string, env: Record<string, string>;
const errors: string[] = [];

type Box = { message: string; detail?: string; buttons?: string[]; cancelId?: number };
type Calls = { shell: unknown[][]; boxes: Box[]; answer: number };

test.beforeAll(async () => {
  test.setTimeout(240000);
  temporary = await realpath(await mkdtemp(join(tmpdir(), "haarness-links-")));
  workspace = join(temporary, "workspace");
  other = join(temporary, "linked project");
  await mkdir(join(workspace, ".haarness"), { recursive: true });
  await mkdir(join(workspace, "src"));
  await mkdir(join(workspace, "docs"));
  await mkdir(other);
  await writeFile(join(workspace, ".haarness/config.toml"), '[defaults]\nprovider="echo"\nmodel="echo-1"\n');
  await writeFile(
    join(workspace, "src/a.ts"),
    Array.from({ length: 200 }, (_, index) => `export const line${index + 1} = ${index + 1};`).join("\n") + "\n",
  );
  await writeFile(join(workspace, "README.md"), "# Link fixture\n\nThe third line.\n");
  await writeFile(join(workspace, "run.command"), "#!/bin/sh\necho linked script ran\n", { mode: 0o755 });
  await writeFile(
    join(workspace, "diagram.svg"),
    '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="teal"/></svg>\n',
  );
  await writeFile(
    join(workspace, "docs/guide.md"),
    "# Guide\n\nRead [the source](../src/a.ts#L120) or [elsewhere](../../outside.md).\n",
  );
  // A link in the project to a file outside it, as a cloned repository can hold.
  await writeFile(join(temporary, "outside.txt"), "OUTSIDE_SECRET\n");
  await symlink(join(temporary, "outside.txt"), join(workspace, "outside-link"));
  binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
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
  await page.setViewportSize({ width: 1500, height: 950 });
  // Record what would reach the system instead of opening anything.
  await app.evaluate(({ dialog, shell }, directory) => {
    const calls: Calls = { shell: [], boxes: [], answer: 0 };
    (globalThis as unknown as { calls: Calls }).calls = calls;
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
    dialog.showMessageBox = (async (...args: unknown[]) => {
      calls.boxes.push(args.at(-1) as Box);
      return { response: calls.answer, checkboxChecked: false };
    }) as typeof dialog.showMessageBox;
    shell.openExternal = async (...args: unknown[]) => void calls.shell.push(["openExternal", ...args]);
    shell.openPath = async (...args: unknown[]) => {
      calls.shell.push(["openPath", ...args]);
      return "";
    };
    shell.showItemInFolder = (...args: unknown[]) => void calls.shell.push(["showItemInFolder", ...args]);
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
});

test.afterAll(async () => {
  client?.close();
  await app?.close();
  // The project servers outlive the app; stop both, the linked one as it was
  // opened (with its project configuration off).
  for (const [directory, flag] of [
    [workspace, "--trust-project"],
    [other, "--disable-project-config"],
  ]) {
    if (!directory) continue;
    try {
      execFileSync(binary, ["--workspace", directory, flag, "serve", "--stop"], {
        env,
        stdio: "ignore",
        timeout: 30_000,
      });
    } catch {}
    stopChatHome(binary, env);
  }
  if (temporary) await rm(temporary, { recursive: true, force: true }).catch(() => {});
});

const calls = () => app.evaluate(() => (globalThis as unknown as { calls: Calls }).calls);
const toast = () => page.locator(".notifications .toast");

test("file links in a reply open project files in the Files panel; others say why they do not open", async ({}, info) => {
  test.setTimeout(180000);
  const thread = await client.createThread({ title: "Link fixture", provider: "echo", model: "echo-1" });
  await page.locator(".sessions").getByRole("button", { name: "Link fixture", exact: true }).click();
  const links = [
    "[source](src/a.ts:150)",
    "[readme](README.md:3)",
    "[script](run.command)",
    "[diagram](diagram.svg)",
    "[guide](docs/guide.md)",
    "[calculator](file:///Applications/Calculator.app)",
    "[share](//server/share/x.md)",
    "[unc](\\\\\\\\server\\\\share)",
    "[smb](smb://server/share)",
    "[script url](javascript:alert(1))",
    "[missing](src/missing.ts)",
    "[above](../outside.txt)",
    `[absolute](file://${encodeURI(workspace)}/src/a.ts#L7)`,
    "[mail](mailto:me@example.test?subject=Hi&attach=/etc/passwd)",
  ];
  const turn = await client.startTurn(thread.id, { requestId: crypto.randomUUID(), text: links.join(" ") });
  await client.waitTurn(turn.id);
  const reply = page.locator(".message.assistant .markdown").last();
  await expect(reply).toContainText("Echo:");
  const link = (name: string) => reply.getByRole("link", { name, exact: true });
  const editor = page.locator(".file-preview .cm-content");
  const activeTab = page.locator(".file-tabs .active");

  await link("source").click();
  await expect(activeTab).toContainText("a.ts");
  await expect(page.locator(".file-preview .cm-activeLine")).toHaveText("export const line150 = 150;");
  await expect(page.locator(".file-preview .cm-activeLine")).toBeInViewport();
  await link("absolute").click();
  await expect(page.locator(".file-preview .cm-activeLine")).toHaveText("export const line7 = 7;");
  // A file at the project's top with its line, whose name reads like a scheme.
  await expect(link("readme")).toHaveAttribute("href", "README.md:3");
  await link("readme").click();
  await expect(activeTab).toContainText("README.md");
  await expect(page.locator(".file-preview .cm-activeLine")).toHaveText("The third line.");

  // A script opens as text, and an SVG only in the sandboxed preview.
  await link("script").click();
  await expect(activeTab).toContainText("run.command");
  await expect(editor).toContainText("echo linked script ran");
  await link("diagram").click();
  await expect(activeTab).toContainText("diagram.svg");
  await expect(page.locator(".file-preview .html-preview iframe")).toBeVisible();

  for (const [name, notice] of [
    ["calculator", "Only files in this project open from a link."],
    ["above", "Only files in this project open from a link."],
    ["share", "Links to network locations do not open."],
    ["unc", "Links to network locations do not open."],
    ["smb", "Links to network locations do not open."],
    ["script url", "This kind of link does not open in Pengby."],
    ["missing", "src/missing.ts was not found in this project."],
  ] as const) {
    await link(name).click();
    await expect(toast(), name).toHaveText(notice);
    await expect(toast()).toHaveAttribute("data-tone", "blocked");
  }
  await expect(page.locator(".error-banner")).toHaveCount(0);
  await toast().screenshot({ path: info.outputPath("link-notice-light.png") });
  await page.evaluate(() => window.haarness.preferences({ theme: "dark" }));
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await link("share").click();
  await expect(toast()).toHaveText("Links to network locations do not open.");
  await page.screenshot({ path: info.outputPath("link-notice-dark.png") });
  await page.evaluate(() => window.haarness.preferences({ theme: "light" }));

  // A mail link still leaves for the mail app, without a file to attach.
  await link("mail").click();
  await expect.poll(async () => (await calls()).shell).toEqual([
    ["openExternal", "mailto:me@example.test?subject=Hi"],
  ]);

  // Relative links in a previewed Markdown file start from its folder.
  await link("guide").click();
  await expect(activeTab).toContainText("guide.md");
  await page.locator(".file-actions").getByRole("button", { name: "Preview", exact: true }).click();
  const document = page.locator(".file-preview .document-preview .markdown");
  await document.getByRole("link", { name: "the source", exact: true }).click();
  await expect(activeTab).toContainText("a.ts");
  await expect(page.locator(".file-preview .cm-activeLine")).toHaveText("export const line120 = 120;");
  await page.locator(".file-tabs").getByRole("button", { name: "guide.md", exact: true }).click();
  await document.getByRole("link", { name: "elsewhere", exact: true }).click();
  await expect(toast()).toHaveText("Only files in this project open from a link.");

  // A file in the tree that links out of the project says so, in words,
  // and never shows what it points at.
  await page.locator(".file-entry").filter({ hasText: "outside-link" }).click();
  await expect(toast()).toHaveText("This file is a link to somewhere outside the project, so it does not open here.");
  await expect(toast()).toHaveAttribute("data-tone", "blocked");
  await expect(page.locator(".error-banner")).toHaveCount(0);
  await expect(page.locator(".file-preview")).not.toContainText("OUTSIDE_SECRET");

  // Nothing but the mail link reached the system.
  expect((await calls()).shell).toEqual([["openExternal", "mailto:me@example.test?subject=Hi"]]);
  expect(errors).toEqual([]);
});

test("a link's label goes where its link points, and tags written in a reply stay in its text", async ({}, info) => {
  test.setTimeout(180000);
  const thread = await client.createThread({ title: "Prose fixture", provider: "echo", model: "echo-1" });
  await page.locator(".sessions").getByRole("button", { name: "Prose fixture", exact: true }).click();
  const prose = "Replace <path> with the file, then <text>run it</text> and <title> stays.";
  const text = [
    prose,
    "Mail [<dev@example.com>](src/a.ts:150) or [[inner](https://example.test/inner)](docs/guide.md).",
    'An icon <svg viewBox="0 0 8 8" width="8" height="8"><rect width="8" height="8" fill="teal"/></svg> draws.',
  ].join("\n\n");
  const turn = await client.startTurn(thread.id, { requestId: crypto.randomUUID(), text });
  await client.waitTurn(turn.id);
  const reply = page.locator(".message.assistant .markdown").last();
  await expect(reply).toContainText("Echo:");
  // Read as markup, `<path>` took the rest of its paragraph with it.
  await expect(reply).toContainText(prose);
  await expect(page.locator(".message.user").last()).toContainText(prose);
  await expect(reply.locator("svg rect")).toHaveCount(1);
  // One link per label, to the label's own address: no empty anchor before it.
  await expect(reply.locator("a")).toHaveCount(2);
  await expect(reply.getByRole("link", { name: "dev@example.com", exact: true })).toHaveAttribute("href", "src/a.ts:150");
  await expect(reply.getByRole("link", { name: "inner", exact: true })).toHaveAttribute("href", "docs/guide.md");
  await reply.getByRole("link", { name: "dev@example.com", exact: true }).click();
  const activeTab = page.locator(".file-tabs .active");
  await expect(activeTab).toContainText("a.ts");
  await expect(page.locator(".file-preview .cm-activeLine")).toHaveText("export const line150 = 150;");
  await reply.getByRole("link", { name: "inner", exact: true }).click();
  await expect(activeTab).toContainText("guide.md");
  for (const theme of ["light", "dark"] as const) {
    await page.evaluate((theme) => window.haarness.preferences({ theme }), theme);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await reply.screenshot({ path: join(process.env.HAARNESS_SCREENSHOTS ?? info.outputPath(""), `reply-prose-tags-${theme}.png`) });
  }
  await page.evaluate(() => window.haarness.preferences({ theme: "light" }));
  // Nothing went to the mail app or the web.
  expect((await calls()).shell).toEqual([["openExternal", "mailto:me@example.test?subject=Hi"]]);
  expect(errors).toEqual([]);
});

test("inline code that names a project file opens it at its line; other code stays as written, and nothing moves", async ({}, info) => {
  test.setTimeout(180000);
  const shots = process.env.HAARNESS_SCREENSHOTS ?? info.outputPath("");
  const thread = await client.createThread({ title: "Code fixture", provider: "echo", model: "echo-1" });
  await page.locator(".sessions").getByRole("button", { name: "Code fixture", exact: true }).click();
  const text = [
    "Line 150 of `src/a.ts:150` sets it, `README.md` says why, and `src/later.ts` will hold the rest.",
    "Not files: `src/missing.ts`, `npm test`, `foo()`, `../outside.txt`, `~/notes.md` and [`src/a.ts`](docs/guide.md).",
    "```\nsrc/a.ts:7\n```",
    // Right to left, as a reply in Arabic names a file.
    "يضبط `src/a.ts:150` القيمة، ويشرح `README.md` السبب.",
  ].join("\n\n");
  const turn = await client.startTurn(thread.id, { requestId: crypto.randomUUID(), text });
  await client.waitTurn(turn.id);
  const reply = page.locator(".message.assistant .markdown").filter({ hasText: "Echo: Line 150" });
  await expect(reply).toHaveCount(1);
  const code = (name: string) => reply.getByRole("link", { name, exact: true });
  const source = code("src/a.ts:150").first();
  await expect(source).toBeVisible();
  await expect(code("README.md").first()).toBeVisible();
  // Only those, named again in the Arabic line: missing files, commands, paths outside, a code
  // block and code inside the reply's own link stay as the reply wrote them.
  await expect(reply.locator("code.code-link")).toHaveCount(4);
  await expect(reply.locator("code[role=link]")).toHaveCount(4);
  for (const plain of ["src/missing.ts", "npm test", "foo()", "../outside.txt", "~/notes.md", "src/later.ts"])
    await expect(reply.locator("code", { hasText: plain }).first(), plain).not.toHaveAttribute("role", "link");
  await expect(reply.locator("pre code")).not.toHaveAttribute("role", "link");
  await expect(reply.getByRole("link", { name: "src/a.ts", exact: true })).toHaveAttribute("href", "docs/guide.md");
  // A link the app made has no address: nothing to copy, drag or open elsewhere.
  await expect(source).not.toHaveAttribute("href");

  // Its chip keeps every measure, at rest and under the pointer; only its underline and edge colour say it opens.
  const boxes = () =>
    source.evaluate((element) => {
      const box = () => {
        const rect = element.getBoundingClientRect();
        const line = element.closest("p")!.getBoundingClientRect();
        return [rect.x, rect.y, rect.width, rect.height, line.height];
      };
      const linked = box();
      element.classList.remove("code-link");
      const plain = box();
      element.classList.add("code-link");
      return { linked, plain, cursor: getComputedStyle(element).cursor };
    });
  const resting = await boxes();
  expect(resting.linked).toEqual(resting.plain);
  expect(resting.cursor).toBe("pointer");
  for (const theme of ["light", "dark"] as const) {
    await page.evaluate((theme) => window.haarness.preferences({ theme }), theme);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    await page.mouse.move(0, 0);
    await reply.screenshot({ path: join(shots, `code-links-${theme}.png`) });
    await source.hover();
    await expect.poll(() => source.evaluate((element) => getComputedStyle(element).textDecorationColor)).toBe(
      await source.evaluate((element) => getComputedStyle(element).color),
    );
    const hovered = await boxes();
    expect(hovered.linked).toEqual(resting.linked);
    await reply.screenshot({ path: join(shots, `code-links-hover-${theme}.png`) });
  }
  await page.evaluate(() => window.haarness.preferences({ theme: "light" }));
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");

  // A right-click on it offers no address to copy, only the word it selects.
  const input = page.getByRole("textbox", { name: "Message", exact: true });
  const menus = () =>
    app.evaluate(() => {
      const record = globalThis as { haarnessContextMenus?: Electron.Menu[] };
      const built = record.haarnessContextMenus ?? [];
      record.haarnessContextMenus = [];
      return built.map((menu) => menu.items.map((item) => (item.type === "separator" ? "-" : item.label)));
    });
  await menus();
  // The message box offers Paste only while the clipboard holds something, and
  // a CI runner's starts empty.
  const clipboardBefore = await app.evaluate(({ clipboard }) => {
    const text = clipboard.readText();
    clipboard.writeText("words to paste");
    return text;
  });
  let built: string[][] = [];
  try {
    await source.click({ button: "right" });
    await input.click({ button: "right" });
    await expect.poll(async () => (built = [...built, ...(await menus())]).at(-1) ?? []).toContain("Paste");
  } finally {
    await app.evaluate(({ clipboard }, text) => clipboard.writeText(text), clipboardBefore);
  }
  for (const menu of built.slice(0, -1)) expect(menu.filter((label) => label !== "Copy")).toEqual([]);

  // A click opens the file at its line in the Files panel, the word the right-click selected
  // notwithstanding.
  const activeTab = page.locator(".file-tabs .active");
  const activeLine = page.locator(".file-preview .cm-activeLine");
  await source.click();
  await expect(activeTab).toContainText("a.ts");
  await expect(activeLine).toHaveText("export const line150 = 150;");
  await expect(activeLine).toBeInViewport();
  await expect(toast()).toHaveCount(0, { timeout: 10_000 });
  await page.screenshot({ path: join(shots, "code-links-files-panel-light.png") });
  // Enter on it from the keyboard does too.
  await page.mouse.move(0, 0);
  await source.focus();
  await page.keyboard.press("Tab");
  await expect(code("README.md").first()).toBeFocused();
  await reply.screenshot({ path: join(shots, "code-links-focus-light.png") });
  await page.keyboard.press("Enter");
  await expect(activeTab).toContainText("README.md");
  // A double click selects a word of it, as in plain code, and opens nothing; a single click
  // then opens it.
  await page.mouse.move(0, 0);
  await page.evaluate(() => getSelection()?.removeAllRanges());
  await source.dblclick();
  const word = await page.evaluate(() => getSelection()?.toString() ?? "");
  expect(word.length).toBeGreaterThan(0);
  expect("src/a.ts:150").toContain(word);
  await page.waitForTimeout(700);
  await expect(activeTab).toContainText("README.md");
  // So does a slow one, its second press well inside the wait (this computer's double-click
  // time, at most 400 ms).
  const interval = Math.min((await page.evaluate(() => window.haarness.boot())).doubleClick ?? 500, 400);
  const gap = Math.max(50, Math.min(300, interval - 100));
  await page.evaluate(() => getSelection()?.removeAllRanges());
  const middle = (await source.boundingBox())!;
  const point = { x: middle.x + middle.width / 2, y: middle.y + middle.height / 2 };
  await page.mouse.move(point.x, point.y);
  await page.mouse.down();
  await page.mouse.up();
  await page.waitForTimeout(gap);
  await page.mouse.down({ clickCount: 2 });
  await page.mouse.up({ clickCount: 2 });
  const slow = await page.evaluate(() => getSelection()?.toString() ?? "");
  expect(slow.length).toBeGreaterThan(0);
  expect("src/a.ts:150").toContain(slow);
  await page.waitForTimeout(interval + 300);
  await expect(activeTab).toContainText("README.md");
  // A press elsewhere right after a click calls its opening off.
  await page.evaluate(() => getSelection()?.removeAllRanges());
  await source.click();
  const prose = (await reply.locator("p").first().boundingBox())!;
  await page.mouse.click(prose.x + 4, prose.y + 8);
  await page.waitForTimeout(interval + 300);
  await expect(activeTab).toContainText("README.md");
  await page.evaluate(() => getSelection()?.removeAllRanges());
  await source.click();
  await expect(activeTab).toContainText("a.ts");
  await expect(activeLine).toHaveText("export const line150 = 150;");
  await code("README.md").first().focus();
  await page.keyboard.press("Enter");
  await expect(activeTab).toContainText("README.md");
  // Selecting part of its path to copy it only selects. (It starts with nothing selected: a
  // press inside a selection would drag its text.)
  await page.evaluate(() => getSelection()?.removeAllRanges());
  const at = (await source.boundingBox())!;
  await page.mouse.move(at.x + 4, at.y + at.height / 2);
  await page.mouse.down();
  await page.mouse.move(at.x + at.width - 4, at.y + at.height / 2, { steps: 6 });
  await page.mouse.up();
  const selected = await page.evaluate(() => getSelection()?.toString() ?? "");
  expect(selected.length).toBeGreaterThan(4);
  expect("src/a.ts:150").toContain(selected);
  await page.waitForTimeout(300);
  await expect(activeTab).toContainText("README.md");
  // The keyboard's tab stop is back once the press ends.
  await expect(source).toHaveAttribute("tabindex", "0");
  await page.evaluate(() => getSelection()?.removeAllRanges());

  // A file made later links once the chat's next turn ends.
  await writeFile(join(workspace, "src/later.ts"), "export const later = true;\n");
  const next = await client.startTurn(thread.id, { requestId: crypto.randomUUID(), text: "And now?" });
  await client.waitTurn(next.id);
  await expect(page.locator(".message.assistant .markdown").last()).toContainText("Echo: And now?");
  await expect(code("src/later.ts")).toBeVisible();
  await code("src/later.ts").click();
  await expect(activeTab).toContainText("later.ts");

  // Dark, and right to left.
  await page.evaluate(() => window.haarness.preferences({ theme: "dark" }));
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await source.click();
  await expect(activeLine).toHaveText("export const line150 = 150;");
  await page.screenshot({ path: join(shots, "code-links-files-panel-dark.png") });
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await source.scrollIntoViewIfNeeded();
  await page.mouse.move(0, 0);
  await reply.screenshot({ path: join(shots, "code-links-rtl-dark.png") });
  // The Arabic line's own link under the pointer.
  const arabic = code("src/a.ts:150").nth(1);
  await arabic.hover();
  await reply.screenshot({ path: join(shots, "code-links-hover-rtl-dark.png") });
  await page.evaluate(() => window.haarness.preferences({ theme: "light" }));
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.mouse.move(0, 0);
  await reply.screenshot({ path: join(shots, "code-links-rtl-light.png") });
  await arabic.hover();
  await reply.screenshot({ path: join(shots, "code-links-hover-rtl-light.png") });
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");

  // Nothing reached the system.
  expect((await calls()).shell).toEqual([["openExternal", "mailto:me@example.test?subject=Hi"]]);
  expect(errors).toEqual([]);
});

test("a haarness:// link opens a saved folder directly and confirms any other, which opens untrusted", async ({}, info) => {
  test.setTimeout(180000);
  const deepLink = (url: string) =>
    app.evaluate(({ BrowserWindow }, url) => {
      BrowserWindow.getAllWindows()[0]!.webContents.send("haarness:event", {
        kind: "menu",
        data: { action: "deep-link", url },
      });
    }, url);
  const projects = () => page.evaluate(() => window.haarness.projects());
  const linked = "haarness://open?workspace=" + encodeURIComponent(` ${other} `);

  // Declined: nothing opens and nothing is saved.
  await app.evaluate(() => void ((globalThis as unknown as { calls: Calls }).calls.answer = 1));
  await deepLink(linked);
  await expect.poll(async () => (await calls()).boxes.length).toBe(1);
  const box = (await calls()).boxes[0]!;
  expect(box.message).toBe("Open “linked project” from a link?");
  expect(box.detail).toContain(other);
  expect(box.detail).toContain("MCP servers, hooks and extensions in this folder do not run");
  expect(box.buttons).toEqual(["Open folder", "Cancel"]);
  expect(box.cancelId).toBe(1);
  await page.waitForTimeout(500);
  expect((await projects()).some((item) => item.workspace === other)).toBe(false);

  // Accepted: the folder opens with its project configuration off.
  await app.evaluate(() => void ((globalThis as unknown as { calls: Calls }).calls.answer = 0));
  await deepLink(linked);
  await expect.poll(async () => (await calls()).boxes.length).toBe(2);
  await expect
    .poll(async () => (await projects()).find((item) => item.workspace === other)?.trust)
    .toBe(false);
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 90000 });
  await page.screenshot({ path: info.outputPath("deep-link-untrusted.png") });

  // A folder already in the sidebar opens as saved, without asking, at the linked chat.
  const thread = (await client.listThreads()).find((item) => item.title === "Link fixture")!;
  await deepLink(`haarness://open?workspace=${encodeURIComponent(workspace)}&session=%20${thread.id}%20`);
  await expect(page.locator(".session-bar")).toContainText("Link fixture", { timeout: 90000 });
  expect((await calls()).boxes.length).toBe(2);
  expect((await projects()).find((item) => item.workspace === workspace)?.trust).toBe(true);

  // A network folder is refused before anything looks at it.
  await deepLink("haarness://open?workspace=" + encodeURIComponent("//server/share"));
  await expect(toast()).toHaveText("This Pengby link could not be opened.");
  expect((await calls()).boxes.length).toBe(2);
  expect(errors).toEqual([]);
});

// Notifications: 16px in from the window's inline end and 16px under the bars
// on screen there, so that no control of a bar is ever covered.

/** The bars that can lie along the window's top, and in Settings the whole pane. */
const BARS =
  ".titlebar, .session-bar, .conversation-find, .conversation-history-notice, .side-chat-header, .dock-tabs, .panel-toolbar, .browser-toolbar, .settings-main";
/** Where the first notification matching `selector` is, once it has come to
 * rest: its top, its gap to the window's inline end (`edge`) and
 * to the close button of Settings (`closeGap`), and each control of a bar it covers. */
const placed = (selector = ".toast") =>
  page.evaluate(
    async ([selector, bars]) => {
      const notice = document.querySelector(`.notifications > ${selector}`);
      if (!notice) return null;
      await Promise.all(notice.getAnimations().map((animation) => animation.finished.catch(() => {})));
      const box = notice.getBoundingClientRect();
      const rtl = document.documentElement.dir === "rtl";
      const gap = (from: { left: number; right: number }) => Math.round(rtl ? box.left - from.left : from.right - box.right);
      const dialog = document.querySelector("dialog.settings[open]");
      const close = dialog?.querySelector(".settings-main > header > .icon-button")?.getBoundingClientRect();
      const shown = (element: Element) => element.checkVisibility({ visibilityProperty: true });
      const under = (rect: DOMRect) =>
        rect.width > 0 && rect.left < box.right && rect.right > box.left && rect.top < box.bottom && rect.bottom > box.top;
      return {
        top: Math.round(box.top),
        bottom: Math.round(box.bottom),
        edge: gap({ left: 0, right: innerWidth }),
        closeGap: close ? Math.round(rtl ? box.left - close.right : close.left - box.right) : null,
        inside: box.left >= 0 && box.top >= 0 && box.right <= innerWidth && box.bottom <= innerHeight,
        covers: [...(dialog ?? document).querySelectorAll(bars)]
          .filter(shown)
          .flatMap((bar) => [...bar.querySelectorAll("button, input")])
          .filter((control) => shown(control) && under(control.getBoundingClientRect()))
          .map((control) => control.getAttribute("aria-label") ?? control.textContent),
      };
    },
    [selector, BARS] as const,
  );
/** The bottom edge of a bar on screen. */
const bottom = async (selector: string) => {
  const box = (await page.locator(selector).filter({ visible: true }).first().boundingBox())!;
  return Math.round(box.y + box.height);
};
/** A toast on any screen: a link to a network folder is refused. */
const notice = async () => {
  await app.evaluate(({ BrowserWindow }) =>
    BrowserWindow.getAllWindows()[0]!.webContents.send("haarness:event", {
      kind: "menu",
      data: { action: "deep-link", url: "haarness://open?workspace=" + encodeURIComponent("//server/share") },
    }),
  );
  await expect(toast()).toHaveText("This Pengby link could not be opened.");
};
/** An error on any screen: the logs cannot be saved inside a file. */
const failure = async () => {
  await app.evaluate(({ BrowserWindow, Menu, dialog }, target) => {
    dialog.showSaveDialog = (async () => ({ canceled: false, filePath: target })) as typeof dialog.showSaveDialog;
    const help = Menu.getApplicationMenu()!.items.find((item) => item.label === "Help")!;
    help.submenu!.items
      .find((item) => item.label.startsWith("Export logs"))!
      .click(undefined, BrowserWindow.getAllWindows()[0], undefined as never);
  }, join(workspace, "README.md", "logs.zip"));
  await expect(page.locator(".error-banner")).toBeVisible({ timeout: 30000 });
};
const dismiss = async () => {
  await page.getByRole("button", { name: "Dismiss error", exact: true }).click();
  await expect(page.locator(".error-banner")).toHaveCount(0);
};
const theme = async (value: "light" | "dark") => {
  await page.evaluate((theme) => window.haarness.preferences({ theme }), value);
  await expect(page.locator("html")).toHaveAttribute("data-theme", value);
};
/** The chat alone: no side panel, no terminal. */
const chatAlone = async () => {
  while (await page.locator(".dock-tab").filter({ visible: true }).count())
    await page.locator(".dock-tab").first().getByRole("button", { name: /^Close .* panel$/ }).click();
  const hide = page.getByRole("button", { name: "Hide side panel", exact: true });
  if (await hide.count()) await hide.click();
  await expect(page.locator(".side-panel")).toBeHidden();
  const terminal = page.getByRole("button", { name: "Hide terminal", exact: true });
  if (await terminal.count()) await terminal.click();
  await expect(page.locator(".terminal-dock")).toHaveCount(0);
};
const openPanel = async (name: string) => {
  const show = page.getByRole("button", { name: "Show side panel", exact: true });
  if (await show.count()) await show.click();
  const launcher = page.getByRole("region", { name: "Open a project panel" });
  if (!(await launcher.count())) await page.locator(".dock-tabs").getByRole("button", { name: "Open panel", exact: true }).click();
  await launcher.getByRole("button", { name: "Open " + name, exact: true }).click();
};

test("a toast on an empty new chat sits right under the title bar, far from the message box in the middle", async ({}, info) => {
  await chatAlone();
  await page.locator(".primary-nav").getByRole("button", { name: "New chat", exact: true }).click();
  await expect(page.locator(".conversation-empty")).toBeVisible();
  await expect(page.locator(".session-bar")).toHaveCount(0);
  for (const value of ["light", "dark"] as const) {
    await theme(value);
    await notice();
    expect(await placed()).toMatchObject({ top: (await bottom(".titlebar")) + 16, edge: 16, covers: [], inside: true });
    // The message box stands in the middle of the window, where the toast once followed it.
    const composer = (await page.locator(".composer-area").boundingBox())!;
    expect(composer.y).toBeGreaterThan(300);
    expect((await placed())!.bottom).toBeLessThan(composer.y - 150);
    await page.screenshot({ path: info.outputPath(`toast-empty-chat-${value}.png`) });
  }
  expect(errors).toEqual([]);
});

test("in a chat a toast sits under its tabs and its search, lets clicks through, and no message box or terminal moves it", async ({}, info) => {
  for (const title of ["Toast neighbour", "Toast corner"]) {
    await client.createThread({ title, provider: "echo", model: "echo-1" });
    await page.locator(".sessions").getByRole("button", { name: title, exact: true }).dblclick();
    await expect(page.locator(".session-bar")).toContainText(title);
  }
  await expect(page.locator(".workspace-tab").filter({ hasText: "Toast neighbour" })).toBeVisible();
  await notice();
  const top = (await bottom(".session-bar")) + 16;
  const resting = { top, edge: 16, covers: [], inside: true };
  expect(await placed()).toMatchObject(resting);
  await page.screenshot({ path: info.outputPath("toast-active-chat-tabs-dark.png") });

  // The bar's own buttons answer while it shows.
  await page.locator(".session-bar").getByRole("button", { name: "Chat actions", exact: true }).click();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.keyboard.press("Escape");

  // A toast has nothing to press: a click on it reaches the control it covers.
  await notice();
  const box = (await toast().boundingBox())!;
  await page.evaluate((rect) => {
    const under = document.createElement("button");
    under.id = "under-toast";
    under.textContent = "Under the toast";
    Object.assign(under.style, { position: "fixed", left: rect.x + "px", top: rect.y + "px", width: rect.width + "px", height: rect.height + "px", zIndex: "1" });
    under.onclick = () => (under.dataset.clicked = "yes");
    document.body.append(under);
  }, box);
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(page.locator("#under-toast")).toHaveAttribute("data-clicked", "yes");
  await page.evaluate(() => document.getElementById("under-toast")?.remove());

  // The same toast stays where it is while the message box grows and the terminal opens.
  await notice();
  const message = page.getByRole("textbox", { name: "Message", exact: true });
  const before = (await page.locator(".composer-area").boundingBox())!.height;
  // A long paste becomes a chip above the text, in a taller message box.
  await message.evaluate((input, text) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", text);
    input.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }));
  }, Array.from({ length: 200 }, (_, line) => "pasted line " + (line + 1)).join("\n"));
  await expect.poll(async () => (await page.locator(".composer-area").boundingBox())!.height).toBeGreaterThan(before);
  expect(await placed()).toMatchObject(resting);
  await page.getByRole("button", { name: "Toggle terminal", exact: true }).click();
  await expect(page.locator(".terminal-dock .xterm-screen")).toBeVisible();
  await notice();
  expect(await placed()).toMatchObject(resting);
  await page.screenshot({ path: info.outputPath("toast-terminal-tall-message-dark.png") });
  await page.locator(".composer").getByRole("button", { name: /^Remove / }).click();
  await expect.poll(async () => (await page.locator(".composer-area").boundingBox())!.height).toBe(before);
  await notice();
  expect(await placed()).toMatchObject(resting);
  await page.screenshot({ path: info.outputPath("toast-terminal-open-dark.png") });
  await page.getByRole("button", { name: "Hide terminal", exact: true }).click();

  // The chat's search is one more bar, with its own close button at the end.
  await message.press("ControlOrMeta+f");
  await expect(page.locator(".conversation-find")).toBeVisible();
  await notice();
  expect(await placed()).toMatchObject({ ...resting, top: (await bottom(".conversation-find")) + 16 });
  await page.keyboard.press("Escape");
  await expect(page.locator(".conversation-find")).toHaveCount(0);
  await notice();
  expect(await placed()).toMatchObject(resting);
  expect(errors).toEqual([]);
});

test("an error keeps the same corner with its Dismiss button in reach, and holds still when a toast under it goes", async ({}, info) => {
  await failure();
  const resting = { top: (await bottom(".session-bar")) + 16, edge: 16, covers: [], inside: true };
  expect(await placed(".error-banner")).toMatchObject(resting);
  await page.screenshot({ path: info.outputPath("toast-error-banner-dark.png") });
  await dismiss();
  // With a toast already up, the error takes the corner and the toast stands under it.
  await notice();
  await failure();
  expect(await placed(".error-banner")).toMatchObject(resting);
  expect((await placed())!.top).toBe((await placed(".error-banner"))!.bottom + 8);
  await expect(toast()).toHaveCount(0, { timeout: 10000 });
  expect(await placed(".error-banner")).toMatchObject(resting);
  await dismiss();
  expect(errors).toEqual([]);
});

test("beside a side panel, an expanded one and a side chat, notifications clear its tabs and its own controls, right to left too", async ({}, info) => {
  await openPanel("Review");
  await expect(page.locator(".review")).toBeVisible();
  const controls = ".side-panel .panel-toolbar";
  await expect(page.locator(".side-panel .review .panel-toolbar, .side-panel .review .empty").first()).toBeVisible();
  const last = async () =>
    (await page.locator(controls).filter({ visible: true }).count()) ? bottom(controls) : bottom(".dock-tabs");
  const clear = async (selector?: string) =>
    expect(await placed(selector)).toMatchObject({ top: (await last()) + 16, edge: 16, covers: [], inside: true });
  await notice();
  await clear();
  await page.screenshot({ path: info.outputPath("toast-beside-review-dark.png") });
  await openPanel("Files");
  await expect(page.locator(".explorer .panel-toolbar")).toBeVisible();
  await notice();
  await clear();
  await failure();
  await clear(".error-banner");
  // The panel's controls answer with an error up.
  await page.locator(".explorer .panel-toolbar").getByRole("button", { name: "Refresh file tree", exact: true }).click();
  await dismiss();
  await page.getByRole("button", { name: "Expand side panel", exact: true }).click();
  await expect(page.locator(".chat-pane")).toBeHidden();
  await notice();
  await clear();
  await page.screenshot({ path: info.outputPath("toast-expanded-panel-dark.png") });
  await page.getByRole("button", { name: "Restore side panel", exact: true }).click();

  // Right to left, the side panel and the notifications are both on the left.
  const { translate } = await import("../src/localization");
  const arabic = (key: string) => page.getByRole("button", { name: translate("ar", key), exact: true });
  const arabicNotice = async () => {

    await app.evaluate(({ BrowserWindow }) =>
      BrowserWindow.getAllWindows()[0]!.webContents.send("haarness:event", {
        kind: "menu",
        data: { action: "deep-link", url: "haarness://open?workspace=" + encodeURIComponent("//server/share") },
      }),
    );
    await expect(toast()).toHaveText(translate("ar", "This Pengby link could not be opened."));
  };
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await arabicNotice();
  await clear();
  expect((await toast().boundingBox())!.x).toBe(16);
  await page.screenshot({ path: info.outputPath("toast-beside-files-rtl.png") });
  await arabic("Hide side panel").click();
  await expect(page.locator(".side-panel")).toBeHidden();
  await arabicNotice();
  expect(await placed()).toMatchObject({ top: (await bottom(".session-bar")) + 16, edge: 16, covers: [], inside: true });
  await page.screenshot({ path: info.outputPath("toast-arabic-rtl-dark.png") });
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");
  await chatAlone();

  await page.getByRole("textbox", { name: "Message", exact: true }).press("ControlOrMeta+Shift+j");
  await expect(page.locator(".side-chat-header")).toBeVisible();
  await notice();
  expect(await placed()).toMatchObject({ top: (await bottom(".side-chat-header")) + 16, edge: 16, covers: [], inside: true });
  await page.locator(".side-chat-header .side-chat-hide").click();
  await expect(page.locator(".side-chat-header")).toHaveCount(0);
  expect(errors).toEqual([]);
});

test("beside the browser notifications sit over the chat, and over an expanded browser they clear its address bar", async ({}, info) => {
  const site = createServer((_, response) => {
    response.setHeader("content-type", "text/html");
    response.end("<!doctype html><title>Beside</title><body style='background:#edf2ff'><h1>A page</h1>");
  });
  await new Promise<void>((done) => site.listen(0, "127.0.0.1", done));
  const address = site.address() as AddressInfo;
  await openPanel("Browser");
  await page.getByRole("textbox", { name: "Browser address" }).fill(`http://127.0.0.1:${address.port}/`);
  await page.getByRole("button", { name: "Go", exact: true }).click();
  const viewport = page.locator(".browser-viewport");
  const end = () => page.evaluate(() => parseFloat(document.documentElement.style.getPropertyValue("--native-inline-end")) || 0);
  /** Whether the native page, which draws over the whole window, is on screen. */
  const pageShown = () =>
    app.evaluate(({ BrowserWindow }) =>
      BrowserWindow.getAllWindows()[0]!.contentView.children.some((view) => view.getVisible() && view.getBounds().width > 0),
    );
  await expect.poll(end, { timeout: 30000 }).toBeGreaterThan(300);
  await expect(page.locator(".browser-tab.active")).toContainText("Beside");
  await expect.poll(pageShown).toBe(true);
  await notice();
  const beside = (await placed())!;
  const left = (await viewport.boundingBox())!.x;
  expect(beside).toMatchObject({ top: (await bottom(".session-bar")) + 16, covers: [], inside: true });
  expect(Math.round(1500 - beside.edge)).toBe(Math.round(left) - 16);
  // Nothing of it is under the native page, so the page stays live.
  expect(await pageShown()).toBe(true);

  await page.getByRole("button", { name: "Expand side panel", exact: true }).click();
  await expect(page.locator(".chat-pane")).toBeHidden();
  await expect.poll(end).toBe(0);
  await notice();
  expect(await placed()).toMatchObject({ top: (await bottom(".browser-toolbar")) + 16, edge: 16, covers: [], inside: true });
  // There it lies over the page, which steps back for as long as it shows.
  await expect.poll(pageShown).toBe(false);
  await page.screenshot({ path: info.outputPath("toast-expanded-browser-dark.png") });
  await expect(toast()).toHaveCount(0, { timeout: 10000 });
  await expect.poll(pageShown).toBe(true);
  await page.getByRole("button", { name: "Restore side panel", exact: true }).click();

  // Turned right to left with the page open, they move to the browser's other side.
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await expect
    .poll(async () => {
      const box = (await viewport.boundingBox())!;
      return box.x < 100 && Math.round(box.x + box.width) === (await end());
    })
    .toBe(true);
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");
  await chatAlone();
  site.closeAllConnections();
  await new Promise((done) => site.close(done));
  expect(errors).toEqual([]);
});

test("in Settings notifications sit in the title row, beside the close button and off every control, at every window size", async ({}, info) => {
  await page.locator(".sidebar-footer").getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  const close = settings.getByRole("button", { name: "Close settings", exact: true });
  // Its pane starts with a button at the corner, right under the title row.
  await settings.getByRole("button", { name: "Providers", exact: true }).click();
  await expect(settings.getByRole("button", { name: "Connect a provider", exact: true })).toBeVisible();
  for (const [width, height] of [[900, 700], [1200, 800], [1440, 900], [1500, 950]] as const) {
    await page.setViewportSize({ width, height });
    await expect(close).toBeVisible();
    const resting = { closeGap: 8, covers: [], inside: true };
    const header = (await settings.locator(".settings-main > header").boundingBox())!;
    const inRow = async (selector?: string) => {
      const place = (await placed(selector))!;
      expect(place, `${width}x${height}`).toMatchObject(resting);
      expect(place.top).toBeGreaterThan(header.y);
      expect(place.bottom).toBeLessThanOrEqual(Math.round(header.y + header.height));
    };
    await notice();
    await inRow();
    await page.screenshot({ path: info.outputPath(`toast-settings-dialog-${width}.png`) });
    await failure();
    await inRow(".error-banner");
    await dismiss();
  }
  // The close button answers with a toast and an error up.
  await notice();
  await failure();
  await close.click();
  await expect(settings).toHaveCount(0);
  // The error comes back to the window, where its Dismiss is as near.
  expect(await placed(".error-banner")).toMatchObject({ top: (await bottom(".session-bar")) + 16, edge: 16, covers: [] });
  await dismiss();
  expect(errors).toEqual([]);
});

test("in a narrow chat notifications clear the row that restores an archived chat, as they do the one that redoes a turn", async ({}, info) => {
  await client.createThread({ title: "Toast shelf", provider: "echo", model: "echo-1" });
  await page.locator(".sessions").getByRole("button", { name: "Toast shelf", exact: true }).dblclick();
  await expect(page.locator(".session-bar")).toContainText("Toast shelf");
  await page.setViewportSize({ width: 900, height: 700 });
  await page.locator(".session-bar").getByRole("button", { name: "Chat actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Archive", exact: true }).click();
  const row = page.locator(".conversation-history-notice");
  await expect(row).toContainText("This chat is archived.");
  await notice();
  await failure();
  for (const selector of [".toast", ".error-banner"])
    expect(await placed(selector)).toMatchObject({ edge: 16, covers: [], inside: true });
  expect((await placed(".error-banner"))!.top).toBe((await bottom(".conversation-history-notice")) + 16);
  await page.screenshot({ path: info.outputPath("toast-archived-chat-dark.png") });
  await row.getByRole("button", { name: "Restore", exact: true }).click();
  await expect(row).toHaveCount(0);
  // Another action puts the last error away by itself.
  await expect(page.locator(".error-banner")).toHaveCount(0);
  await page.setViewportSize({ width: 1500, height: 950 });
  expect(errors).toEqual([]);
});

test("in a narrow window, where the side panel covers the chat, notifications keep inside it and clear the panel's bars", async ({}, info) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await notice();
  expect(await placed()).toMatchObject({ top: (await bottom(".session-bar")) + 16, edge: 16, covers: [], inside: true });
  await page.setViewportSize({ width: 700, height: 640 });
  await openPanel("Files");
  await expect(page.locator(".workbench")).toHaveClass(/dock-over/);
  await expect(page.locator(".explorer .panel-toolbar")).toBeVisible();
  await notice();
  await failure();
  for (const selector of [".toast", ".error-banner"])
    expect(await placed(selector)).toMatchObject({ edge: 16, covers: [], inside: true });
  expect((await placed(".error-banner"))!.top).toBe((await bottom(".explorer .panel-toolbar")) + 16);
  await page.screenshot({ path: info.outputPath("toast-narrow-window.png") });
  await dismiss();
  await page.setViewportSize({ width: 1500, height: 950 });
  await chatAlone();
  expect(errors).toEqual([]);
});
