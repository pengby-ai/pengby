import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { playCloud } from "./fixtures/play-cloud";
import { languages } from "../src/localization";
import { IOS_APP_QR } from "../src/renderer/mobile-apps";
import { qrPath } from "../src/renderer/remote-control";

/*
 * Where Desktop leads to the phone app: the card in Settings › Remote access,
 * the row in About, Search, and the dialog that shares a chat. Measured on the
 * real window, against a Pengby Cloud this test plays; store pages are noted,
 * never opened.
 *
 * HAARNESS_SHOTS=<folder> keeps a picture of each.
 */
const store = "https://apps.apple.com/app/pengby/id6824975500";
let desktop: DesktopApp;
let page: Page;
let cloud: Awaited<ReturnType<typeof playCloud>>;

test.beforeAll(async () => {
  test.setTimeout(240_000);
  cloud = await playCloud();
  desktop = await startDesktopApp("mobile-links", {
    project: "orchard",
    env: (temporary) => {
      const account = join(temporary, "account");
      mkdirSync(account, { recursive: true });
      const credentials = join(account, "credentials.json");
      writeFileSync(
        credentials,
        JSON.stringify({
          apiUrl: cloud.url + "/",
          accessToken: "first",
          accessExpiresAt: new Date(Date.now() + 3_600_000).toISOString(),
          refreshToken: "refresh",
        }),
      );
      chmodSync(credentials, 0o600);
      return {
        HAARNESS_CLOUD_CONFIG_DIR: account,
        HAARNESS_CLOUD_API_URL: cloud.url,
        HAARNESS_CLOUD_WEB_ORIGIN: cloud.url,
      };
    },
  });
  page = desktop.page;
  page.setDefaultTimeout(15_000);
  await desktop.app.evaluate(({ shell }) => {
    const opened: string[] = [];
    (globalThis as { opened?: string[] }).opened = opened;
    shell.openExternal = async (url) => void opened.push(url);
  });
  await desktop.look("dark");
});
test.afterAll(async () => {
  test.setTimeout(240_000);
  await desktop?.app.evaluate(({ BrowserWindow }) => {
    for (const window of BrowserWindow.getAllWindows()) window.destroy();
  }).catch(() => {});
  // The shared chat's connector is a process of its own, which outlives the app.
  await desktop?.stop(() => {
    const remote = (...args: string[]) =>
      execFileSync(desktop.env.HAARNESS_BIN, ["--workspace", desktop.workspace, "remote", ...args], { env: desktop.env, encoding: "utf8", timeout: 30_000 });
    for (const item of JSON.parse(remote("status", "--json")).items as { id: string; running: boolean }[])
      if (item.running) remote("disable", item.id);
  });
  cloud?.close();
});

/** The pages handed to the system's browser since last asked. */
const opened = () => desktop.app.evaluate(() => (globalThis as { opened?: string[] }).opened!.splice(0));
const language = async (code: string) => {
  await page.evaluate((language) => window.haarness.preferences({ language }), code);
  await expect(page.locator("html")).toHaveAttribute("lang", code);
};
const openSettings = async (name: string) => {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.locator(".settings-group button", { hasText: new RegExp(`^${name}$`) }).click();
  await expect(page.locator(".settings-main h1")).toHaveText(name);
};
const card = () => page.locator(".phone-app");

/** What is wrong with the card's layout now: nothing, when its words and code
 * stand apart inside it and it ends where the switch above it ends. */
