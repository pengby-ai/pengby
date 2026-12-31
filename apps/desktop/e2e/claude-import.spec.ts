import { test, expect } from "@playwright/test";
import { mkdir, readFile, readdir, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";

/*
 * A chat brought over from Claude Code, whose folder here is one the test
 * makes up, and a project opened in other apps of this computer.
 * HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

let desktop: DesktopApp;
const box = () => desktop.page.locator(".composer textarea");

const said = (uuid: string, parentUuid: string | null, cwd: string, text: string, more: object = {}) => ({
  type: "user", uuid, parentUuid, cwd, gitBranch: "main", timestamp: "2026-05-01T09:00:00.000Z", message: { role: "user", content: text }, ...more,
});
const reply = (uuid: string, parentUuid: string, content: object[]) => ({
  type: "assistant", uuid, parentUuid, timestamp: "2026-05-01T09:01:00.000Z", message: { role: "assistant", id: "m-" + uuid, model: "claude-x", content },
});
async function claudeChat(root: string, folder: string, session: string, records: object[]) {
  await mkdir(join(root, folder), { recursive: true });
  await writeFile(join(root, folder, session + ".jsonl"), records.map((record) => JSON.stringify(record)).join("\n") + "\n");
}

test.beforeAll(async () => {
  test.setTimeout(300_000);
  desktop = await startDesktopApp("claude-import", {
    project: "harbour",
    files: { "src/lights.ts": "export const lit = false;\n" },
    env: (temporary) => ({ CLAUDE_CONFIG_DIR: join(temporary, "claude") }),
    lines: [{ when: /harbour lights/i, title: "Dusk", say: "Each lamp turns on by itself at dusk. The north pier waits for the keeper." }],
  });
  await desktop.look("dark");
});
test.afterAll(() => desktop?.stop());

test("a chat of Claude Code goes on in Pengby, once, and its file is left as it was", async () => {
  test.setTimeout(240_000);
  const { page, workspace, temporary } = desktop;
  const root = join(temporary, "claude", "projects");
  await claudeChat(root, "-harbour", "aaaa1111", [
    said("u1", null, workspace, "Why does the north pier stay dark?"),
    reply("a2", "u1", [{ type: "tool_use", id: "c1", name: "Read", input: { file_path: join(workspace, "src/lights.ts") } }]),
    { type: "user", uuid: "u3", parentUuid: "a2", timestamp: "2026-05-01T09:02:00.000Z", message: { role: "user", content: [{ type: "tool_result", tool_use_id: "c1", content: "export const lit = false;" }] } },
    reply("a4", "u3", [{ type: "text", text: "Its lamp is **off** in `src/lights.ts`. The keeper turns it on by hand." }]),
    said("u5", "a4", workspace, "Could it turn on by itself?"),
    reply("a6", "u5", [{ type: "text", text: "Yes: read the tide clock and switch it at dusk." }]),
  ]);
  await claudeChat(root, "-harbour", "aaaa2222", [said("u1", null, workspace, "Write down the opening hours of the fish market")]);
  await claudeChat(root, "-boats", "bbbb1111", [said("u1", null, "/work/boats", "Paint the ferry blue", { gitBranch: "paint" }), reply("a2", "u1", [{ type: "text", text: "It is blue." }])]);
  const files = async () => {
    const out: unknown[] = [];
    for (const folder of await readdir(root))
      for (const file of await readdir(join(root, folder))) {
        const path = join(root, folder, file);
        out.push([folder, file, (await stat(path)).mtimeMs, await readFile(path, "utf8")]);
      }
    return out;
  };
  const before = await files();
  await page.getByRole("button", { name: "Project list options" }).click({ force: true });
  await page.getByRole("menuitem", { name: "Claude Code chat…" }).click();
  const dialog = page.getByRole("dialog", { name: "Import from Claude Code" });
  const rows = dialog.locator(".claude-import-row");
  await expect(rows).toHaveCount(2);
  await desktop.shot("claude-import-dark.png");
  await dialog.getByRole("radio", { name: "Other projects" }).click();
  await expect(rows).toHaveText([/Paint the ferry blue/]);
  await dialog.getByRole("radio", { name: "This project" }).click();
  await dialog.getByRole("searchbox").fill("ferry");
  await expect(rows).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Look in other projects" })).toBeVisible();
  await dialog.getByRole("searchbox").fill("north pier");
  await rows.first().click();
  await expect(dialog).toHaveCount(0, { timeout: 30_000 });
  await expect(page.locator(".message.user").first()).toContainText("Why does the north pier stay dark?");
  await expect(page.locator(".transcript")).toContainText("The keeper turns it on by hand.");
  await desktop.shot("claude-imported-dark.png");
  await box().fill("What about the harbour lights?");
  await box().press("Enter");
  await desktop.settled();
  await expect(page.locator(".transcript")).toContainText("The north pier waits for the keeper.");
  const chats = () => desktop.client.listThreads().then((items) => items.filter((item) => item.title?.startsWith("Why does the north pier")).length);
  expect(await chats()).toBe(1);
  await page.getByRole("button", { name: "Project list options" }).click({ force: true });
  await page.getByRole("menuitem", { name: "Claude Code chat…" }).click();
  await expect(rows.filter({ hasText: "north pier" })).toContainText("Already here");
  await rows.filter({ hasText: "north pier" }).click();
  await expect(dialog).toHaveCount(0, { timeout: 30_000 });
  await expect(page.locator(".transcript")).toContainText("The north pier waits for the keeper.");
  expect(await chats()).toBe(1);
  expect(await files()).toEqual(before);
  expect(desktop.errors).toEqual([]);
});

test("a project and its files open in the apps of this computer", async () => {
  const { page } = desktop;
  await page.locator(".project-list").getByRole("button", { name: "Project options for harbour" }).first().click({ force: true });
  const item = page.getByRole("menuitem", { name: "Open in…" });
  await expect(item).toBeVisible();
  await item.hover();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("menuitem", { name: /^(Reveal in Finder|Show in)/ })).toBeVisible();
  await desktop.shot("open-in-dark.png");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
});
