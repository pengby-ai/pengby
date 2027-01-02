import { test, expect, type Locator } from "@playwright/test";
import { existsSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { writeEngine } from "./fixtures/mock-engine.mjs";

/*
 * The foot of a subagent's own chat: a message box that says who works there
 * while the work can take a word in, and otherwise a slim bar that says it,
 * with Stop or Continue. The engines are stand-ins (fixtures/mock-engine.mjs).
 * HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

let desktop: DesktopApp;
let release: () => void = () => {};
let held: Promise<void>;
const hold = () => (held = new Promise<void>((done) => (release = done)));
/** Lets a stand-in engine that holds go on. */
const go = () => join(desktop.temporary, "release");

const box = () => desktop.page.getByRole("textbox", { name: "Message", exact: true });
const steering = () => desktop.page.getByRole("textbox", { name: "Message this subagent", exact: true });
const bar = () => desktop.page.locator(".subagent-bar");
const who = (within: Locator) => within.locator(".subagent-identity");
const button = (name: string, within?: Locator) => (within ?? desktop.page).getByRole("button", { name, exact: true });
const task = (title: string) => desktop.page.locator(".agent-task-row", { hasText: title });

/** Sends `words` in the chat shown and opens the subagent it starts. */
async function delegate(words: string, title: string) {
  const before = await task(title).count();
  await box().fill(words);
  await box().press("Enter");
  const row = task(title).nth(before).locator("[data-child-id]");
  await expect(row).toBeEnabled({ timeout: 60_000 });
  const id = (await row.getAttribute("data-child-id"))!;
  await row.click();
  await expect(button("Back to parent chat")).toBeVisible();
  return id;
}
const back = () => button("Back to parent chat").click();
/** Everything in the row stays in the row, whole or cut with an ellipsis. */
async function oneRow(row: Locator) {
  const fit = await row.evaluate((element) => {
    const outer = element.getBoundingClientRect();
    return {
      height: outer.height,
      spills: [...element.querySelectorAll<HTMLElement>("button, .subagent-identity, .subagent-state")]
        .filter((part) => {
          const inner = part.getBoundingClientRect();
          return inner.left < outer.left - 1 || inner.right > outer.right + 1 || inner.top < outer.top - 1 || inner.bottom > outer.bottom + 1;
        })
        .map((part) => part.className || part.tagName),
      centres: [...element.children].filter((part) => getComputedStyle(part).position !== "absolute").map((part) => {
        const inner = part.getBoundingClientRect();
        return Math.abs((inner.top + inner.bottom) / 2 - (outer.top + outer.bottom) / 2);
      }),
    };
  });
  expect(fit.spills).toEqual([]);
  expect(Math.max(...fit.centres)).toBeLessThan(1.5);
  return fit.height;
}

test.beforeAll(async () => {
  test.setTimeout(300_000);
  hold();
  const hand = (engine: string, prompt: string, description: string, more: object = {}) => ({
    name: "delegate_harness",
    arguments: { engine, prompt, description, ...more },
  });
  desktop = await startDesktopApp("subagent-view", {
    project: "harbour",
    models: ["gpt-6.1-sol"],
    config: '\n[permissions]\ntask="allow"\ndelegate_harness="allow"\n',
    files: {
      ".pengby/agents/explore.md":
        "---\ndescription: Looks around the harbour\nmode: subagent\nmodel: house/gpt-6.1-sol\nvariant: high\n---\nLook around and report.\n",
    },
    env: (temporary) => {
      for (const [name, kind] of [["claude", "claude"], ["agy", "acp"]] as const) writeEngine(join(temporary, name), kind);
      return {
        PENGBY_CLAUDE_CODE_PATH: join(temporary, "claude"),
        PENGBY_ANTIGRAVITY_PATH: join(temporary, "agy"),
        MOCK_ENGINE_RELEASE: join(temporary, "release"),
        MOCK_ENGINE_LEVELS: "low high xhigh",
      };
    },
    lines: [
      { when: /Look over the buoys one by one/, title: "Buoys", say: "All twelve buoys answer. The third one drifts a little to the east.", until: () => held },
      {
        when: /send a scout/i,
        title: "Harbour round",
        call: { name: "task", arguments: { agent: "explore", description: "Look over the buoys", prompt: "Look over the buoys one by one" } },
        say: "The scout is back.",
      },
      {
        when: /have Antigravity test/i,
        title: "Harbour round",
        call: hand("antigravity", "Run the tests of the lights and hold until they end.", "Test the lights", { model: "neon", effort: "xhigh" }),
        say: "The lights were tested.",
      },
      {
        when: /have Claude Code mend/i,
        title: "Harbour round",
        call: hand("claude-code", "Mend the tide table", "Mend the tide table", { model: "opus", effort: "low" }),
        say: "The tide table is mended.",
      },
    ],
  });
  for (const id of ["claude-code", "antigravity"]) {
    await desktop.client.updateEngine(id, { enabled: true, direct: true, delegate: true });
    await desktop.client.probeEngine(id, {});
  }
  await desktop.look("dark");
  // The stand-ins ask first or plan; they have no mode for Auto.
  await desktop.client.setApprovalMode(await desktop.open("Harbour round"), { mode: "review" });
});
test.afterAll(async () => {
  release();
  if (desktop) await writeFile(go(), "").catch(() => {});
  await desktop?.stop();
});

test("a subagent that takes messages has a box that says who works there", async () => {
  test.setTimeout(240_000);
  const { page, client } = desktop;
  const child = await delegate("Please send a scout", "Look over the buoys");
  await expect(steering()).toBeEditable();
  await expect(steering()).toHaveAttribute("placeholder", "Steer this subagent…");
  await expect(bar()).toHaveCount(0);
  const footer = page.locator(".composer footer");
  await expect(who(footer)).toHaveText(/^explore\s*GPT-6\.1 Sol\s*high$/);
  await expect(who(footer)).toHaveAttribute("title", "explore · GPT-6.1 Sol · high");
  // Told, not offered: nothing in it opens or can be pressed.
  await expect(who(footer).locator("button, select, [role='combobox'], [tabindex]")).toHaveCount(0);
  await expect(page.locator(".composer").getByRole("combobox")).toHaveCount(0);
  await expect(page.locator(".dictation-button")).toHaveCount(0);
  await expect(button("Stop response")).toBeVisible();
  await oneRow(footer);
  await desktop.shot("subagent-steerable-dark.png");
  await desktop.look("light");
  await desktop.shot("subagent-steerable-light.png");
  await desktop.look("dark");

  await steering().fill("Skip the third buoy");
  await expect(button("Send message")).toBeEnabled();
  await steering().press("Enter");
  await expect(steering()).toHaveValue("");
  await expect.poll(async () => JSON.stringify(await client.listItems(child))).toContain("Skip the third buoy");
  await expect(button("Stop response")).toBeVisible();
});

test("one of Pengby's own that is done says who did it, and takes no message", async () => {
  release();
  await desktop.settled();
  await expect(steering()).toHaveCount(0);
  await expect(desktop.page.locator(".composer textarea")).toHaveCount(0);
  await expect(bar()).toHaveAttribute("data-state", "completed");
  await expect(bar().locator(".subagent-state")).toHaveText("Completed");
  await expect(who(bar())).toHaveAttribute("title", "explore · GPT-6.1 Sol · high");
  await expect(bar().getByRole("button")).toHaveCount(0);
  expect(await oneRow(bar())).toBeLessThanOrEqual(50);
  await desktop.shot("subagent-finished-native-dark.png");
  await back();
  await expect(box()).toBeEditable();
});

test("Stop in the message box ends the subagent, whose chat says so", async () => {
  hold();
  await delegate("Now send a scout again", "Look over the buoys");
  await expect(steering()).toBeEditable();
  await button("Stop response").click();
  await expect(bar()).toHaveAttribute("data-state", "stopped");
  await expect(bar().locator(".subagent-state")).toHaveText("Stopped");
  await expect(steering()).toHaveCount(0);
  release();
  await desktop.settled();
  await back();
});

test("an engine that takes no message while it works has a bar with Stop, and no box", async () => {
  test.setTimeout(240_000);
  const { page, client } = desktop;
  const child = await delegate("Please have Antigravity test the lights", "Test the lights");
  await expect.poll(async () => (await client.getThread(child)).capabilities?.steer ?? false).toBe(false);
  await expect(bar()).toHaveAttribute("data-state", "running");
  await expect(page.locator("textarea:visible")).toHaveCount(0);
  await expect(who(bar())).toHaveAttribute("title", "Antigravity · Neon · xhigh");
  await expect(who(bar()).locator(".engine-mark")).toHaveText("A");
  await expect(bar().locator(".subagent-state")).toHaveText("Running");
  await expect(bar().locator(".subagent-step")).toContainText("npm test");
  expect(await oneRow(bar())).toBeLessThanOrEqual(50);
  await desktop.shot("subagent-nonsteerable-running-dark.png");

  // What was given is told after a reload too, when no report says it again.
  await page.reload();
  await expect(bar()).toHaveAttribute("data-state", "running", { timeout: 60_000 });
  await expect(who(bar())).toHaveAttribute("title", "Antigravity · Neon · xhigh");

  await button("Stop", bar()).click();
  await expect(bar()).toHaveAttribute("data-state", "stopped");
  await expect(button("Stop", bar())).toHaveCount(0);
  await desktop.settled();
  expect((await client.activeTurns()).length).toBe(0);
  expect(existsSync(go())).toBe(false);
  await back();
});

test("Escape stops it from the chat, but not from another field", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  await delegate("Once more, have Antigravity test the lights", "Test the lights");
  await expect(bar()).toHaveAttribute("data-state", "running");
  // Find has the key first: it closes, and the work goes on.
  await page.keyboard.press("ControlOrMeta+f");
  await expect(page.locator(".conversation-find input")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator(".conversation-find")).toHaveCount(0);
  await expect(bar()).toHaveAttribute("data-state", "running");
  await page.keyboard.press("Escape");
  await expect(bar()).toHaveAttribute("data-state", "stopped");
  await desktop.settled();
  await back();
});