const misplaced = () =>
  page.locator(".settings-main").evaluate((main) => {
    const found: string[] = [];
    const card = main.querySelector<HTMLElement>(".phone-app")!;
    const box = card.getBoundingClientRect();
    const style = getComputedStyle(card);
    const inner = {
      left: box.left + parseFloat(style.borderLeftWidth) + parseFloat(style.paddingLeft),
      right: box.right - parseFloat(style.borderRightWidth) - parseFloat(style.paddingRight),
    };
    const about = card.querySelector(".phone-app-about")!.getBoundingClientRect();
    const figure = card.querySelector(".phone-app-code")!.getBoundingClientRect();
    const code = card.querySelector(".phone-app-code svg")!.getBoundingClientRect();
    const rtl = document.documentElement.dir === "rtl";
    if (code.width !== 148 || code.height !== 148) found.push(`the code is ${code.width} by ${code.height}`);
    if (rtl ? figure.right > about.left - 15 : figure.left < about.right + 15) found.push("the words crowd the code");
    if (Math.abs(rtl ? figure.left - inner.left : figure.right - inner.right) > 0.5) found.push("the code is off the card's end");
    for (const item of card.querySelectorAll<HTMLElement>("h4, p, button, figcaption, .access-card-icon")) {
      const at = item.getBoundingClientRect();
      if (at.left < inner.left - 0.5 || at.right > inner.right + 0.5 || at.top < box.top || at.bottom > box.bottom) found.push("outside the card: " + item.textContent);
      if (item.scrollWidth > item.clientWidth + 1) found.push("cut off: " + item.textContent);
    }
    const content = main.querySelector<HTMLElement>(".settings-content")!;
    if (content.scrollWidth > content.clientWidth) found.push("the page scrolls sideways");
    const edge = main.getBoundingClientRect();
    const end = (at: DOMRect) => Math.round(rtl ? at.left - edge.left : edge.right - at.right);
    const rail = [box, ...[...main.querySelectorAll(".setting-row > :last-child:not(:first-child)")].map((item) => item.getBoundingClientRect())].map(end);
    if (new Set(rail).size !== 1) found.push("the ends differ: " + rail.join(" "));
    return found;
  });

test("Settings › Remote access has the iPhone app, as a button and as a code to scan", async () => {
  await openSettings("Remote access");
  // In sight on the page the title bar's "Remote access settings…" opens.
  await expect(card()).toBeInViewport({ ratio: 1 });
  await expect(card().getByRole("heading", { name: "Pengby for iPhone", exact: true })).toBeVisible();
  await expect(card()).toContainText("Follow chats, review diffs and approve steps from your phone.");
  await expect(card().locator("figcaption")).toHaveText("Scan on iPhone");
  await expect(card().locator(".phone-app-android")).toHaveText("Android·Coming soon");
  // One thing to press: nothing leads to an Android app that is not out.
  await expect(card().getByRole("button")).toHaveCount(1);
  await expect(card().getByRole("link")).toHaveCount(0);
  await card().getByRole("button", { name: "Download on the App Store", exact: true }).click();
  await expect.poll(opened).toEqual([store]);

  // The code is the one the unit tests read, whole, black on white in both
  // themes, with four modules of light around it and each module 4px.
  const code = card().getByRole("img", { name: "QR code for Pengby in the App Store" });
  await expect(code).toHaveAttribute("viewBox", "-4 -4 37 37");
  await expect(code.locator("path")).toHaveAttribute("d", qrPath(IOS_APP_QR));
  // The pictures show the sidebar from its top, wherever the click left it.
  await page.locator(".settings > aside").evaluate((aside) => aside.scrollTo({ top: 0 }));
  for (const theme of ["light", "dark"] as const) {
    await desktop.look(theme);
    expect(await code.evaluate((svg) => ["rect", "path"].map((name) => getComputedStyle(svg.querySelector(name)!).fill))).toEqual(["rgb(255, 255, 255)", "rgb(0, 0, 0)"]);
    expect(await misplaced()).toEqual([]);
    await page.mouse.move(0, 0);
    await desktop.shot(`desktop-remote-mobile-${theme}.png`);
  }
});

