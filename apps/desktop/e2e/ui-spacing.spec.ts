import { expect, test, type Locator, type Page } from "@playwright/test";
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { playCloud } from "./fixtures/play-cloud";

/*
 * Spacing that has gone wrong before, measured on the real window: rows of two
 * lines in Search and the pickers, the title bar's one centre line, the
 * column the chat and its message box share, and where Settings' controls
 * end. Then the title bar's tooltips and the Remote access page, against a
 * Pengby Cloud this test plays.
 *
 * HAARNESS_SHOTS=<folder> keeps a picture of each state.
 */
let desktop: DesktopApp;
let page: Page;
let cloud: Awaited<ReturnType<typeof playCloud>>;

const TITLES = [
  "A Simple Greeting",
  "Listing folders in the current directory and everything below it, with sizes",
  "Starting bash to echo 5",
  "bash sleep 10 help request",
  "Untitled chat",
  "Check PC for Malware",
  "Say hello in five languages",
];

test.beforeAll(async () => {
  test.setTimeout(240_000);
  cloud = await playCloud();
  desktop = await startDesktopApp("ui-spacing", {
    project: "orchard",
    lines: [{ when: /./, say: "Two things help: a growing wait, and an id for each upload." }],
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
  for (const title of TITLES) await desktop.client.createThread({ title, provider: "house", model: "house-1" });
  await desktop.look("dark");
});
test.afterAll(async () => {
  test.setTimeout(240_000);
  await page?.evaluate(() => window.haarness.account({ action: "remote-access", change: "off" })).catch(() => {});
  await desktop?.app.evaluate(({ BrowserWindow }) => {
    for (const window of BrowserWindow.getAllWindows()) window.destroy();
  }).catch(() => {});
  await desktop?.stop();
  cloud?.close();
});

const language = async (code: string) => {
  await page.evaluate((language) => window.haarness.preferences({ language }), code);
  await expect(page.locator("html")).toHaveAttribute("lang", code);
};
const search = async (query = "") => {
  await page.locator("[data-search-button]").click();
  await page.locator(".palette-field input").fill(query);
  await expect(page.locator(".palette-results [role=option]").first()).toBeVisible();
  await expect(page.locator(".palette-count")).toHaveText(/\d|٠|١|٢|٣|٤|٥|٦|٧|٨|٩/);
};
const centre = async (item: Locator) => {
  const box = (await item.boundingBox())!;
  return box.y + box.height / 2;
};

/** Every row of a list: whole, apart from its neighbours, and with the same
 * clear space above its first line as below its last. */
function crowded(list: string, row: string, clear: number) {
  return page.locator(list).evaluate(
    (element, { row, clear }) => {
      const found: string[] = [];
      const rows = [...element.querySelectorAll<HTMLElement>(row)];
      const inside = element.getBoundingClientRect().left + element.clientLeft;
      let two = 0;
      rows.forEach((item) => {
        const name = item.innerText.replace(/\n/g, " / ").slice(0, 60);
        const box = item.getBoundingClientRect();
        // Where each line of text is really drawn, whatever box holds it.
        const lines: { top: number; bottom: number; left: number; right: number }[] = [];
        const walker = document.createTreeWalker(item, NodeFilter.SHOW_TEXT);
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          if (!node.textContent?.trim() || node.parentElement?.closest("kbd")) continue;
          const range = document.createRange();
          range.selectNodeContents(node);
          // Words cut short by an ellipsis end where their box does.
          let clip: HTMLElement = node.parentElement!;
          while (clip !== item && getComputedStyle(clip).overflowX === "visible") clip = clip.parentElement!;
          const { left, right } = clip.getBoundingClientRect();
          // Cut short, a line comes twice at one height: in full and as shown.
          const tops = new Set<number>();
          for (const line of range.getClientRects()) {
            if (!line.width || tops.has(Math.round(line.top))) continue;
            tops.add(Math.round(line.top));
            lines.push({ top: line.top, bottom: line.bottom, left: Math.max(line.left, left), right: Math.min(line.right, right) });
          }
        }
        lines.sort((a, b) => a.top - b.top);
        if (!lines.length) return;
        if (lines.some((line) => line.top >= lines[0].bottom - 1)) two++;
        // A word at the row's end (a kind, a tick) stands beside the lines, not on them.
        const crossed = lines.some((line, i) => lines.slice(i + 1).some((other) => other.top < line.bottom - 1 && other.left < line.right && line.left < other.right));
        if (crossed) found.push(`${name}: its lines overlap`);
        const above = lines[0].top - box.top;
        const below = box.bottom - Math.max(...lines.map((line) => line.bottom));
        if (above < clear || below < clear) found.push(`${name}: ${above.toFixed(1)}px above, ${below.toFixed(1)}px below`);
        if (Math.abs(above - below) > 1.5) found.push(`${name}: uneven, ${above.toFixed(1)}px above, ${below.toFixed(1)}px below`);
        if (item.scrollHeight > item.clientHeight + 1) found.push(`${name}: cut off`);
        const next = item.nextElementSibling?.getBoundingClientRect();
        if (next && next.height && next.top < box.bottom + 1) found.push(`${name}: touches what follows it`);
        // The scrollbar's room is outside the row on both sides of the page.
        if (box.left < inside - 0.5 || box.right > inside + element.clientWidth + 0.5) found.push(`${name}: under the scrollbar`);
      });
      return { found, rows: rows.length, two };
    },
    { row, clear },
  );
}

for (const look of ["en", "ar"] as const)
  test(`Search keeps its two-line rows whole and on one rail (${look})`, async () => {
    if (look === "ar") await language("ar");
    await search("a");
    // The list the report was about: more rows than fit, most of two lines.
    expect(await page.locator(".palette-results").evaluate((list) => list.scrollHeight > list.clientHeight + 50)).toBe(true);
    const rows = await crowded(".palette-results", ":scope > button", 6);
    expect(rows.found).toEqual([]);
    expect(rows.two).toBeGreaterThan(5);
    // The search icon, the headings, the rows' icons and the count start on one
    // line; the typed words and the labels on another.
    const rail = await page.locator(".palette").evaluate((dialog) => {
      const rtl = getComputedStyle(dialog).direction === "rtl";
      const edge = dialog.getBoundingClientRect();
      const from = (selector: string, words = false) =>
        [...dialog.querySelectorAll(selector)].slice(0, 6).map((element) => {
          let box = element.getBoundingClientRect();
          if (words) {
            const range = document.createRange();
            range.selectNodeContents(element);
            box = range.getBoundingClientRect();
          }
          return Math.round(rtl ? edge.right - box.right : box.left - edge.left);
        });
      return {
        start: [
          ...from(".palette-field > svg"),
          ...from(".palette-group", true),
          ...from(".palette-results > button > :is(svg, .provider-icon)"),
          ...from(".palette-count", true),
        ],
        labels: [...from(".palette-field > input"), ...from(".palette-results > button > .palette-label")],
      };
    });
    expect(Math.max(...rail.start) - Math.min(...rail.start), JSON.stringify(rail)).toBeLessThanOrEqual(1);
    expect(Math.max(...rail.labels) - Math.min(...rail.labels), JSON.stringify(rail)).toBeLessThanOrEqual(1);
    // A later heading stands clear of the rows before it, close to its own.
    const headings = await page.locator(".palette-group").evaluateAll((all) =>
      all.slice(1).map((heading) => {
        const range = document.createRange();
        range.selectNodeContents(heading);
        const words = range.getBoundingClientRect();
        return [
          words.top - heading.previousElementSibling!.getBoundingClientRect().bottom,
          heading.nextElementSibling!.getBoundingClientRect().top - words.bottom,
        ];
      }),
    );
    expect(headings.length).toBeGreaterThan(0);
    for (const [before, after] of headings) {
      expect(before).toBeGreaterThanOrEqual(14);
      expect(after).toBeLessThan(before);
    }
    await desktop.shot(`palette-${look}.png`);
    await page.keyboard.press("Escape");
    if (look === "ar") await language("en");
  });

test("the pickers' rows are as whole as Search's", async () => {
  const message = page.locator(".composer textarea");
  await desktop.open("Pickers");
  await message.fill("/");
  await expect(page.locator(".slash-suggestions > button").nth(5)).toBeVisible();
  expect((await crowded(".slash-suggestions", ":scope > button", 6)).found).toEqual([]);
  await message.fill("");
  await message.pressSequentially("@");
  await expect(page.locator(".mention-options [role=option]").first()).toBeVisible();
  expect((await crowded(".mention-options", ":scope > [role=option]", 6)).found).toEqual([]);
  await page.keyboard.press("Escape");
  await message.fill("");
  await page.locator(".composer .approval-mode").first().click();
  await expect(page.locator(".approval-menu")).toBeVisible();
  expect((await crowded(".approval-menu", ":scope > button", 6)).found).toEqual([]);
  await page.keyboard.press("Escape");
});

test("everything in the title bar shares one centre line, with room between", async () => {
  // Back and Forward come with a second chat to go between.
  await desktop.open("First chat");
  await desktop.open("Second chat");
  await expect(page.locator(".titlebar-trail")).toBeVisible();
  for (const sidebar of ["shown", "hidden"]) {
    if (sidebar === "hidden") await page.getByRole("button", { name: "Hide sidebar", exact: true }).click();
    const items = page.locator(
      ".window-toolbar button, .titlebar-session > svg, .titlebar-caption, .titlebar-actions button, .titlebar-divider",
    );
    // The toggle, Back, Forward, folder, name, Remote access, Terminal, divider, side panel.
    expect(await items.count()).toBeGreaterThanOrEqual(9);
    const boxes = await items.evaluateAll((all) =>
      all.map((item) => {
        const box = item.getBoundingClientRect();
        return { name: item.getAttribute("aria-label") ?? item.className.toString(), left: box.left, right: box.right, middle: box.top + box.height / 2 };
      }),
    );
    const bar = await centre(page.locator(".titlebar"));
    for (const box of boxes) expect(Math.abs(box.middle - bar), `${sidebar}: ${box.name} is off the line`).toBeLessThanOrEqual(1);
    boxes.sort((a, b) => a.left - b.left);
    for (let i = 1; i < boxes.length; i++)
      expect(boxes[i].left - boxes[i - 1].right, `${sidebar}: ${boxes[i - 1].name} and ${boxes[i].name}`).toBeGreaterThanOrEqual(0);
    // macOS's own buttons end 76px in.
    if (process.platform === "darwin") expect(boxes[0].left - 76).toBeGreaterThanOrEqual(12);
    await desktop.shot(`titlebar-sidebar-${sidebar}.png`);
  }
  await page.getByRole("button", { name: "Show sidebar", exact: true }).click();
  // macOS keeps its buttons on the left in every language; right to left it is
  // the side panel's button that follows them, as far away.
  await language("ar");
  const lefts = await page.locator(".titlebar button").evaluateAll((all) => all.map((item) => item.getBoundingClientRect().left));
  if (process.platform === "darwin") expect(Math.min(...lefts) - 76).toBeCloseTo(12, 0);
  await desktop.shot("titlebar-ar.png");
  await language("en");
});

test("the last button of every bar at the window's end stands in one column", async () => {
  const across = (bar: string) =>
    page.locator(bar).locator("button:visible").last().evaluate((item) => {
      const box = item.getBoundingClientRect();
      return box.left + box.width / 2;
    });
  const end = await across(".titlebar-actions");
  expect(Math.abs((await across(".session-bar")) - end)).toBeLessThanOrEqual(1);
  await page.getByRole("button", { name: "Show side panel", exact: true }).click();
  await expect(page.locator(".dock-tabs")).toBeVisible();
  expect(Math.abs((await across(".dock-tabs")) - end)).toBeLessThanOrEqual(1);
  await page.getByRole("button", { name: "Toggle terminal", exact: true }).click();
  await expect(page.locator(".terminal-tabs")).toBeVisible();
  expect(Math.abs((await across(".terminal-tabs")) - end)).toBeLessThanOrEqual(1);
  await desktop.shot("bars-end.png");
  await page.getByRole("button", { name: "Toggle terminal", exact: true }).click();
  await page.getByRole("button", { name: "Hide side panel", exact: true }).click();
  await page.keyboard.press(`${process.platform === "darwin" ? "Meta" : "Control"}+Shift+J`);
  await expect(page.locator(".side-chat-header")).toBeVisible();
  // The side chat slides in, so its button is measured once it rests.
  await expect.poll(async () => Math.abs((await across(".side-chat-header")) - end)).toBeLessThanOrEqual(1);
  await page.locator(".side-chat-hide").click();
  await expect(page.locator(".side-chat-header")).toBeHidden();
});

test("the message box and the conversation share one centred column, and the sidebar one rail", async () => {
  const column = () =>
    page.locator(".conversation").evaluate((chat) => {
      const pane = chat.getBoundingClientRect();
      const edges = (selector: string) => {
        const box = chat.querySelector(selector)!.getBoundingClientRect();
        return { left: box.left - pane.left, right: pane.right - box.right };
      };
      return { box: edges(".composer"), words: edges(".conversation-empty, .transcript-body") };
    });
  const aligned = async () => {
    const { box, words } = await column();
    expect(Math.abs(box.left - box.right), JSON.stringify({ box, words })).toBeLessThanOrEqual(1);
    expect(Math.abs(box.left - words.left), JSON.stringify({ box, words })).toBeLessThanOrEqual(1);
    expect(Math.abs(box.right - words.right), JSON.stringify({ box, words })).toBeLessThanOrEqual(1);
  };
  await aligned();
  await desktop.send("Uploads fail on a slow network. What helps?");
  await aligned();
  await language("ar");
  await aligned();
  // A row's shortcut stands at the row's far end in both directions.
  const keys = await page.locator("[data-search-button] kbd").evaluate((item) => {
    return item.getBoundingClientRect().left - item.closest("button")!.getBoundingClientRect().left;
  });
  expect(Math.abs(keys - 8)).toBeLessThanOrEqual(1);
  await language("en");
  // The bottom row's controls share a line of their own.
  const controls = await page.locator(".composer footer button:visible").evaluateAll((all) =>
    all.map((item) => {
      const box = item.getBoundingClientRect();
      return box.top + box.height / 2;
    }),
  );
  expect(Math.max(...controls) - Math.min(...controls)).toBeLessThanOrEqual(1);
  // A project's name and its chats' titles start on one line.
  const starts = await page.locator(".project-list .project-group").first().evaluate((group) =>
    [...group.querySelectorAll(".project-heading > span, .session-title")].slice(0, 6).map((item) => {
      const range = document.createRange();
      range.selectNodeContents(item);
      return Math.round(range.getBoundingClientRect().left);
    }),
  );
  expect(starts.length).toBeGreaterThan(3);
  expect(Math.max(...starts) - Math.min(...starts), starts.join(" ")).toBeLessThanOrEqual(1);
  // So do the icons of the rows above and below the projects.
  const icons = await page
    .locator(".sidebar :is(.server-switcher-button, .new-session, .nav-row) > svg:first-child:visible")
    .evaluateAll((all) => all.map((item) => item.getBoundingClientRect().left));
  expect(icons.length).toBeGreaterThan(2);
  expect(Math.max(...icons) - Math.min(...icons), icons.join(" ")).toBeLessThan(0.5);
});

test("Settings' controls end on one line in every pane, whether it scrolls or not", async () => {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const ends = new Map<string, number[]>();
  for (const name of ["General", "Browser", "Computer use", "Permissions", "Remote access"]) {
    await page.locator(".settings-group button", { hasText: new RegExp(`^${name}$`) }).click();
    await expect(page.locator(".settings-main h1")).toHaveText(name);
    await expect(page.locator(".settings-content").locator(".setting-row, .permission-row").first()).toBeVisible();
    ends.set(
      name,
      await page.locator(".settings-main").evaluate((main) => {
        const edge = main.getBoundingClientRect().right;
        const ends = [...main.querySelectorAll<HTMLElement>(":is(.setting-row, .permission-row) > :last-child:not(:first-child)")].map((item) => edge - item.getBoundingClientRect().right);
        return [...new Set(ends.map(Math.round))];
      }),
    );
  }
  expect([...new Set([...ends.values()].flat())], JSON.stringify([...ends])).toEqual([24]);
  await page.keyboard.press("Escape");
});

const control = () => page.locator(".titlebar").getByRole("button", { name: "Remote access", exact: true });
const tooltip = () => page.getByRole("tooltip");

test("the title bar's buttons say what they are at once, to the pointer and the keyboard", async () => {
  await expect(control()).not.toHaveAttribute("title", /./);
  await control().hover();
  await expect(tooltip()).toContainText("Remote access · Off");
  await expect(tooltip()).toContainText("Turn it on to open this computer's projects from your phone or any browser.");
  await expect(control()).toHaveAttribute("aria-describedby", (await tooltip().getAttribute("id"))!);
  // Under its button, whole, inside the window.
  const [box, button] = [(await tooltip().boundingBox())!, (await control().boundingBox())!];
  expect(box.y).toBeGreaterThanOrEqual(button.y + button.height + 4);
  expect(box.x).toBeGreaterThanOrEqual(8);
  expect(box.x + box.width).toBeLessThanOrEqual((await page.evaluate(() => innerWidth)) - 8);
  await desktop.shot("remote-tooltip-off.png");
  // A neighbour's takes its place; there is never more than one.
  await page.getByRole("button", { name: "Toggle terminal", exact: true }).hover();
  await expect(tooltip()).toHaveCount(1);
  await expect(tooltip()).toContainText("Toggle terminal");
  await expect(tooltip().locator("kbd")).not.toBeEmpty();
  await page.keyboard.press("Escape");
  await expect(tooltip()).toHaveCount(0);
  await page.mouse.move(600, 400);
  // One with nothing to do for now still says what it is, and lets go of it.
  const forward = page.getByRole("button", { name: "Go forward", exact: true });
  await expect(forward).toBeDisabled();
  await forward.hover({ force: true });
  await expect(tooltip()).toContainText("Go forward");
  await page.mouse.move(600, 400);
  await expect(tooltip()).toHaveCount(0);
  // The keyboard brings it too, and takes it along.
  await page.getByRole("button", { name: "Toggle terminal", exact: true }).focus();
  await page.keyboard.press("Shift+Tab");
  await expect(control()).toBeFocused();
  await expect(tooltip()).toContainText("Remote access · Off");
  await page.keyboard.press("Tab");
  await expect(tooltip()).toContainText("Toggle terminal");
  await page.locator(".composer textarea").click();
  await expect(tooltip()).toHaveCount(0);
});

test("Settings › Remote access and the title bar show and change one state", async () => {
  // Search finds it by what people call it.
  for (const query of ["Remote access", "remote control", "phone"]) {
    await search(query);
    await expect(page.getByRole("option", { name: "Remote access", exact: true })).toBeVisible();
    await page.keyboard.press("Escape");
  }
  // The switch itself is found too, and marked where it is.
  await search("Allow remote access");
  await page.getByRole("option", { name: "Allow remote access", exact: true }).click();
  await expect(page.locator('[data-setting="Allow remote access"]')).toHaveClass(/setting-search-target/);
  await page.keyboard.press("Escape");
  await search("Remote access");
  await page.getByRole("option", { name: "Remote access", exact: true }).click();
  await expect(page.locator(".settings-main h1")).toHaveText("Remote access");
  const pane = page.locator(".remote-access-settings");
  const toggle = pane.getByRole("switch", { name: "Allow remote access" });
  await expect(pane.locator(".access-pill")).toHaveText("Offline");
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(pane.locator(".access-pill")).toHaveText("Online", { timeout: 40_000 });
  await expect(toggle).toBeChecked();
  await expect(pane.locator(".access-card h3")).not.toBeEmpty();
  // The pointer rests over nothing, and the notice that says so has gone, by
  // the time the page is looked at.
  await page.mouse.move(0, 0);
  await expect(page.locator(".toast")).toBeHidden({ timeout: 10_000 });
  for (const theme of ["dark", "light"] as const) {
    await desktop.look(theme);
    await desktop.shot(`remote-settings-${theme}.png`);
  }
  await desktop.look("dark");
  await language("ar");
  await desktop.shot("remote-settings-ar.png");
  // Right to left, on is the switch's left end, and the knob stays inside it
  // once it has slid there.
  await expect.poll(() => pane.getByRole("switch").evaluate((item) => getComputedStyle(item, "::after").translate)).toBe("-14px");
  await language("en");
  await page.keyboard.press("Escape");
  // The same state in the title bar, and its dot clear of the glyph.
  await expect(control()).toHaveClass(/\bon\b/);
  await expect(control().locator(".icon-button-dot")).toBeVisible();
  await expect(page.locator(".toast")).toBeHidden({ timeout: 10_000 });
  await page.locator(".composer textarea").click();
  await control().hover();
  await expect(tooltip()).toHaveText("Remote access · OnReach this computer from Pengby on your phone or in Pengby Cloud.");
  await desktop.shot("remote-tooltip-on.png");
  await control().click();
  await expect(control()).not.toHaveClass(/\bon\b/, { timeout: 30_000 });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.locator(".settings-group button", { hasText: "Remote access" }).click();
  await expect(pane.locator(".access-pill")).toHaveText("Offline");
  await expect(toggle).not.toBeChecked();
  await page.keyboard.press("Escape");
  expect(desktop.errors).toEqual([]);
});
