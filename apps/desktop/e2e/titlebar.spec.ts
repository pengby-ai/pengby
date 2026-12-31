import { expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { mkdirSync, renameSync } from "node:fs";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { fakeGh } from "./fixtures/fake-remote";

/*
 * The title bar at its fullest in a narrow window: a project with a long
 * name, open in a worktree on a long branch with a pull request (a stand-in
 * for gh answers), and work in the background. HAARNESS_SHOTS=<folder> keeps
 * pictures there.
 */
const PROJECT = "harbour-arrivals-and-departures-planner";
const WORKTREE = "stable-order-for-ships-that-arrive-together";
const BRANCH = "ada/keep-arrivals-in-the-order-they-were-seen";
let desktop: DesktopApp;

const git = (folder: string, ...args: string[]) =>
  execFileSync("git", ["-c", "user.name=Ada", "-c", "user.email=ada@example.invalid", ...args], { cwd: folder, stdio: "ignore" });

test.beforeAll(async () => {
  test.setTimeout(240_000);
  desktop = await startDesktopApp("titlebar", {
    project: WORKTREE,
    env: (temporary) => {
      // The project itself has the files; the folder that opens is a worktree of it.
      const folder = join(temporary, WORKTREE);
      const project = join(temporary, PROJECT);
      renameSync(folder, project);
      git(project, "init", "-q", "-b", "main");
      git(project, "remote", "add", "origin", "https://github.com/acme/harbour.git");
      git(project, "add", ".");
      git(project, "commit", "-qm", "Start");
      git(project, "worktree", "add", "-q", "-b", BRANCH, folder);
      const tools = join(temporary, "tools");
      mkdirSync(tools);
      return {
        PENGBY_GH_BIN: fakeGh(tools, BRANCH, {
          number: 14207, title: "Keep the order of arrivals", state: "OPEN", isDraft: false,
          url: "https://github.com/acme/harbour/pull/14207", headRefName: BRANCH, baseRefName: "main",
          author: { login: "ada", is_bot: false }, reviewDecision: "APPROVED",
          statusCheckRollup: [], updatedAt: "2026-12-30T10:00:00Z", changedFiles: 1, additions: 1, deletions: 0,
          files: [], comments: [], latestReviews: [],
        }),
      };
    },
  });
  desktop.page.setDefaultTimeout(15_000);
});
test.afterAll(async () => {
  test.setTimeout(240_000);
  await desktop?.stop();
});

/** Every item of the bar, from one end to the other. */
const items = () =>
  desktop.page
    .locator(".window-toolbar button, .titlebar-session > *, .titlebar-actions button, .titlebar-divider")
    .evaluateAll((all) =>
      all
        .map((item) => {
          const box = item.getBoundingClientRect();
          return {
            name: item.getAttribute("aria-label") ?? item.getAttribute("class") ?? item.tagName,
            left: box.left,
            right: box.right,
            middle: box.top + box.height / 2,
            height: box.height,
          };
        })
        .sort((a, b) => a.left - b.left),
    );

test("a full title bar keeps its items apart, whole and on one line in a narrow window", async () => {
  test.setTimeout(180_000);
  const { page, client } = desktop;
  // Back and Forward come with a second chat to go between.
  await desktop.open("Tides");
  const chat = await desktop.open("Arrivals");
  await client.startTurn(chat, {
    requestId: crypto.randomUUID(),
    text: '!tool bash {"command":"sleep 300","run_in_background":true}',
  });
  await expect(page.locator(".titlebar .checkout-badge")).toBeVisible();
  await expect(page.locator(".pull-badge")).toContainText("#14207");
  await expect(page.locator(".background-pill")).toBeVisible();
  const caption = page.locator(".titlebar-caption");
  await expect(caption).toHaveText(PROJECT);
  const width = (selector: string) => page.locator(selector).evaluate((item) => item.getBoundingClientRect().width);
  const icon = await width(".titlebar-session > svg");
  const apart = async (state: string) => {
    const window = await page.evaluate(() => innerWidth);
    const bar = (await page.locator(".titlebar").boundingBox())!;
    const all = await items();
    // The toggle, Back, Forward, icon, name, worktree, branch, pull request,
    // background, Remote access, Terminal, divider, side panel.
    expect(all.length, state).toBe(13);
    for (const [index, item] of all.entries()) {
      expect(Math.abs(item.middle - (bar.y + bar.height / 2)), `${state}: ${item.name} is off the line`).toBeLessThanOrEqual(1);
      expect(item.height, `${state}: ${item.name} is taller than the bar`).toBeLessThanOrEqual(bar.height);
      if (index) expect(item.left - all[index - 1].right, `${state}: ${all[index - 1].name} and ${item.name}`).toBeGreaterThanOrEqual(0);
    }
    expect(all.at(-1)!.right, `${state}: the bar runs out of the window`).toBeLessThanOrEqual(window);
    expect(await width(".titlebar-session > svg"), `${state}: the icon is squeezed`).toBeCloseTo(icon, 0);
    // A name that is cut ends in an ellipsis, and never loses all of itself.
    expect(await width(".titlebar-caption"), `${state}: no room for the name`).toBeGreaterThanOrEqual(48);
    for (const cut of await page.locator(".titlebar-session > span, .titlebar-session .branch-pill").evaluateAll((names) =>
      names.map((name) => name.getBoundingClientRect().width),
    )) expect(cut, state).toBeGreaterThanOrEqual(32);
  };
  const resize = async (to: number) => {
    await page.setViewportSize({ width: to, height: 700 });
    await desktop.settled();
  };
  const sidebar = page.locator(".sidebar");
  for (const language of ["en", "de", "th", "ar"]) {
    await page.evaluate((language) => window.haarness.preferences({ language }), language);
    await expect(page.locator("html")).toHaveAttribute("lang", language);
    for (const to of [1280, 960, 900]) {
      await resize(to);
      await apart(`${language}, ${to}`);
    }
  }
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await resize(960);
  await desktop.shot("titlebar-960px.png");
  // The project's name is the last to shorten.
  expect(await width(".titlebar-caption")).toBeGreaterThan(await width(".titlebar .checkout-badge"));
  // The sidebar at its widest leaves the bar the least.
  for (let i = 0; i < 3; i++) await page.getByRole("separator", { name: "Resize sidebar" }).press("Shift+ArrowRight");
  await expect.poll(async () => Math.round((await sidebar.boundingBox())!.width)).toBeGreaterThanOrEqual(359);
  for (const to of [960, 900]) {
    await resize(to);
    await apart(`widest sidebar, ${to}`);
  }
  expect(desktop.errors).toEqual([]);
});
