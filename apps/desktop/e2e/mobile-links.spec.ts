import { expect, test, type Page } from "@playwright/test";
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { playCloud } from "./fixtures/play-cloud";
import { languages } from "../src/localization";
import { IOS_APP_QR } from "../src/renderer/mobile-apps";
import { qrPath } from "../src/renderer/remote-control";

/*
 * Where Desktop leads to the phone app: the card in Settings › Remote access.
 * Measured on the real window, against a Pengby Cloud this test plays; store
 * pages are noted, never opened.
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
  await desktop?.stop();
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
