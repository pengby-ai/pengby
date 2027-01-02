import { test, expect } from "@playwright/test";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { readWork, type Work } from "./fixtures/main-process";

/*
 * Chats at work: a word to a subagent, an approval from the menu bar, the
 * computer kept awake, and the question before quitting.
 * HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

let desktop: DesktopApp;
let release: () => void = () => {};
let held = new Promise<void>((done) => (release = done));
const box = () => desktop.page.locator(".composer textarea");

test.beforeAll(async () => {
  test.setTimeout(300_000);
  desktop = await startDesktopApp("chats-at-work", {
    project: "harbour",
    config: '\n[permissions]\nbash="ask"\n',
    lines: [
      { when: /Check the buoys one by one/, title: "Buoys", say: "All buoys answer.", until: () => held },
      {
        when: /ask a helper/i,
        title: "Helper",
        call: { name: "task", arguments: { agent: "general", description: "Check the buoys", prompt: "Check the buoys one by one" } },
        say: "The helper is done.",
      },
      { when: /switch the lights/i, title: "Lights", call: { name: "bash", arguments: { command: "node lights.js --on" } }, say: "The lights are on." },
      { when: /keep watch/i, title: "Watch", say: "Watched.", until: () => held },
    ],
  });
  await desktop.look("dark");
});
test.afterAll(async () => {
  release();
  await desktop?.stop();
});

test("a subagent at work can be written to, and one that is done cannot", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  await desktop.open("Helpers");
  await box().fill("Please ask a helper");
  await box().press("Enter");
  const task = page.locator("[data-child-id]").first();
  await task.click();
  const composer = page.getByRole("textbox", { name: "Message this subagent", exact: true });
  await expect(composer).toBeEditable();
  await expect(page.locator(".dictation-button")).toHaveCount(0);
  await composer.fill("Skip the third buoy");
  await desktop.shot("subagent-composer-dark.png");
  await composer.press("Enter");
  await expect(composer).toHaveValue("");
  const parent = (await desktop.client.listThreads()).find((item) => item.title === "Helpers")!;
  const child = (await desktop.client.listThreads()).find((item) => item.parentId === parent.id)!;
  await expect
    .poll(async () => JSON.stringify(await desktop.client.listItems(child.id)))
    .toContain("Skip the third buoy");
  await expect.poll(() => readWork(desktop, (it) => it.awake())).toBe(true);
  release();
  await desktop.settled();
  await expect(composer).toHaveCount(0);
  await expect.poll(() => readWork(desktop, (it) => it.awake())).toBe(false);
  await page.getByRole("button", { name: "Back to parent chat", exact: true }).click();
  await expect(box()).toBeEditable();
});

test("an approval is answered from the menu bar's panel", async () => {
  test.setTimeout(240_000);
  const { page, app } = desktop;
  // Auto would answer it before the person sees it.
  await desktop.client.setApprovalMode(await desktop.open("Lights"), { mode: "review" });
  await box().fill("Switch the lights on");
  await box().press("Enter");
  await expect(page.getByRole("button", { name: "Allow once", exact: true })).toBeVisible({ timeout: 60_000 });
  await page.evaluate(() => window.haarness.preferences({ menuBar: true }));
  const opened = app.waitForEvent("window");
  await readWork(desktop, (it) => it.tray.toggle());
  const tray = await opened;
  const request = tray.locator(".tray-request");
  await expect(request).toContainText("node lights.js --on");
  await expect(request).toContainText("Lights");
  // Listed once: it waits, so it is not at work as well.
  await expect(tray.locator(".tray-working")).toHaveCount(0);
  await tray.waitForTimeout(300);
  if (process.env.HAARNESS_SHOTS) await tray.screenshot({ path: join(process.env.HAARNESS_SHOTS, "tray-dark.png"), omitBackground: true });
  await request.getByRole("button", { name: "Allow once", exact: true }).click();
  await expect(request).toHaveCount(0);
  await desktop.settled();
  const thread = (await desktop.client.listThreads()).find((item) => item.title === "Lights")!;
  expect((await desktop.client.listItems(thread.id)).some((item) => item.data.type === "tool_result")).toBe(true);
  await readWork(desktop, (it) => it.tray.dismiss());
});

test("quitting asks first while a chat works, and Keep running keeps it", async () => {
  test.setTimeout(240_000);
  const { app, page } = desktop;
  held = new Promise<void>((done) => (release = done));
  await desktop.open("Watch");
  await box().fill("Keep watch");
  await box().press("Enter");
  await expect.poll(() => readWork(desktop, (it) => it.awake())).toBe(true);
  await app.evaluate(({ app }) => {
    const { signals } = (globalThis as unknown as { haarnessWork: Work }).haarnessWork;
    const asked: number[] = ((globalThis as { askedToQuit?: number[] }).askedToQuit = []);
    signals.ask = async (chats) => (asked.push(chats), false);
    app.quit();
  });
  await expect.poll(() => app.evaluate(() => (globalThis as { askedToQuit?: number[] }).askedToQuit)).toEqual([1]);
  await expect(page.locator(".composer")).toBeVisible();
  await app.evaluate(() => void delete (globalThis as unknown as { haarnessWork: Work }).haarnessWork.signals.ask);
  release();
  await desktop.settled();
});