test("the card holds in every language, right to left and in the smallest window", async () => {
  for (const size of [{ width: 1280, height: 900 }, { width: 900, height: 640 }]) {
    await page.setViewportSize(size);
    for (const { code } of languages) {
      await language(code);
      expect(await misplaced(), `${code} at ${size.width}`).toEqual([]);
    }
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  await language("ar");
  await desktop.shot("desktop-remote-mobile-rtl.png");
  await language("en");
  await page.keyboard.press("Escape");
});

test("About names the iPhone app in one of its rows", async () => {
  await openSettings("About");
  const row = page.locator('.setting-row[data-setting="Pengby for iPhone"]');
  await expect(row).toContainText("Use Pengby from your iPhone or iPad.");
  await expect(row.locator(".phone-app-android")).toHaveText("Android·Coming soon");
  await expect(row.getByRole("button")).toHaveCount(1);
  await row.getByRole("button", { name: "App Store", exact: true }).click();
  await expect.poll(opened).toEqual([store]);
  const ends = await page.locator(".settings-main").evaluate((main) => {
    const edge = main.getBoundingClientRect().right;
    return [...main.querySelectorAll(".setting-row > :last-child:not(:first-child)")].map((item) => Math.round(edge - item.getBoundingClientRect().right));
  });
  expect(ends.length).toBeGreaterThan(1);
  expect([...new Set(ends)]).toEqual([24]);
  await page.mouse.move(0, 0);
  await desktop.shot("desktop-about-mobile-dark.png");
  await page.keyboard.press("Escape");
});

test("Search and Settings' own search lead to the card", async () => {
  const option = page.getByRole("option", { name: "Get Pengby for iPhone", exact: true });
  const field = page.locator(".palette-field input");
  await page.locator("[data-search-button]").click();
  for (const query of ["ios", "mobile", "phone", "app store", "iphone"]) {
    await field.fill(query);
    await expect(option).toBeVisible();
    // The command stands for the setting it opens.
    await expect(page.getByRole("option", { name: "Pengby for iPhone", exact: true })).toHaveCount(0);
  }
  await expect(page.getByRole("option").first()).toHaveAccessibleName("Get Pengby for iPhone");
  await expect(page.locator(".palette-count")).toHaveText(/\d/);
  await desktop.shot("desktop-palette-mobile-dark.png");
  await page.keyboard.press("Enter");
  await expect(page.locator(".settings-main h1")).toHaveText("Remote access");
  await expect(card()).toBeInViewport({ ratio: 1 });
  await expect(card()).toHaveClass(/setting-search-target/);
  await expect(card().getByRole("button", { name: "Download on the App Store" })).toBeFocused();
  await desktop.shot("desktop-remote-mobile-found.png");

  for (const query of ["iphone", "ios", "mobile"]) {
    await page.locator(".settings-group button", { hasText: "General" }).click();
    await page.getByRole("textbox", { name: "Filter settings" }).fill(query);
    await page.locator(".settings-search-results").getByRole("button", { name: /^Pengby for iPhone/ }).click();
    await expect(page.locator(".settings-main h1")).toHaveText("Remote access");
    await expect(card()).toBeInViewport({ ratio: 1 });
  }
  await page.keyboard.press("Escape");
});

test("the dialog that shares a chat leads to the card too", async () => {
  await desktop.open("Orchard plan");
  await desktop.send("share this");
  const message = page.locator(".composer textarea");
  await message.fill("/remote-control");
  // Enter takes the command from the list first, then sends it.
  if (await page.locator("#slash-commands").isVisible()) await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  const dialog = page.locator(".remote-dialog");
  await expect(dialog).toContainText("Live in Pengby Cloud", { timeout: 40_000 });
  await expect(dialog.locator(".remote-qr")).toBeVisible();
  await page.mouse.move(0, 0);
  await desktop.shot("desktop-share-mobile-dark.png");
  await dialog.getByRole("button", { name: "Get Pengby for iPhone", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".settings-main h1")).toHaveText("Remote access");
  await expect(card()).toBeInViewport({ ratio: 1 });
  await page.keyboard.press("Escape");
  expect(desktop.errors).toEqual([]);
});
