import { test, expect, type Page } from "@playwright/test";
import { mkdir, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { loadNativeDrags, nativeDrag, type DragItem } from "./fixtures/native-drag";

/*
 * Files dragged from a Dock stack or Finder, as macOS hands them to the app:
 * a pasteboard of the drag's own goes to the window's view, through Chromium,
 * to the page. HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.skip(process.platform !== "darwin", "AppKit's drags are macOS's");
test.describe.configure({ mode: "serial" });

const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aQx8AAAAASUVORK5CYII=", "base64");
const PDF = Buffer.from("%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[]/Count 0>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n");
const BINARY = Buffer.from([0x50, 0x4b, 3, 4, 0, 0, 0xff, 0xfe]);

let desktop: DesktopApp;
let outside: string;
const composer = () => desktop.page.locator(".composer textarea");
const chips = () => desktop.page.locator(".composer-attachments > span");
const mentions = () => desktop.page.getByLabel("Attached context", { exact: true }).locator(".prompt-context-item");
const inside = (name: string) => join(desktop.workspace, name);
const drop = (items: DragItem[], late?: DragItem[]) => nativeDrag(desktop.app, composer(), items, { late });
const removeChips = async () => {
  while (await chips().count()) await chips().first().getByRole("button").click();
};

test.beforeAll(async () => {
  test.setTimeout(300_000);
  // The project is the folder whose stack the files are dragged from.
  desktop = await startDesktopApp("native-drag", { project: "Downloads", files: { "tide notes.md": "# Tides\n" } });
  outside = join(desktop.temporary, "Other files");
  await mkdir(join(outside, "folder"), { recursive: true });
  for (const [name, bytes] of [["guide.pdf", PDF], ["pier.png", PNG], ["voice.m4a", PDF], ["budget.xlsx", BINARY], ["site.zip", BINARY]] as const) {
    await writeFile(inside(name), bytes);
    await writeFile(join(outside, name), bytes);
  }
  await loadNativeDrags(desktop.app);
  await desktop.open("Harbour");
});
test.afterAll(() => desktop?.stop());
test.afterEach(() => expect(desktop.errors).toEqual([]));

test("a PDF, an image and a recording out of a stack attach, by path or by file reference", async () => {
  await nativeDrag(desktop.app, composer(), [{ file: inside("guide.pdf") }], {
    hover: async () => {
      await expect(desktop.page.locator(".conversation")).toHaveClass(/file-drop-active/);
      await desktop.shot("stack-drag-over.png");
    },
  });
  await expect(chips()).toHaveText(["guide.pdf"]);
  await drop([{ reference: join(outside, "pier.png") }, { file: inside("voice.m4a") }]);
  await expect(chips()).toHaveText(["guide.pdf", "pier.png", "voice.m4a"]);
  await expect(chips().nth(1).locator("img")).toBeVisible();
  await expect(composer()).toHaveValue("");
  await desktop.shot("stack-dropped.png");
  // What is attached is the file itself.
  const drafts = await desktop.page.evaluate(() => Array.from(document.querySelectorAll<HTMLImageElement>(".composer-attachments img"), (image) => image.src));
  expect(drafts[0]).toContain(PNG.toString("base64"));
  await removeChips();
});

test("a file that is not media goes in by its path, whole outside the project, and a text file in it is mentioned", async () => {
  await drop([{ file: inside("budget.xlsx") }, { file: inside("site.zip") }]);
  await expect(composer()).toHaveValue("budget.xlsx site.zip");
  await composer().fill("");
  await drop([{ reference: join(outside, "budget.xlsx") }]);
  await expect(composer()).toHaveValue(JSON.stringify(join(outside, "budget.xlsx")));
  await composer().fill("");
  await drop([{ file: join(outside, "folder") }]);
  await expect(composer()).toHaveValue(JSON.stringify(join(outside, "folder")));
  await composer().fill("");
  await drop([{ file: inside("tide notes.md") }]);
  await expect(mentions()).toHaveCount(1);
  await expect(mentions()).toContainText("tide notes.md");
  await expect(composer()).toHaveValue("");
  await mentions().getByRole("button", { name: /Remove/ }).click();
  await expect(chips()).toHaveCount(0);
});

test("files a drag lists only after it arrived are taken as files, not as their names", async () => {
  for (const [name, beside] of [["guide.pdf", true], ["pier.png", false]] as const) {
    const words = beside ? { text: name } : {};
    await drop(beside ? [words] : [], [{ file: inside(name), ...words }]);
    await expect(chips()).toHaveText([name]);
    await expect(composer()).toHaveValue("");
    await removeChips();
  }
  await drop([{ text: "budget.xlsx" }], [{ file: join(outside, "budget.xlsx"), text: "budget.xlsx" }]);
  await expect(composer()).toHaveValue(JSON.stringify(join(outside, "budget.xlsx")));
  await composer().fill("");
});

test("words and links are dropped as words, and a drag with nothing in it says so", async () => {
  await drop([{ text: "guide.pdf is the one to read" }]);
  await expect(composer()).toHaveValue("guide.pdf is the one to read");
  await composer().fill("");
  await drop([{ url: "https://example.com/tides", text: "https://example.com/tides" }]);
  await expect(composer()).toHaveValue("https://example.com/tides");
  await composer().fill("");
  await expect(chips()).toHaveCount(0);
  await drop([]);
  await expect(desktop.page.getByText("Nothing was attached: the drag brought no file.")).toBeVisible();
  await expect(composer()).toHaveValue("");
});

test("the side chat takes an image out of a stack, and says what it does not take", async () => {
  const { page, app } = desktop;
  await desktop.send("The harbour at dusk");
  await composer().fill("/btw which pier?");
  await composer().press("Enter");
  const panel = page.locator(".side-chat-panel");
  await expect(panel).toContainText("Echo: which pier?");
  const box = panel.locator("[data-side-chat-input]");
  const images = panel.locator(".side-chat-images .attachment-chip");
  await nativeDrag(app, box, [{ text: "pier.png" }], { late: [{ file: inside("pier.png"), text: "pier.png" }] });
  await expect(images).toHaveText(["pier.png"]);
  await nativeDrag(app, box, [{ file: inside("guide.pdf") }]);
  await expect(page.getByText("A side chat takes only images.")).toBeVisible();
  await expect(images).toHaveCount(1);
  await expect(box).toHaveValue("");
  await desktop.shot("stack-side-chat.png");
});

test("Quick Entry takes files out of a stack along with its message", async () => {
  test.setTimeout(180_000);
  const { app, page } = desktop;
  type Hook = { haarnessQuickEntry: { toggle(): Promise<void>; inspect(): { open: boolean; window?: number } } };
  await app.evaluate(() => (globalThis as unknown as Hook).haarnessQuickEntry.toggle());
  const { window } = await app.evaluate(() => (globalThis as unknown as Hook).haarnessQuickEntry.inspect());
  const quick = app.windows().find((item) => item.url().endsWith("/quick-entry.html")) as Page;
  const box = quick.getByRole("textbox", { name: "Message", exact: true });
  const files = quick.locator(".quick-entry-file");
  const onto = (items: DragItem[], late?: DragItem[]) => nativeDrag(app, box, items, { late, window });
  await onto([{ file: inside("guide.pdf") }, { file: inside("pier.png") }]);
  await expect(files).toHaveText(["guide.pdf", "pier.png"]);
  await expect(box).toHaveValue("");
  await expect(quick.getByRole("button", { name: "Send message", exact: true })).toBeEnabled();
  await quick.getByRole("button", { name: "Remove guide.pdf", exact: true }).click();
  await expect(files).toHaveText(["pier.png"]);
  await onto([{ text: "budget.xlsx" }], [{ file: join(outside, "budget.xlsx"), text: "budget.xlsx" }]);
  await expect(box).toHaveValue(JSON.stringify(join(outside, "budget.xlsx")));
  await onto([]);
  await expect(quick.getByRole("status")).toHaveText("Nothing was attached: the drag brought no file.");
  if (process.env.HAARNESS_SHOTS) await quick.screenshot({ path: join(process.env.HAARNESS_SHOTS, "stack-quick-entry.png"), omitBackground: true });
  await box.press("End");
  await quick.keyboard.type(" sums the pier");
  await expect(quick.getByRole("status")).toHaveCount(0);
  await quick.keyboard.press("Enter");
  await expect(page.locator(".message.user").last()).toContainText("sums the pier", { timeout: 60_000 });
  await expect(page.locator(".message.user").last()).toContainText(basename(outside));
  await expect(page.locator('.transcript img[alt="Attached image"]')).toHaveCount(1);
  await expect(chips()).toHaveCount(0);
  await expect(files).toHaveCount(0);
});