test("an engine's finished work goes on as a chat of its own from its bar", async () => {
  test.setTimeout(240_000);
  const { page, client } = desktop;
  const child = await delegate("Please have Claude Code mend the tide table", "Mend the tide table");
  await expect(bar()).toHaveAttribute("data-state", "completed");
  await desktop.settled();
  await expect(page.locator(".composer textarea")).toHaveCount(0);
  await expect(who(bar())).toHaveAttribute("title", "Claude Code · Opus 5.6 · low");
  await expect(who(bar()).locator(".engine-mark")).toHaveText("CC");
  const go = button("Continue in Claude Code", bar());
  await expect(go).toBeVisible();
  expect(await oneRow(bar())).toBeLessThanOrEqual(50);
  await desktop.shot("subagent-finished-promotable-dark.png");

  // After a reload the same is read from the parent's transcript.
  await page.reload();
  await expect(who(bar())).toHaveAttribute("title", "Claude Code · Opus 5.6 · low", { timeout: 60_000 });
  await expect(bar()).toHaveAttribute("data-state", "completed");

  // In Arabic the row runs from the right; names keep their own direction.
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await expect(bar().getByRole("button")).toHaveText("المتابعة في Claude Code");
  await oneRow(bar());
  const [mark, action] = await Promise.all([who(bar()).locator(".engine-mark").boundingBox(), bar().getByRole("button").boundingBox()]);
  expect(mark!.x).toBeGreaterThan(action!.x + action!.width);
  await desktop.shot("subagent-arabic-rtl-dark.png");
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");

  // Narrow, the names give way and the button stays whole.
  await page.setViewportSize({ width: 640, height: 700 });
  await expect(go).toBeVisible();
  await oneRow(bar());
  expect(await go.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
  // What has no room is left out whole: no part in sight is cut.
  const parts = await who(bar()).evaluate((element) => {
    const line = element.getBoundingClientRect();
    return [...element.children]
      .filter((part) => part.getBoundingClientRect().top < line.bottom)
      .map((part) => ({ text: part.textContent, cut: [part, ...part.querySelectorAll("*")].some((item) => item.scrollWidth > item.clientWidth + 1 && getComputedStyle(item).display !== "inline") }));
  });
  expect(parts[0]!.text).toContain("Claude Code");
  expect(parts.filter((part) => part.cut)).toEqual([]);
  await desktop.shot("subagent-narrow-dark.png");
  await page.setViewportSize({ width: 1280, height: 900 });

  await go.click();
  await expect(box()).toBeEditable();
  await expect(box()).toBeFocused();
  await expect(bar()).toHaveCount(0);
  expect((await client.getThread(child)).isSubagent).toBe(false);
  await box().fill("Now the winter table");
  await box().press("Enter");
  await expect(page.locator(".transcript")).toContainText("Claude stand-in heard: Now the winter table");
  await desktop.settled();
  expect(desktop.errors).toEqual([]);
});
