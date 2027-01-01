import { test, expect, type Locator } from "@playwright/test";
import { account as own, passCloud, stripePages, team as acme } from "./fixtures/pass-cloud";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { settingsControls } from "../src/renderer/settings-catalog";

// A Pass, end to end in the real window: what the model picker lists before
// and after it is bought in the browser, without reloading anything, what the
// account dialog says of the plan and its usage windows, and how Settings sells
// and manages it. The Cloud is a stand-in (fixtures/pass-cloud.ts), so this
// runs without one.

const models = [
  { id: "openai/gpt-6.1-sol", name: "GPT-6.1 Sol" },
  { id: "deepseek/deepseek-v4.1-flash", name: "DeepSeek V4.1 Flash", rank: 1 },
  { id: "z-ai/glm-5.3", name: "GLM 5.3", rank: 2, recommended: true },
  { id: "deepseek/deepseek-v4-pro", name: "DeepSeek V4 Pro", rank: 5, region: "global" as const },
  { id: "xiaomi/mimo-v3", name: "MiMo V3", rank: 9 },
  { id: "acme/tern-1", name: "Tern 1" },
];

test("a Pass bought in the browser regroups the model picker and shows its usage windows", async ({}, info) => {
  test.setTimeout(180_000);
  const cloud = await passCloud(models, { included: 0, purchased: 5000 });
  let desktop: DesktopApp | undefined;
  try {
    desktop = await startDesktopApp("cloud-pass", { env: (folder) => cloud.signedIn(folder) });
    const { page, errors } = desktop;
    await desktop.open("Pass shelves");
    const picker = page.getByRole("combobox", { name: "Model", exact: true });
    const list = async () => page.locator(`[id=${JSON.stringify(await picker.getAttribute("aria-controls"))}]`);
    /** The list as read from the top: its groups, and each Cloud model with
     * its mark and the words at its end. */
    const read = (rows: Locator) =>
      rows.locator(".select-group, [role=option][data-value^='haarness/']").evaluateAll((found) =>
        found.map((row) =>
          row.matches(".select-group")
            ? `# ${row.querySelector("span:not(.provider-icon):not(.provider-icon-mask)")!.textContent}`
            : [
                row.querySelector(".select-label")!.textContent,
                row.querySelector("[data-provider-icon]")?.getAttribute("data-provider-icon"),
                ...[...row.querySelectorAll(".select-hint, .select-tag")].map((note) => note.textContent),
              ].join(" | "),
        ),
      );
    const cloudRows = async () => {
      const rows = await read(await list());
      return rows.slice(rows.findIndex((row) => /Pengby Cloud|Pass/.test(row)));
    };
    await expect.poll(() => cloud.watched(), { timeout: 30_000 }).toBe(true);

    // Without a plan: one group, the recommended model first and the rest in
    // the server's usual order, with a quiet word on what a Pass would
    // include. A maker without a mark shows Cloud's own.
    await picker.click();
    await expect.poll(cloudRows, { timeout: 30_000 }).toEqual([
      "# Pengby Cloud",
      "GLM 5.3 | zai | Pass",
      "GPT-6.1 Sol | openai",
      "Tern 1 | generic",
      "DeepSeek V4.1 Flash | deepseek | Pass",
      "DeepSeek V4 Pro | deepseek | Global region | Pass",
      "MiMo V3 | xiaomi | Pass",
    ]);

    // Bought in the browser while the picker is open: the list regroups by
    // itself, once.
    await expect.poll(async () => { const seen = cloud.listings(); await page.waitForTimeout(1500); return cloud.listings() === seen; }).toBe(true);
    const before = cloud.listings();
    const pass = { plan: "pass_plus", included: 42_000, purchased: 5000, used: { rolling: 20, weekly: 35, monthly: 10 } };
    cloud.become(pass);
    const shelves = [
      "# Included in your Pass",
      "GLM 5.3 | zai | Included",
      "DeepSeek V4.1 Flash | deepseek | Included",
      "DeepSeek V4 Pro | deepseek | Global region | Included",
      "MiMo V3 | xiaomi | Included",
      "# Pengby Cloud · Extra usage",
      "GPT-6.1 Sol | openai | Extra usage",
      "Tern 1 | generic | Extra usage",
    ];
    await expect.poll(cloudRows).toEqual(shelves);
    expect(cloud.listings()).toBe(before + 1);
    expect((await page.content()).toLowerCase()).not.toContain('data-provider-icon="openrouter"');
    await page.screenshot({ path: info.outputPath("pass-picker.png") });
    await desktop.shot("pass-picker.png");

    // A search keeps the groups, and choosing shows the maker on the button.
    const search = page.locator(".select-search");
    await search.fill("deepseek");
    expect(await cloudRows()).toEqual([shelves[0], shelves[2], shelves[3]]);
    await search.fill("extra sol");
    expect(await cloudRows()).toEqual([shelves[5], shelves[6]]);
    await (await list()).getByRole("option", { name: /GPT-6\.1 Sol/ }).click();
    await page.locator(".select-footer").getByRole("button", { name: "Done", exact: true }).click();
    await expect(picker).toContainText("GPT-6.1 Sol");
    await expect(picker.locator("[data-provider-icon]")).toHaveAttribute("data-provider-icon", "openai");

    // The account names the plan and paces its credits.
    await expect(page.locator(".account-nav-label small")).toHaveText("Pass Plus · 42,000 credits");
    await page.getByRole("button", { name: "Sam Rivera", exact: true }).click();
    // By its class, as its name is translated further down.
    const dialog = page.locator("dialog.account-dialog");
    await expect(dialog.locator(".account-plan")).toHaveText("Pass Plus");
    const windows = dialog.getByTestId("usage-windows");
    const row = (id: string) => windows.locator(`[data-window=${id}]`);
    await expect(windows.getByRole("listitem")).toHaveCount(3);
    await expect(row("rolling")).toContainText("5-hour window80% left");
    await expect(row("rolling")).toContainText(/Resets in 3h 1[12]m/);
    await expect(row("weekly")).toContainText("This week65% left");
    await expect(row("weekly")).toContainText(/Resets [A-Z][a-z]{2} \d/);
    await expect(row("monthly")).toContainText("This month90% left");
    const meter = windows.getByRole("meter", { name: "5-hour window", exact: true });
    await expect(meter).toHaveAttribute("aria-valuenow", "80");
    const share = await meter.evaluate((bar) => bar.firstElementChild!.getBoundingClientRect().width / bar.getBoundingClientRect().width);
    expect(share).toBeCloseTo(0.8, 1);
    await expect(dialog.getByTestId("overage-off")).toHaveText("Extra usage is off, so purchased credits are not spent. Turn it on in Billing.");
    await expect(dialog).not.toContainText(/overage|pass_plus/i);
    await page.screenshot({ path: info.outputPath("pass-account.png") });
    await desktop.shot("pass-account.png");

    // Requests move the balance and the windows, live; the lists stay.
    cloud.become({ ...pass, included: 41_000, used: { rolling: 100, weekly: 93, monthly: 12 }, extraUsage: true });
    await expect(row("rolling")).toContainText("0% left");
    await expect(row("rolling").getByRole("meter")).toHaveAttribute("data-tone", "out");
    await expect(row("weekly").getByRole("meter")).toHaveAttribute("data-tone", "low");
    await expect(dialog).toContainText("Extra usage is on: purchased credits cover usage beyond your allowance.");
    await page.screenshot({ path: info.outputPath("pass-window-full.png") });
    await desktop.shot("pass-window-full.png");
    await page.waitForTimeout(1000);
    expect(cloud.listings()).toBe(before + 1);

    // In Arabic the dialog and the picker mirror, and nothing runs out of its box.
    await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
    await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
    await expect(row("rolling")).not.toContainText("left");
    const inside = await windows.evaluate((box) => {
      const [outer, all] = [box.getBoundingClientRect(), [...box.querySelectorAll("*")].map((part) => part.getBoundingClientRect())];
      return all.every((part) => part.left >= outer.left - 1 && part.right <= outer.right + 1);
    });
    expect(inside).toBe(true);
    await page.screenshot({ path: info.outputPath("pass-account-ar.png") });
    await desktop.shot("pass-account-ar.png");
    await page.evaluate(() => window.haarness.preferences({ language: "en" }));
    await expect(page.locator("html")).toHaveAttribute("dir", "ltr");
    await dialog.getByRole("button", { name: "Done", exact: true }).click();

    // Max pays for every model: one group again, with nothing to tell apart.
    cloud.become({ plan: "max", included: 110_000, purchased: 5000, used: { monthly: 1 } });
    await picker.click();
    await expect.poll(cloudRows).toEqual([
      "# Pengby Cloud",
      "GLM 5.3 | zai",
      "DeepSeek V4.1 Flash | deepseek",
      "DeepSeek V4 Pro | deepseek | Global region",
      "MiMo V3 | xiaomi",
      "GPT-6.1 Sol | openai",
      "Tern 1 | generic",
    ]);
    expect(cloud.listings()).toBe(before + 2);
    expect(errors).toEqual([]);
  } finally {
    await desktop?.stop();
    cloud.close();
  }
});

