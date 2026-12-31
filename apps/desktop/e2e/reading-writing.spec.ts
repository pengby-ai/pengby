import { test, expect } from "@playwright/test";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { keepMenus, lastMenu, pickNative, readWork } from "./fixtures/main-process";

/*
 * Finding a place in a long chat, a comment on a reply, code and dropped
 * files in the message box, the way back to the chat before, and the unread
 * dot. HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

let desktop: DesktopApp;
const LONG = "Please go through every place the harbour lights are switched and list what each of them does at dusk";
const box = () => desktop.page.locator(".composer textarea");

test.beforeAll(async () => {
  test.setTimeout(300_000);
  desktop = await startDesktopApp("reading", {
    project: "harbour",
    lines: [{ when: /harbour lights/i, title: "Dusk", say: "Each lamp turns on by itself at dusk. The north pier waits for the keeper." }],
  });
  await desktop.look("dark");
  await desktop.open("Dusk");
  for (const text of [LONG, "And the harbour lights at dawn?", "Which harbour lights need a keeper?"]) await desktop.send(text);
});
test.afterAll(() => desktop?.stop());

test("the outline of a chat takes the width it is dragged to, and keeps it", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  const outline = page.locator(".outline");
  const lane = (await outline.locator(".outline-lane").boundingBox())!;
  await page.mouse.move(lane.x + lane.width / 2, lane.y + 12, { steps: 4 });
  const panel = page.locator(".outline-panel");
  await expect(panel).toBeVisible();
  const before = (await panel.boundingBox())!.width;
  const edge = page.getByRole("separator", { name: "Resize chat outline" });
  const at = (await edge.boundingBox())!;
  const left = (await panel.boundingBox())!.x >= at.x - 12;
  await page.mouse.move(at.x + at.width / 2, at.y + 40);
  await page.mouse.down();
  await page.mouse.move(at.x + (left ? -120 : 120), at.y + 44, { steps: 8 });
  await desktop.shot("outline-wide-dark.png");
  await page.mouse.up();
  await expect.poll(async () => Math.round((await panel.boundingBox())!.width)).toBeGreaterThan(before + 90);
  const wide = Math.round((await panel.boundingBox())!.width);
  await edge.focus();
  await edge.press("Home");
  await expect.poll(async () => Math.round((await panel.boundingBox())!.width)).not.toBe(wide);
  await page.keyboard.press("Escape");
  await page.mouse.move(640, 860);
});

test("words selected in a reply can be commented on from the right-click menu", async () => {
  const { page } = desktop;
  const words = page.locator(".message.assistant p").last();
  await words.scrollIntoViewIfNeeded();
  const select = () =>
    words.evaluate((element) => {
      const range = document.createRange();
      range.selectNodeContents(element);
      getSelection()!.removeAllRanges();
      getSelection()!.addRange(range);
    });
  await select();
  await pickNative(desktop, () => words.click({ button: "right" }), "Add comment");
  const card = page.locator(".reply-comment-card");
  await expect(card).toBeVisible();
  await expect(card.getByRole("textbox")).toBeFocused();
  await desktop.shot("reply-comment-menu-dark.png");
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  // Words of the person's own offer no comment.
  await keepMenus(desktop);
  const own = page.locator(".message.user").last();
  await own.evaluate((element) => getSelection()!.selectAllChildren(element));
  await own.click({ button: "right" });
  await expect.poll(() => lastMenu(desktop)).toEqual(["Copy"]);
});

test("three backticks close themselves, and Undo takes that back", async () => {
  const { page } = desktop;
  await box().fill("");
  await box().pressSequentially("Look:");
  await page.keyboard.press("Shift+Enter");
  await box().pressSequentially("```ts");
  await page.keyboard.press("Enter");
  await box().pressSequentially("lit = true");
  await expect(box()).toHaveValue("Look:\n```ts\nlit = true\n```");
  await desktop.shot("code-fence-dark.png");
  await page.keyboard.press("ControlOrMeta+z");
  await expect(box()).not.toHaveValue("Look:\n```ts\nlit = true\n```");
  await box().fill("");
});

test("a dropped file without a path comes in as text, and one that is not text is named", async () => {
  const { page } = desktop;
  const drop = (name: string, bytes: number[], bare: boolean) =>
    page.locator(".composer").evaluate(
      (element, [name, bytes, bare]) => {
        const data = new DataTransfer();
        data.items.add(new File([new Uint8Array(bytes)], name));
        for (const type of ["dragenter", "dragover", "drop"]) {
          const event = new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: data });
          // A stack in the Dock says nothing of what it carries.
          if (bare) Object.defineProperty(event, "dataTransfer", { value: { types: [], files: data.files, items: [], dropEffect: "none", getData: () => "" } });
          element.dispatchEvent(event);
        }
      },
      [name, bytes, bare] as const,
    );
  await drop("tide-table.csv", [...Buffer.from("hour,height\n6,2.4\n")], true);
  await expect(page.locator(".composer")).toContainText("tide-table.csv");
  await drop("tides.sqlite", [0, 1, 2, 0, 255, 254, 0], false);
  await expect(page.getByText(/tides\.sqlite/).first()).toBeVisible();
  await desktop.shot("file-drop-dark.png");
  await box().fill("Read the harbour lights table");
  await box().press("Enter");
  await desktop.settled();
  const items = await desktop.client.listItems((await desktop.client.listThreads()).find((item) => item.title === "Dusk")!.id);
  const sent = items.findLast((item) => item.data.type === "user_message")!.data as { text: string };
  expect(sent.text).toContain("6,2.4");
});

test("back and forward walk the chats shown, by button, keys and mouse", async () => {
  const { page } = desktop;
  await desktop.open("Second chat");
  const title = page.locator(".session-row.selected");
  await expect(title).toContainText("Second chat");
  await page.getByRole("button", { name: "Go back", exact: true }).click();
  await expect(title).toContainText("Dusk");
  await expect(page.getByRole("button", { name: "Go forward", exact: true })).toBeEnabled();
  await page.keyboard.press("ControlOrMeta+]");
  await expect(title).toContainText("Second chat");
  await page.keyboard.press("ControlOrMeta+[");
  await expect(title).toContainText("Dusk");
  await page.evaluate(() => {
    for (const type of ["mousedown", "mouseup"]) document.body.dispatchEvent(new MouseEvent(type, { button: 4, bubbles: true, cancelable: true }));
  });
  await expect(title).toContainText("Second chat");
});

test("a chat marked unread keeps its dot until it is opened again", async () => {
  const { page } = desktop;
  // Each chat is looked at once, so nothing that finished meanwhile counts.
  for (const name of ["Dusk", "Second chat"]) await page.locator(".sessions").getByRole("button", { name, exact: true }).click();
  await expect.poll(() => readWork(desktop, (it) => it.badge())).toBe(0);
  const row = page.locator(".session-row").filter({ hasText: "Dusk" });
  await pickNative(desktop, () => row.click({ button: "right" }), "Mark as unread");
  await expect(row.locator(".session-status.unread")).toBeVisible();
  await expect.poll(() => readWork(desktop, (it) => it.badge())).toBe(process.platform === "darwin" ? 1 : 0);
  await desktop.shot("unread-dark.png");
  await row.getByRole("button", { name: "Dusk", exact: true }).click();
  await expect(row.locator(".session-status.unread")).toHaveCount(0);
  await expect.poll(() => readWork(desktop, (it) => it.badge())).toBe(0);
});
