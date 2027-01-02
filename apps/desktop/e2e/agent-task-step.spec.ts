import { test, expect, type Locator } from "@playwright/test";
import type { EngineInfo } from "@haarness/sdk";
import { rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { writeEngine } from "./fixtures/mock-engine.mjs";

/*
 * What an agent is doing now stands on the second line of its card, and changes
 * with every step. A long one (a whole command) went to a line of its own with
 * the dot before it, and the card grew and shrank as the steps went by. It is
 * cut short now, and reads whole in its tooltip.
 */
const SHORT = "npm run linting";
const LONG =
  'echo "=== Every caller of the parser, then the tests that cover them ===" && rg --line-number "parseConfig\\(" packages apps && npm test -- --grep config';

let desktop: DesktopApp;
const release = () => join(desktop.temporary, "release");
const card = (title: string) => desktop.page.locator(".agent-task-row", { hasText: title });

test.describe.configure({ mode: "serial" });
test.beforeAll(async () => {
  test.setTimeout(180_000);
  const hand = (description: string, command: string) => ({
    name: "delegate_harness",
    arguments: { engine: "claude-code", description, prompt: `Look into it.\nrun: ${command}` },
  });
  desktop = await startDesktopApp("task-step", {
    project: "orchard",
    lines: [
      { when: /check the style/, call: hand("Check the code style", SHORT), say: "The style is fine.", title: "Code style" },
      { when: /follow the parser/, call: hand("Follow the parser through the code", LONG), say: "Every caller is covered.", title: "The parser" },
    ],
    env: (temporary) => {
      writeEngine(join(temporary, "claude"), "claude");
      return { PENGBY_CLAUDE_CODE_PATH: join(temporary, "claude"), MOCK_ENGINE_RELEASE: join(temporary, "release") };
    },
  });
  const engine = ((await desktop.client.listEngines()) as EngineInfo[]).find((item) => item.name === "Claude Code")!;
  await desktop.client.updateEngine(engine.id, { enabled: true });
});
test.afterAll(async () => {
  if (!desktop) return;
  await writeFile(release(), "").catch(() => {});
  await desktop.stop();
});

/** Hands over work in a chat of its own, and waits until its step shows. */
async function work(chat: string, ask: string, title: string, step: string) {
  const id = await desktop.open(chat);
  await desktop.client.setApprovalMode(id, { mode: "yolo" });
  await desktop.page.locator(".composer textarea").fill(ask);
  await desktop.page.locator(".composer textarea").press("Enter");
  await expect(card(title).locator(".agent-task")).toHaveAttribute("data-status", "running", { timeout: 60_000 });
  await expect(card(title).locator(".agent-task-detail")).toHaveAttribute("title", step);
  return card(title);
}
/** How the second line of a card is laid out. */
const line = (row: Locator) =>
  row.evaluate((element) => {
    const meta = element.querySelector(".agent-task-meta")!;
    const box = meta.getBoundingClientRect();
    const parts = [...meta.children].map((part) => part.getBoundingClientRect());
    const step = meta.querySelector<HTMLElement>(".agent-task-detail > bdi > span")!;
    const first = document.createRange();
    const text = document.createTreeWalker(step, NodeFilter.SHOW_TEXT).nextNode() as Text;
    first.setStart(text, 0);
    first.setEnd(text, 1);
    const shown = step.getBoundingClientRect();
    const start = first.getBoundingClientRect();
    return {
      height: element.querySelector(".agent-task")!.getBoundingClientRect().height,
      /** How far the middles of its parts are apart: a part on another line is a line away. */
      spread: Math.max(...parts.map((part) => part.top + part.height / 2)) - Math.min(...parts.map((part) => part.top + part.height / 2)),
      over: Math.max(0, box.left - Math.min(...parts.map((part) => part.left)), Math.max(...parts.map((part) => part.right)) - box.right),
      cut: step.scrollWidth > step.clientWidth,
      /** The step is cut at its end, so how it starts is always there. */
      starts: start.left >= shown.left - 1 && start.right <= shown.right + 1,
    };
  });

test("a step keeps to its line however long it is, and every card is as tall", async () => {
  test.setTimeout(180_000);
  const { page } = desktop;
  const short = await work("Code style", "@claude-code check the style", "Check the code style", SHORT);
  const plain = await line(short);
  expect(plain).toMatchObject({ cut: false, starts: true, over: 0 });
  expect(plain.spread).toBeLessThan(2);
  await desktop.look("dark");
  await desktop.shot("agent-task-short-step-dark.png");

  const long = await work("The parser", "@claude-code follow the parser", "Follow the parser through the code", LONG);
  const busy = await line(long);
  expect(busy).toMatchObject({ cut: true, starts: true, over: 0 });
  expect(busy.spread).toBeLessThan(2);
  expect(busy.height).toBe(plain.height);
  await desktop.shot("agent-task-long-step-dark.png");
  await desktop.look("light");
  await desktop.shot("agent-task-long-step-light.png");
  await desktop.look("dark");

  // As narrow as a card gets beside open panels: the step gives way, not the line.
  for (const width of [420, 320]) {
    await long.evaluate((element, width) => { (element as HTMLElement).style.width = width + "px"; }, width);
    const narrow = await line(long);
    expect(narrow.spread, `${width}px`).toBeLessThan(2);
    expect(narrow.height, `${width}px`).toBe(plain.height);
    expect(narrow.cut, `${width}px`).toBe(true);
  }
  await long.evaluate((element) => { (element as HTMLElement).style.width = ""; });

  // In a window read from right to left the command still shows how it starts.
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  const mirrored = await line(long);
  expect(mirrored).toMatchObject({ cut: true, starts: true, over: 0 });
  expect(mirrored.spread).toBeLessThan(2);
  expect(mirrored.height).toBe(plain.height);
  await desktop.shot("agent-task-arabic-rtl-dark.png");
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");

  // Done, the card makes room for its button and stays as tall.
  await writeFile(release(), "");
  await expect(long.locator(".agent-task")).toHaveAttribute("data-status", "completed", { timeout: 30_000 });
  await expect(long.locator(".agent-task-room")).toHaveCount(1);
  await expect(long.locator(".agent-task-detail")).toContainText("1 step");
  const done = await line(long);
  expect(done.spread).toBeLessThan(2);
  expect(done.height).toBe(plain.height);
  await rm(release(), { force: true });
  expect(desktop.errors).toEqual([]);
});