/** Keeps the addresses the app would open in the browser, and opens none. */
async function browserPages({ app }: DesktopApp) {
  await app.evaluate(({ shell }) => {
    const opened: string[] = ((globalThis as { openedPages?: string[] }).openedPages = []);
    shell.openExternal = async (url) => void opened.push(url);
  });
  return () => app.evaluate(() => (globalThis as { openedPages?: string[] }).openedPages!);
}

/** Comes back to the window, as a person does from the browser. */
const comeBack = ({ app }: DesktopApp) =>
  app.evaluate(({ BrowserWindow }) => void BrowserWindow.getAllWindows()[0].emit("focus"));

/** Whether nothing in `box` sticks out of its sides. */
const contained = (box: Locator) =>
  box.evaluate((outer) => {
    const edge = outer.getBoundingClientRect();
    return [...outer.querySelectorAll("*")]
      .map((part) => part.getBoundingClientRect())
      .every((part) => !part.width || (part.left >= edge.left - 1 && part.right <= edge.right + 1));
  });

test("Settings sells a plan and manages it, with only Stripe's pages in the browser", async ({}, info) => {
  test.setTimeout(240_000);
  const cloud = await passCloud(models, { included: 0, purchased: 5000 }, { region: "us_eu" });
  let desktop: DesktopApp | undefined;
  try {
    desktop = await startDesktopApp("cloud-plans", { env: (folder) => cloud.signedIn(folder) });
    const { page, errors } = desktop;
    const opened = await browserPages(desktop);
    await desktop.open("Plans");
    await expect.poll(() => cloud.watched(), { timeout: 30_000 }).toBe(true);
    const settings = page.locator("dialog.settings-dialog");
    const pane = settings.locator(".billing-settings");
    const card = (code: string) => pane.locator(`article[data-plan=${code}]`);

    // Both ways in: the account dialog, which offers the Pass itself, and the
    // settings search.
    await page.getByRole("button", { name: "Sam Rivera", exact: true }).click();
    const account = page.locator("dialog.account-dialog");
    await expect(account.getByTestId("get-pass")).toHaveText("Get Pengby Pass — $10/mo");
    await expect(account.getByRole("button", { name: "Compare all plans", exact: true })).toBeVisible();
    await page.screenshot({ path: info.outputPath("pass-account-offer.png") });
    await desktop.shot("pass-account-offer.png");
    await account.getByRole("button", { name: "Plan & billing", exact: true }).click();
    await expect(account).toBeHidden();
    await expect(settings.getByRole("heading", { level: 1, name: "Plan & billing", exact: true })).toBeVisible();
    await expect(settings.locator(".settings-group").first().getByRole("button")).toContainText(["General", "Plan & billing"]);
    await settings.getByRole("button", { name: "General", exact: true }).click();
    await settings.getByRole("textbox", { name: "Filter settings", exact: true }).fill("subscription");
    await settings.getByRole("navigation").getByRole("button").first().click();
    for (const [, title] of settingsControls.filter(([section]) => section === "billing")) {
      await settings.getByRole("textbox", { name: "Filter settings", exact: true }).fill(title);
      await settings.getByRole("navigation").getByRole("button", { name: `${title} Settings › Plan & billing`, exact: true }).click();
      await expect(pane.locator(`[data-setting="${title}"]`)).toHaveClass(/setting-search-target/);
      await expect(pane.locator(`[data-setting="${title}"]`)).toBeInViewport();
    }

    // The plans as Cloud prices them, and what the account holds without one.
    await expect(pane.locator("article[data-plan]")).toHaveCount(3);
    await expect(card("pass")).toContainText("$10/ month");
    await expect(card("pass_plus")).toContainText("$40/ month");
    await expect(card("pass_plus")).toContainText("Recommended");
    await expect(card("max")).toContainText("$100/ month");
    await expect(pane.locator(".account-plan")).toHaveText("Free");
    await expect(pane.getByTestId("purchased-credits")).toHaveText("5,000");
    await expect(pane.getByTestId("usage-windows")).toHaveCount(0);
    await expect(pane.getByRole("button", { name: "Manage subscription", exact: true })).toHaveCount(0);
    expect(cloud.requests("GET /api/v1/billing/plans").every((request) => !request.signedIn)).toBe(true);
    await pane.getByRole("radio", { name: "Yearly", exact: true }).click();
    await expect(card("max")).toContainText("$83.33/ month$1,000 billed yearly");
    await expect(card("pass")).toContainText("$10/ month");
    await pane.getByRole("radio", { name: "Monthly", exact: true }).click();
    await page.screenshot({ path: info.outputPath("pass-settings-billing.png") });
    await desktop.shot("pass-settings-billing.png");

    // One press buys: Stripe's own page opens, whole, and the window that
    // asked never learns its address.
    await card("pass_plus").getByRole("button", { name: "Get Pass Plus", exact: true }).click();
    await expect(pane.getByTestId("checkout-note")).toHaveText("Finish checkout in your browser. Your plan and models will update here automatically.");
    expect(await opened()).toEqual([stripePages.checkout]);
    const checkouts = () => cloud.requests("POST /api/v1/billing/checkout");
    expect(checkouts()).toHaveLength(1);
    // For the account on screen, by name.
    expect(checkouts()[0].body).toEqual({ kind: "subscription", planCode: "pass_plus", interval: "month", accountId: own });
    expect(checkouts()[0].key).toBeTruthy();
    expect(await page.content()).not.toContain("stripe.com");

    // Paid for: the page, the sidebar and the model lists follow by themselves.
    const before = cloud.listings();
    const pass = { plan: "pass_plus", included: 42_000, purchased: 5000, used: { rolling: 20, weekly: 35, monthly: 10 } };
    cloud.become(pass);
    await expect(pane.locator(".account-plan")).toHaveText("Pass Plus");
    await expect(card("pass_plus").getByRole("button")).toHaveText("Current plan");
    await expect(card("pass_plus").getByRole("button")).toBeDisabled();
    await expect(card("max").getByRole("button")).toHaveText("Switch plan");
    await expect(pane.getByTestId("checkout-note")).toHaveCount(0);
    await expect(pane.getByTestId("usage-windows").getByRole("listitem")).toHaveCount(3);
    await expect(pane.getByTestId("included-credits")).toHaveText("42,000");
    await expect(pane.getByTestId("plan-renewal")).toContainText("Your plan renews on ");
    await expect(page.locator(".account-nav-label small")).toHaveText("Pass Plus · 42,000 credits");
    await expect.poll(() => cloud.listings()).toBe(before + 1);
    await pane.getByRole("button", { name: "Manage subscription", exact: true }).click();
    await expect.poll(opened).toEqual([stripePages.checkout, stripePages.portal]);
    const portals = () => cloud.requests("POST /api/v1/billing/portal");
    expect(portals().map((request) => request.account)).toEqual([own]);
    // Who leaves Stripe's page as it was puts the note away.
    const note = pane.getByTestId("checkout-note");
    await expect(note).toHaveText("Stripe is open in your browser. What you change there shows here automatically.");
    await page.screenshot({ path: info.outputPath("pass-checkout-note.png") });
    await desktop.shot("pass-checkout-note.png");
    await note.getByRole("button", { name: "Dismiss", exact: true }).click();
    await expect(note).toHaveCount(0);
    // Another plan is a change of this subscription, never a second one.
    await card("max").getByRole("button").click();
    await expect.poll(() => portals().length).toBe(2);
    expect(checkouts()).toHaveLength(1);
    // What was changed there shows on coming back, even with nobody told of it.
    cloud.become({ ...pass, plan: "max", included: 110_000 }, true);
    await comeBack(desktop);
    await expect(pane.locator(".account-plan")).toHaveText("Max");
    await expect(note).toHaveCount(0);
    // Paying by the year is a change of the monthly subscription too.
    await expect(card("max").getByRole("button")).toHaveText("Current plan");
    await pane.getByRole("radio", { name: "Yearly", exact: true }).click();
    await expect(card("max").getByRole("button")).toHaveText("Switch plan");
    await card("max").getByRole("button").click();
    await expect.poll(() => portals().length).toBe(3);
    cloud.become({ ...pass, plan: "max", included: 110_000, interval: "year" });
    await expect(pane.locator(".account-plan")).toHaveText("Max · Yearly");
    await expect(card("max").getByRole("button")).toHaveText("Current plan");
    await pane.getByRole("radio", { name: "Monthly", exact: true }).click();
    // A subscription that waits for its payment is managed, never bought beside.
    cloud.become({ ...pass, status: "unpaid" });
    await expect(pane.locator(".account-plan")).toHaveText("Pass Plus · Payment due");
    await expect(pane.getByRole("heading", { name: "Change plan", exact: true })).toBeVisible();
    await expect(pane.getByRole("button", { name: "Manage subscription", exact: true })).toBeEnabled();
    await expect(pane.locator("article[data-plan] button")).toHaveText(["Switch plan", "Current plan", "Switch plan"]);
    cloud.become(pass);
    await expect(pane.locator(".account-plan")).toHaveText("Pass Plus");
    expect(checkouts()).toHaveLength(1);

    // Extra usage asks once before purchased credits start to pay, and shows
    // what Cloud made of it.
    const extra = pane.getByRole("switch", { name: "Extra usage", exact: true });
    const changes = () => cloud.requests("PATCH /api/v1/billing/wallet").map((request) => request.body);
    await expect(pane.getByTestId("extra-usage-waiting")).toBeVisible();
    await extra.click();
    const question = page.getByRole("dialog", { name: "Turn on Extra usage?", exact: true });
    await question.getByRole("button", { name: "Cancel", exact: true }).click();
    await expect(extra).not.toBeChecked();
    expect(changes()).toEqual([]);
    await extra.click();
    await question.getByRole("button", { name: "Turn on Extra usage", exact: true }).click();
    await expect(extra).toBeChecked();
    await expect(pane.getByTestId("extra-usage-waiting")).toHaveCount(0);
    expect(changes()).toEqual([{ overageOptIn: true }]);

    // A pack is charged with its fee, which its button says first.
    const pack = pane.locator("[data-topup=topup_10]");
    await expect(pack).toContainText("$10.60 total");
    await pack.click();
    // What it says next is beside the button, not at the far end of the page.
    await expect(pane.locator("[data-setting='Add credits']").getByTestId("checkout-note")).toBeInViewport();
    await expect.poll(() => checkouts().length).toBe(2);
    expect(checkouts()[1].body).toEqual({ kind: "topup", topupCode: "topup_10", accountId: own });
    expect(checkouts()[1].key).not.toBe(checkouts()[0].key);
    await expect(pane.getByTestId("checkout-note")).toHaveText("Finish checkout in your browser. Your credits will appear here automatically.");
    cloud.become({ ...pass, purchased: 15_000, extraUsage: true });
    await expect(pane.getByTestId("purchased-credits")).toHaveText("15,000");
    await expect(pane.getByTestId("checkout-note")).toHaveCount(0);

    // Letting Global models in lists them at once.
    const region = pane.getByRole("radiogroup", { name: "Available models", exact: true });
    await expect(region.getByRole("radio", { name: "Standard", exact: true })).toBeChecked();
    await region.getByRole("radio", { name: "Global", exact: true }).click();
    await expect(region.getByRole("radio", { name: "Global", exact: true })).toBeChecked();
    const training = pane.getByRole("switch", { name: "Allow endpoints that train on requests", exact: true });
    await expect(training).toBeEnabled();
    await training.click();
    await expect(training).toBeChecked();
    await expect.poll(() => cloud.requests("PATCH /api/v1/account/privacy").map((request) => request.body)).toEqual([
      { regionPolicy: "global" },
      { allowTraining: true },
    ]);

    const scroll = settings.locator(".settings-content");
    await scroll.evaluate((content) => content.scrollTo({ top: 0 }));
    await page.screenshot({ path: info.outputPath("pass-settings-billing-subscribed.png") });
    await desktop.shot("pass-settings-billing-subscribed.png");
    await desktop.look("dark");
    await page.screenshot({ path: info.outputPath("pass-settings-billing-dark.png") });
    await desktop.shot("pass-settings-billing-dark.png");
    await desktop.look("light");
    await scroll.evaluate((content) => content.scrollTo({ top: content.scrollHeight }));
    await page.screenshot({ path: info.outputPath("pass-settings-billing-end.png") });
    await desktop.shot("pass-settings-billing-end.png");

    // In Arabic the page mirrors, and nothing runs out of it.
    await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
    await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
    await scroll.evaluate((content) => content.scrollTo({ top: 0 }));
    await expect(card("pass_plus").getByRole("button")).toHaveText("الخطة الحالية");
    await expect(pane.locator(".account-balances")).not.toContainText("Resets");
    expect(await contained(pane)).toBe(true);
    await page.screenshot({ path: info.outputPath("pass-settings-billing-ar.png") });
    await desktop.shot("pass-settings-billing-ar.png");
    await page.evaluate(() => window.haarness.preferences({ language: "en" }));
    await expect(page.locator("html")).toHaveAttribute("dir", "ltr");

    await settings.getByRole("button", { name: "Close settings", exact: true }).click();
    await page.getByRole("combobox", { name: "Model", exact: true }).click();
    await expect(page.locator("[role=option][data-value$='deepseek-v4-pro']")).toBeVisible();
    expect(errors).toEqual([]);
  } finally {
    await desktop?.stop();
    cloud.close();
  }
});

