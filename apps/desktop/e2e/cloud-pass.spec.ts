import { test, expect, type Locator } from "@playwright/test";
import { passCloud } from "./fixtures/pass-cloud";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";

// A Pass, end to end in the real window: what the model picker lists before
// and after it is bought in the browser, without reloading anything, and what
// the account dialog says of the plan and its usage windows. The Cloud is a
// stand-in (fixtures/pass-cloud.ts), so this runs without one.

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
