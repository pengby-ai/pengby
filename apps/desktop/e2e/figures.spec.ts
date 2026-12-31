import { test, expect } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";

/*
 * Diagrams, charts and formulas a reply writes are drawn where they stand.
 * HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

const DIAGRAM = "```mermaid\nflowchart LR\n  A[Request] --> B{Cached?}\n  B -->|yes| C[Serve copy]\n  B -->|no (miss)| D[Call render(page)]\n  D --> E[(Store)]\n  E --> C\n```";
const CHART =
  '```vega-lite\n{\n  "title": "Response time by day",\n  "data": {"values": [\n' +
  ["Mon", "Tue", "Wed", "Thu", "Fri"]
    .flatMap((day, index) => [
      `    {"day": "${day}", "ms": ${[212, 198, 240, 176, 150][index]}, "cache": "cold"}`,
      `    {"day": "${day}", "ms": ${[64, 58, 71, 49, 42][index]}, "cache": "warm"}`,
    ])
    .join(",\n") +
  '\n  ]},\n  "mark": "bar",\n  "height": 170,\n  "encoding": {\n    "x": {"field": "day", "type": "nominal", "sort": null, "title": null, "axis": {"labelAngle": 0}},\n    "xOffset": {"field": "cache"},\n    "y": {"field": "ms", "type": "quantitative", "title": "Milliseconds"},\n    "color": {"field": "cache", "type": "nominal", "title": "Cache"}\n  }\n}\n```';
const MATH =
  "A hit costs $t_h$ and a miss $t_m$, so with a hit rate $p$ the average is\n\n$$\nE[t] = p\\,t_h + (1 - p)\\,t_m, \\qquad p = \\frac{\\text{hits}}{\\text{hits} + \\text{misses}}\n$$\n\nAt \\(p = 0.9\\) a page costs about $5 less a day to serve.";

let desktop: DesktopApp;
let release: () => void = () => {};
const line = (when: RegExp, say: string, more = {}) => ({ when, say, title: "Page cache", ...more });

test.beforeAll(async () => {
  test.setTimeout(240_000);
  desktop = await startDesktopApp("figures", {
    project: "orchard",
    lines: [
      line(/how does the page cache/i, `Each page is looked up first, and drawn only when it is missing:\n\n${DIAGRAM}\n\n${MATH}\n\n${CHART}\n\nThursday and Friday gained the most.`),
      line(/broken one/i, "This one has a slip nobody can guess:\n\n```mermaid\nflowchart LR\n  A[Start --> B{\n```\n\nAnd its data lives elsewhere:\n\n```vegalite\n{\"mark\": \"bar\", \"data\": {\"url\": \"https://example.test/rows.csv\"}}\n```\n\nThe text goes on."),
      line(/slowly/i, `First the plan.\n\n${DIAGRAM}\n\nThen the end.`, { pace: { characters: 12, every: 40 } }),
      line(/hostile/i, 'Look:\n\n```mermaid\nflowchart LR\n  A["<img src=x onerror=window.hurt=1>"] --> B\n  click A "javascript:window.hurt=1"\n  click B href "https://example.test/" _blank\n```'),
      line(/slider/i, '```vega-lite\n{"params":[{"name":"least","value":2,"bind":{"input":"range","min":0,"max":5,"step":1}}],"data":{"values":[{"a":"x","n":1},{"a":"y","n":3},{"a":"z","n":5}]},"transform":[{"filter":"datum.n >= least"}],"mark":"bar","encoding":{"x":{"field":"a","type":"nominal"},"y":{"field":"n","type":"quantitative"}}}\n```'),
    ],
  });
});
test.afterAll(async () => {
  release();
  await desktop?.stop();
});

const reply = () => desktop.page.locator(".message.assistant").last();
const block = (kind: "diagram" | "chart") => reply().locator(`pre:has(> .figure[data-kind="${kind}"])`);

test("a diagram, a chart and formulas are drawn in the reply, in both appearances", async () => {
  const { page } = desktop;
  await desktop.look("dark");
  await desktop.open("Page cache");
  await desktop.send("How does the page cache work?");
  await expect(block("diagram")).toHaveAttribute("data-figure", "shown");
  await expect(block("chart")).toHaveAttribute("data-figure", "shown");
  // Repaired on the way: brackets in a link's label and in a node's.
  await expect(block("diagram").locator(".figure-canvas svg")).toContainText("Call render(page)");
  await expect(block("diagram").locator(".figure-canvas svg")).toContainText("no (miss)");
  await expect(block("chart").locator(".figure-canvas svg")).toContainText("Response time by day");
  await expect(reply().locator(".math")).toHaveCount(5);
  await expect(reply().locator(".math-display .katex-display")).toHaveCount(1);
  await expect(reply()).toContainText("about $5 less a day");
  // The code is still there, out of sight.
  await expect(block("diagram").locator("> code")).toBeHidden();
  await page.setViewportSize({ width: 1280, height: 1240 });
  const colors = () => block("diagram").locator(".figure-canvas svg").evaluate((svg) => getComputedStyle(svg.querySelector("rect, path")!).stroke);
  await page.locator(".transcript").hover();
  await desktop.shot("desktop-diagrams-dark.png");
  const dark = await colors();
  await desktop.look("light");
  await expect.poll(colors).not.toBe(dark);
  await expect(block("chart")).toHaveAttribute("data-figure", "shown");
  await desktop.shot("desktop-diagrams-light.png");
  await page.setViewportSize({ width: 1280, height: 900 });
  await desktop.look("dark");
  expect(desktop.errors).toEqual([]);
});

test("a chart answers the pointer, and its source shows and hides", async () => {
  const { page } = desktop;
  await block("chart").scrollIntoViewIfNeeded();
  await block("chart").locator(".figure-canvas").hover();
  await expect(block("chart").locator(".figure-stage:not([hidden]) svg")).toBeVisible();
  await block("chart").locator(".figure-stage .mark-rect path").first().hover();
  await expect(page.locator(".chart-tooltip")).toContainText("212");
  await desktop.shot("figure-chart-tooltip.png");
  await page.mouse.move(5, 5);
  await expect(page.locator(".chart-tooltip")).toHaveCount(0);
  await block("diagram").scrollIntoViewIfNeeded();
  await block("diagram").hover();
  await block("diagram").getByRole("button", { name: "View source" }).click();
  await expect(block("diagram").locator("> code")).toBeVisible();
  await expect(block("diagram").locator(".figure")).toBeHidden();
  await block("diagram").getByRole("button", { name: "Show diagram" }).click();
  await expect(block("diagram").locator(".figure")).toBeVisible();
});

test("the viewer zooms, moves, copies the source and saves the drawing", async () => {
  const { page, app, temporary } = desktop;
  await block("diagram").hover();
  await block("diagram").getByRole("button", { name: "Expand" }).click();
  const viewer = page.getByRole("dialog", { name: "Diagram" });
  await expect(viewer).toBeVisible();
  const paper = viewer.locator(".figure-viewer-paper");
  const width = async () => (await paper.boundingBox())!.width;
  await desktop.shot("figure-viewer-dark.png");
  const fitted = await width();
  await viewer.getByRole("button", { name: "Zoom in" }).click();
  expect(await width()).toBeGreaterThan(fitted * 1.2);
  const before = (await paper.boundingBox())!;
  await page.mouse.move(640, 450);
  await page.mouse.down();
  await page.mouse.move(700, 480, { steps: 4 });
  await page.mouse.up();
  expect((await paper.boundingBox())!.x - before.x).toBeGreaterThan(40);
  await page.keyboard.press("0");
  await expect.poll(width).toBeCloseTo(fitted, 0);
  await viewer.getByRole("button", { name: "Copy source" }).click();
  await expect(viewer.getByRole("button", { name: "Copied" })).toBeVisible();
  expect(await app.evaluate(({ clipboard }) => clipboard.readText())).toContain("D[Call render(page)]");
  for (const kind of ["svg", "png"]) {
    const path = join(temporary, `figure.${kind}`);
    await app.evaluate(({ dialog }, filePath) => {
      dialog.showSaveDialog = async () => ({ canceled: false, filePath });
    }, path);
    await viewer.getByRole("button", { name: kind.toUpperCase(), exact: true }).click();
    await expect.poll(() => readFile(path).then((bytes) => bytes.length, () => 0)).toBeGreaterThan(1000);
    const bytes = await readFile(path);
    if (kind === "svg") {
      const text = bytes.toString();
      expect(text).toContain("Call render(page)");
      // Plain values any program reads.
      expect(text).not.toMatch(/var\(|color\(|foreignObject/);
    } else expect(bytes.subarray(1, 4).toString()).toBe("PNG");
  }
  await page.keyboard.press("Escape");
  await expect(viewer).toHaveCount(0);
  await expect(block("diagram").getByRole("button", { name: "Expand" })).toBeFocused();
});

test("what cannot be drawn stays readable code and says why", async () => {
  await desktop.send("Show me the broken one");
  const blocks = reply().locator("pre");
  await expect(blocks).toHaveCount(2);
  await expect(blocks.first()).toHaveAttribute("data-figure", "failed");
  await expect(blocks.first().locator("> code")).toBeVisible();
  await expect(blocks.first()).toContainText("This diagram could not be drawn, so its source is shown instead.");
  await expect(blocks.last()).toContainText("This chart loads its data from another address, so its source is shown instead.");
  await expect(reply()).toContainText("The text goes on.");
  await desktop.shot("figure-failed-dark.png");
});

test("while a diagram is being written its code stands in, and nothing half drawn shows", async () => {
  const { page } = desktop;
  await page.evaluate(() => {
    const seen: string[] = [];
    Object.assign(window, { seen });
    new MutationObserver(() => {
      const last = [...document.querySelectorAll<HTMLElement>(".transcript pre")].at(-1);
      const state = last?.dataset.figure;
      // From the new reply's first line on: the last block before it is an earlier reply's.
      if (state && seen.at(-1) !== state && (seen.length || state === "writing")) seen.push(state);
    }).observe(document.querySelector(".transcript")!, { subtree: true, childList: true, attributes: true, characterData: true });
  });
  const composer = page.locator(".composer textarea");
  await composer.fill("Draw it slowly");
  await composer.press("Enter");
  await expect(page.locator('pre[data-figure="writing"]')).toBeVisible();
  await expect(page.locator('pre[data-figure="writing"] .figure')).toHaveCount(0);
  await desktop.shot("figure-writing-dark.png");
  await desktop.settled();
  await expect(block("diagram")).toHaveAttribute("data-figure", "shown");
  const states = await page.evaluate(() => (window as unknown as { seen: string[] }).seen);
  expect(states).not.toContain("failed");
  expect(states.slice(states.lastIndexOf("writing"))).toContain("shown");
});

test("markup and script in a diagram stay text; its links go through the usual check", async () => {
  const { page } = desktop;
  await desktop.send("A hostile diagram");
  await expect(block("diagram")).toHaveAttribute("data-figure", "shown");
  await expect(block("diagram").locator("img, script, style, foreignObject")).toHaveCount(0);
  expect(await block("diagram").evaluate((element) => /javascript:/i.test(element.querySelector(".figure")!.outerHTML))).toBe(false);
  expect(await page.evaluate(() => (window as unknown as { hurt?: number }).hurt)).toBeUndefined();
});

test("a chart's own controls work", async () => {
  await desktop.send("One with a slider");
  await expect(block("chart").locator(".figure-stage:not([hidden])")).toBeVisible();
  const bars = block("chart").locator(".mark-rect path");
  await expect(bars).toHaveCount(2);
  await block("chart").locator('input[type="range"]').fill("5");
  await expect(bars).toHaveCount(1);
  expect(desktop.errors).toEqual([]);
});