test("Settings shows the plans before sign-in, and a team's to who may buy them", async ({}, info) => {
  test.setTimeout(240_000);
  const visitors = await passCloud(models, { included: 0, purchased: 0 });
  const members = await passCloud(models, { included: 0, purchased: 5000 }, { teamRole: "billing" });
  const apps: DesktopApp[] = [];
  try {
    visitors.sells(false);
    const signedOut = await startDesktopApp("cloud-visitor", { env: (folder) => visitors.signedOut(folder) });
    apps.push(signedOut);
    const open = async ({ page }: DesktopApp) => {
      await page.getByRole("button", { name: "Settings", exact: true }).click();
      await page.locator("dialog.settings-dialog").getByRole("button", { name: "Plan & billing", exact: true }).click();
      return page.locator(".billing-settings");
    };
    // The account dialog leads there without a sign-in. A price list that
    // could not be read says so and is read again on request.
    await signedOut.page.getByRole("button", { name: "Sign in to Pengby", exact: true }).click();
    const dialog = signedOut.page.locator("dialog.account-dialog");
    await expect(dialog.getByRole("button", { name: "See plans", exact: true })).toBeVisible();
    await signedOut.page.screenshot({ path: info.outputPath("pass-account-signed-out.png") });
    await signedOut.shot("pass-account-signed-out.png");
    await dialog.getByRole("button", { name: "See plans", exact: true }).click();
    await expect(dialog).toBeHidden();
    const preview = signedOut.page.locator(".billing-settings");
    await expect(preview).toContainText("Plans could not be loaded.");
    await expect(preview.locator("article[data-plan]")).toHaveCount(0);
    await signedOut.shot("pass-settings-no-prices.png");
    visitors.sells(true);
    await preview.getByRole("button", { name: "Retry", exact: true }).click();
    await expect(preview.locator("article[data-plan]")).toHaveCount(3);
    await expect(preview).not.toContainText("Plans could not be loaded.");
    // So does the application menu, on a Mac.
    if (process.platform === "darwin") {
      await signedOut.page.getByRole("button", { name: "Close settings", exact: true }).click();
      await expect(preview).toBeHidden();
      await signedOut.app.evaluate(({ BrowserWindow, Menu }) => {
        // The menu acts for the window in front, which a test's may not be.
        const front = BrowserWindow.getFocusedWindow;
        BrowserWindow.getFocusedWindow = () => BrowserWindow.getAllWindows()[0];
        try {
          // "&&" is how a menu is told to show one "&".
          Menu.getApplicationMenu()!.items[0].submenu!.items.find((item) => item.label === "Plan && billing…")!.click();
        } finally {
          BrowserWindow.getFocusedWindow = front;
        }
      });
    }
    await expect(preview.getByRole("heading", { name: "Pengby Pass & Cloud", exact: true })).toBeVisible();
    await expect(preview).toContainText("28 curated coding models from $10/month, plus Cloud workspaces that keep running when your laptop sleeps. New accounts start with 1,000 free AI credits.");
    await expect(preview.getByRole("button", { name: "Sign in to Pengby", exact: true })).toBeVisible();
    await expect(preview.locator("article[data-plan]")).toHaveCount(3);
    await expect(preview.locator("article[data-plan] button")).toHaveCount(0);
    expect(visitors.requests().filter((request) => request.signedIn)).toEqual([]);
    await signedOut.page.screenshot({ path: info.outputPath("pass-settings-signed-out.png") });
    await signedOut.shot("pass-settings-signed-out.png");

    const teamApp = await startDesktopApp("cloud-team", { env: (folder) => members.signedIn(folder) });
    apps.push(teamApp);
    const opened = await browserPages(teamApp);
    const pane = await open(teamApp);
    await expect(pane.locator("article[data-plan]")).toHaveCount(3);
    await pane.getByRole("combobox", { name: "Account", exact: true }).click();
    await teamApp.page.getByRole("option", { name: "Acme", exact: true }).click();

    // A team buys one plan by the seat. Who pays may not set its privacy.
    const team = pane.locator("article[data-plan=pass_team]");
    await expect(team).toContainText("$20/ seat / month");
    await expect(pane.locator("article[data-plan]")).toHaveCount(1);
    await expect(pane.getByTestId("privacy-read-only")).toBeVisible();
    await expect(pane.getByRole("radio", { name: "Global", exact: true })).toBeDisabled();
    const seats = team.getByRole("spinbutton", { name: "Seats", exact: true });
    const total = team.locator("output");
    await expect(total).toHaveText("$40 / month");
    // The total follows what is typed, as long as it can be bought.
    await seats.fill("4");
    await expect(total).toHaveText("$80 / month");
    await seats.fill("1");
    await expect(total).toHaveText("$80 / month");
    await expect(seats).toHaveValue("1");
    await seats.blur();
    await expect(seats).toHaveValue("2");
    await expect(total).toHaveText("$40 / month");
    await seats.press("ArrowUp");
    await expect(total).toHaveText("$60 / month");
    // Opening the account dialog reads the prices again; the seats stay.
    const lists = () => members.requests("GET /api/v1/billing/plans").length;
    const read = lists();
    await teamApp.page.evaluate(() => window.dispatchEvent(new Event("haarness:account")));
    await expect.poll(lists).toBeGreaterThan(read);
    await teamApp.page.locator("dialog.account-dialog").getByRole("button", { name: "Done", exact: true }).click();
    await expect(seats).toHaveValue("3");
    await expect(total).toHaveText("$60 / month");
    await teamApp.page.screenshot({ path: info.outputPath("pass-settings-team.png") });
    await teamApp.shot("pass-settings-team.png");
    await team.getByRole("button", { name: "Get Team", exact: true }).click();
    await expect.poll(opened).toEqual([stripePages.checkout]);
    const [bought] = members.requests("POST /api/v1/billing/checkout");
    expect(bought.body).toEqual({ kind: "subscription", planCode: "pass_team", interval: "month", seats: 3, accountId: acme });
    for (const { errors } of apps) expect(errors).toEqual([]);
  } finally {
    for (const app of apps) await app.stop();
    visitors.close();
    members.close();
  }
});

test("the free trial starts from the account dialog, and nothing is bought for an account that is no longer active", async ({}, info) => {
  test.setTimeout(180_000);
  const free = { included: 0, purchased: 5000, trial: "available" as const };
  const cloud = await passCloud(models, free, { teamRole: "owner" });
  let desktop: DesktopApp | undefined;
  try {
    desktop = await startDesktopApp("cloud-trial", { env: (folder) => cloud.signedIn(folder) });
    const { page, errors } = desktop;
    const opened = await browserPages(desktop);
    await expect.poll(() => cloud.watched(), { timeout: 30_000 }).toBe(true);
    await page.getByRole("button", { name: "Sam Rivera", exact: true }).click();
    const account = page.locator("dialog.account-dialog");
    await expect(account).toContainText("The trial needs a card but charges nothing");
    await page.screenshot({ path: info.outputPath("pass-account-trial.png") });
    await desktop.shot("pass-account-trial.png");
    await account.getByTestId("start-trial").click();
    await expect.poll(opened).toEqual([stripePages.checkout]);
    const checkouts = () => cloud.requests("POST /api/v1/billing/checkout");
    expect(checkouts().map((request) => request.body)).toEqual([{ kind: "trial", accountId: own }]);

    // A card already used for a trial: nothing is left to finish.
    await expect(account.getByTestId("checkout-note")).toBeVisible();
    cloud.become({ ...free, trial: "refused" });
    await expect(account).toContainText("Your free trial didn't start");
    await expect(account.getByTestId("checkout-note")).toHaveCount(0);
    await expect(account.getByTestId("start-trial")).toHaveCount(0);

    // A sign-in in a terminal made another account the active one, and no
    // window has heard of it: the purchase is refused before Cloud is asked
    // for it, and the page then shows whose account it is.
    await account.getByRole("button", { name: "Plan & billing", exact: true }).click();
    const pane = page.locator(".billing-settings");
    const buy = pane.locator("article[data-plan=pass_plus]").getByRole("button", { name: "Get Pass Plus", exact: true });
    await expect(buy).toBeEnabled();
    cloud.signInAs(acme);
    await buy.click();
    await expect(pane.getByRole("alert")).toHaveText("The active account changed. Refresh and try again.");
    await expect(pane.locator("article[data-plan]")).toHaveCount(1);
    await expect(pane.locator("article[data-plan=pass_team]")).toBeVisible();
    await desktop.shot("pass-account-changed.png");
    expect(checkouts()).toHaveLength(1);
    expect(await opened()).toHaveLength(1);
    expect(errors).toEqual([]);
  } finally {
    await desktop?.stop();
    cloud.close();
  }
});
