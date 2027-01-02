import { test, expect, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import type { Line } from "./fixtures/scripted-model";

/*
 * Steering the agent has not read yet, in the tray above the message box:
 * edited, moved to the queue and removed there, and in the conversation once
 * it was read. Then what the latest message sent offers when its work is over:
 * Edit & resend and Retry. The real window and server, with a model that keeps
 * what it was asked, so what was taken back is seen never to reach it.
 *
 * HAARNESS_SHOTS=<folder> keeps the pictures.
 */
let desktop: DesktopApp;
let page: Page;
test.describe.configure({ mode: "serial" });

/** Work that goes on until `pass` lets it end: one command, waiting for a
 * file outside the project. */
const LINES: Line[] = [
  {
    when: /check the harbour lights/i,
    title: "Harbour lights",
    call: { name: "bash", arguments: { command: "sh lights.sh" } },
    say: "All 14 lights answer.",
  },
  {
    when: /write the log/i,
    title: "Log",
    call: { name: "bash", arguments: { command: "echo 'one line' >> log.txt" } },
    say: "The log has its line.",
  },
  { when: /say good morning/i, title: "Morning", say: "Good morning." },
];
const git = (cwd: string, ...args: string[]) =>
  execFileSync("git", ["-c", "user.name=Ada", "-c", "user.email=ada@example.invalid", ...args], { cwd, stdio: "ignore" });
/** Writes the script the work runs; its file to wait for is in `temporary`. */
function lights(temporary: string, folder: string) {
  mkdirSync(join(temporary, "gates"), { recursive: true });
  writeFileSync(
    join(folder, "lights.sh"),
    `echo "Asking each light"\nuntil [ -f "${join(temporary, "gates")}/$(cat gate.txt)" ]; do sleep 0.1; done\necho "14 of 14"\n`,
  );
}
let gates = 0;
/** Opens a chat and puts it to work; `pass` lets that work end. */
async function atWork(title: string) {
  const gate = `gate-${++gates}`;
  writeFileSync(join(desktop.workspace, "gate.txt"), gate);
  const id = await desktop.open(title);
  await box().fill("Check the harbour lights");
  await box().press("Enter");
  await expect(page.locator(".message.user")).toHaveCount(1);
  await expect
    .poll(async () => (await desktop.client.listItems(id)).some((item) => item.data.type === "tool_call"), { timeout: 30_000 })
    .toBe(true);
  return { id, pass: () => writeFileSync(join(desktop.temporary, "gates", gate), "") };
}
const box = () => page.getByRole("textbox", { name: "Message", exact: true });
const tray = () => page.getByRole("region", { name: "Steering messages", exact: true });
const queue = () => page.getByRole("region", { name: "Queued messages", exact: true });
const row = (text: string) => tray().getByRole("listitem").filter({ hasText: text });
const sent = (text: string) => page.locator(".message.user").filter({ hasText: text });
async function steer(text: string) {
  await box().fill(text);
  await box().press("Enter");
  await expect(row(text)).toBeVisible();
  await expect(box()).toHaveValue("");
}
/** The person's messages the chat holds, with the turn of each. */
const messages = async (id: string) =>
  (await desktop.client.listItems(id)).flatMap((item) =>
    item.data.type === "user_message" && !item.data.synthetic ? [{ text: item.data.text, turn: item.turnId, attachments: item.data.attachments ?? [] }] : [],
  );
const reached = (text: string) => desktop.asked.some((request) => request.includes(text));

test.beforeAll(async () => {
  test.setTimeout(300_000);
  desktop = await startDesktopApp("pending-steer", {
    project: "harbour",
    config: '\n[permissions]\nbash="allow"\n',
    files: { "README.md": "# Harbour\n", ".gitignore": "gate.txt\n" },
    lines: LINES,
    env: (temporary) => {
      const folder = join(temporary, "harbour");
      lights(temporary, folder);
      git(folder, "init", "-q", "-b", "main");
      git(folder, "add", ".");
      git(folder, "commit", "-qm", "Start");
      return {};
    },
  });
  page = desktop.page;
  await desktop.look("dark");
});
test.afterAll(async () => {
  test.setTimeout(120_000);
  // Nothing is left waiting for its file.
  for (let gate = 1; gate <= gates; gate++) writeFileSync(join(desktop.temporary, "gates", `gate-${gate}`), "");
  await desktop.stop();
  expect(desktop.errors).toEqual([]);
});

test("steering waits in its tray until the agent reads it, then stands in the conversation", async () => {
  const { id, pass } = await atWork("Lights");
  await steer("Give every depth in metres, not feet");
  await steer("Skip the lights on the north pier, they are being repaired");
  await expect(tray().locator("header")).toContainText("Steering · joins at the next step");
  await expect(tray().locator(".input-queue-count")).toHaveText("2");
  await expect(tray().getByRole("listitem")).toHaveCount(2);
  // In the tray, and nowhere in the conversation.
  await expect(page.locator(".message.user")).toHaveCount(1);
  await expect(sent("Give every depth")).toHaveCount(0);
  // It sits right above the message box.
  const above = (await tray().boundingBox())!, below = (await page.locator(".composer").boundingBox())!;
  expect(above.y + above.height).toBeLessThanOrEqual(below.y + 1);
  expect(below.y - above.y - above.height).toBeLessThan(24);
  await row("Skip the lights").hover();
  await desktop.shot("steering-tray-dark.png");
  await desktop.look("light");
  await row("Skip the lights").hover();
  await desktop.shot("steering-tray-light.png");
  await desktop.look("dark");
  // The tray is the server's word, not this window's.
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  await expect(tray().getByRole("listitem")).toHaveCount(2);
  await expect(sent("Give every depth")).toHaveCount(0);
  expect(reached("Give every depth in metres")).toBe(false);
  pass();
  await expect(tray()).toHaveCount(0, { timeout: 30_000 });
  await expect(sent("Give every depth in metres, not feet")).toHaveCount(1);
  await expect(sent("Skip the lights on the north pier")).toHaveCount(1);
  await desktop.settled();
  expect(reached("Give every depth in metres, not feet")).toBe(true);
  // Both joined the work they were sent into.
  const turns = (await messages(id)).map((message) => message.turn);
  expect(turns).toHaveLength(3);
  expect(new Set(turns).size).toBe(1);
});

test("unread steering is edited in place: the draft is set aside and the agent reads the new words", async () => {
  const { id, pass } = await atWork("Edited");
  await steer("Write the report in Frnech");
  await steer("Name the keeper of each light");
  await box().fill("an unsent thought");
  const edit = row("Write the report").getByRole("button", { name: "Edit steering message", exact: true });
  await edit.click();
  await expect(box()).toHaveValue("Write the report in Frnech");
  await expect(box()).toBeFocused();
  await expect(tray().locator("header")).toContainText("Editing · send to save your changes");
  await expect(page.getByRole("button", { name: "Save steering message", exact: true })).toBeVisible();
  // Esc leaves the edit, brings the draft back and never stops the work.
  await box().press("Escape");
  await expect(box()).toHaveValue("an unsent thought");
  await expect(tray().locator("header")).toContainText("Steering · joins at the next step");
  expect(await desktop.client.activeTurn(id)).not.toBeNull();
  await edit.click();
  await box().fill("Write the report in French");
  await desktop.shot("steering-editing-dark.png");
  await box().press("Enter");
  await expect(row("Write the report in French")).toBeVisible();
  await expect(box()).toHaveValue("an unsent thought");
  // Saved where it stood, and no message of its own.
  await expect(tray().getByRole("listitem").first()).toContainText("Write the report in French");
  await expect(tray().getByRole("listitem")).toHaveCount(2);
  expect((await messages(id)).map((message) => message.text)).toEqual([
    "Check the harbour lights",
    "Write the report in French",
    "Name the keeper of each light",
  ]);
  pass();
  await expect(sent("Write the report in French")).toHaveCount(1, { timeout: 30_000 });
  await desktop.settled();
  expect(reached("Write the report in French")).toBe(true);
  expect(reached("Frnech")).toBe(false);
  await expect(box()).toHaveValue("an unsent thought");
  await box().fill("");
});

test("files and pastes come along into the edit and back, and Retry sends them again", async () => {
  const { id, pass } = await atWork("Attached");
  const text = (row: ReturnType<Page["locator"]>) => row.locator(".input-queue-text");
  const table = Array.from({ length: 12 }, (_, line) => `light ${line + 1}: ${line * 3} metres`).join("\n");
  await box().fill("Use this table");
  await box().evaluate((element, pasted) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", pasted);
    element.dispatchEvent(new ClipboardEvent("paste", { clipboardData, bubbles: true, cancelable: true }));
  }, table);
  await expect(page.locator(".prompt-context-item")).toContainText("Pasted text · 12 lines");
  await box().press("Enter");
  await expect(text(row("Use this table"))).toHaveText("Use this table · Pasted text · 12 lines");
  await row("Use this table").getByRole("button", { name: "Edit steering message", exact: true }).click();
  await expect(box()).toHaveValue("Use this table");
  await expect(page.locator(".prompt-context-item")).toContainText("Pasted text · 12 lines");
  await box().fill("Use this newer table");
  await box().press("Enter");
  await expect(text(row("Use this newer table"))).toHaveText("Use this newer table · Pasted text · 12 lines");
  expect((await messages(id)).at(-1)!.text).toContain("light 12: 33 metres");

  const image =
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  await desktop.client.queueInput(id, { requestId: crypto.randomUUID(), text: "Compare with this chart", attachments: [image], delivery: "steer" });
  const chart = row("Compare with this chart");
  await expect(chart.locator(".input-queue-attached")).toHaveText("1");
  await chart.getByRole("button", { name: "Edit steering message", exact: true }).click();
  await expect(box()).toHaveValue("Compare with this chart");
  await expect(page.locator(".composer-attachments")).toBeVisible();
  await box().fill("Compare with this old chart");
  await box().press("Enter");
  await expect(row("Compare with this old chart").locator(".input-queue-attached")).toHaveText("1");
  await expect(page.locator(".composer-attachments")).toHaveCount(0);
  const chartWas = (await messages(id)).at(-1)!;
  expect(chartWas).toMatchObject({ text: "Compare with this old chart", attachments: [expect.any(String)] });

  // With a queue too, the two trays stand one on the other, steering first.
  await box().fill("Thank the keepers");
  await box().press("Alt+Enter");
  await expect(queue().getByRole("listitem")).toHaveCount(1);
  const steering = (await tray().boundingBox())!, queued = (await queue().boundingBox())!;
  expect(steering.y).toBeLessThan(queued.y);
  await desktop.shot("steering-and-queue-dark.png");
  await queue().getByRole("button", { name: "Remove queued message", exact: true }).click();
  await expect(queue()).toHaveCount(0);
  pass();
  await expect(tray()).toHaveCount(0, { timeout: 30_000 });
  await desktop.settled();

  // Steering the agent read is the latest message sent: Retry takes it back,
  // with what came after it, and sends it again with its file.
  await sent("Compare with this old chart").hover();
  await sent("Compare with this old chart").getByRole("button", { name: "Retry turn", exact: true }).click();
  await expect
    .poll(async () => (await messages(id)).at(-1)?.turn, { timeout: 30_000 })
    .not.toBe(chartWas.turn);
  await desktop.settled();
  const all = await messages(id);
  expect(all).toHaveLength(3);
  expect(all[2]).toMatchObject({ text: chartWas.text, attachments: chartWas.attachments });
  await expect(box()).toHaveValue("");
});

test("steering moved to the queue waits for the work, then starts a turn of its own", async () => {
  const { id, pass } = await atWork("Later");
  await steer("Draft the letter to the keeper");
  const before = desktop.asked.length;
  await row("Draft the letter").getByRole("button", { name: "Move to the queue", exact: true }).click();
  await expect(tray()).toHaveCount(0);
  await expect(queue().getByRole("listitem").filter({ hasText: "Draft the letter to the keeper" })).toBeVisible();
  await expect(queue().locator("header")).toContainText("Queued");
  expect((await messages(id)).map((message) => message.text)).toEqual(["Check the harbour lights"]);
  pass();
  await expect(queue()).toHaveCount(0, { timeout: 30_000 });
  await expect(sent("Draft the letter to the keeper")).toHaveCount(1);
  await desktop.settled();
  const all = await messages(id);
  expect(all.map((message) => message.text)).toEqual(["Check the harbour lights", "Draft the letter to the keeper"]);
  expect(all[1].turn).not.toBe(all[0].turn);
  // The work it left ended without it: its last request never had it.
  expect(desktop.asked[before]).not.toContain("Draft the letter");
  expect(reached("Draft the letter to the keeper")).toBe(true);
});

test("removed steering is gone for good and never reaches the model", async () => {
  const { id, pass } = await atWork("Removed");
  await steer("Paint the lighthouse purple");
  await steer("Count the buoys as well");
  await row("Paint the lighthouse").getByRole("button", { name: "Remove steering message", exact: true }).click();
  await expect(row("Paint the lighthouse")).toHaveCount(0);
  await expect(tray().locator(".input-queue-count")).toHaveText("1");
  // The keyboard goes on to the row that took its place.
  await expect(row("Count the buoys").getByRole("button", { name: "Remove steering message", exact: true })).toBeFocused();
  expect((await messages(id)).map((message) => message.text)).toEqual(["Check the harbour lights", "Count the buoys as well"]);
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  await expect(tray().getByRole("listitem")).toHaveCount(1);
  pass();
  await expect(sent("Count the buoys as well")).toHaveCount(1, { timeout: 30_000 });
  await desktop.settled();
  expect(reached("Count the buoys as well")).toBe(true);
  expect(reached("Paint the lighthouse purple")).toBe(false);
  await expect(sent("Paint the lighthouse purple")).toHaveCount(0);
});

test("steering read while it was being edited says so and keeps the edit", async () => {
  const { id, pass } = await atWork("Too late");
  await steer("Use the old names");
  await box().fill("my own draft");
  await row("Use the old names").getByRole("button", { name: "Edit steering message", exact: true }).click();
  await box().fill("Use the new names");
  pass();
  await expect(tray().getByRole("alert")).toHaveText(
    "This message was already read by the agent. Copy your edit, then cancel to get your draft back.",
    { timeout: 30_000 },
  );
  await expect(sent("Use the old names")).toHaveCount(1);
  // Sending does not slip it in as a new message.
  await box().press("Enter");
  await expect(box()).toHaveValue("Use the new names");
  await tray().getByRole("button", { name: "Cancel editing", exact: true }).click();
  await expect(box()).toHaveValue("my own draft");
  await expect(tray()).toHaveCount(0);
  await desktop.settled();
  expect((await messages(id)).map((message) => message.text)).toEqual(["Check the harbour lights", "Use the old names"]);
  // The server refuses it too, whatever a client shows.
  const read = (await desktop.client.listItems(id)).find((item) => item.data.type === "user_message" && item.data.text === "Use the old names")!;
  for (const late of [
    () => desktop.client.editSteeredInput(id, read.id, { text: "Use the new names" }),
    () => desktop.client.removeSteeredInput(id, read.id),
    () => desktop.client.deferSteeredInput(id, read.id),
  ])
    await expect(late()).rejects.toMatchObject({ status: 409 });
  await box().fill("");
});

test("the latest message sent offers Edit & resend and Retry once its work is over", async () => {
  const id = await desktop.open("Sent");
  await desktop.send("Say good morning");
  const tools = (text: string) => sent(text).locator(".message-tools");
  const names = (text: string) =>
    tools(text).getByRole("button").evaluateAll((buttons) => buttons.map((button) => button.getAttribute("aria-label")));
  expect(await names("Say good morning")).toEqual(["Copy message", "Edit & resend", "Retry turn"]);
  await desktop.send("Write the log");
  // Only the latest has them; every message keeps Copy.
  expect(await names("Say good morning")).toEqual(["Copy message"]);
  expect(await names("Write the log")).toEqual(["Copy message", "Edit & resend", "Retry turn"]);
  const log = join(desktop.workspace, "log.txt");
  expect(readFileSync(log, "utf8")).toBe("one line\n");
  // Revealing them moves nothing.
  await page.mouse.move(2, 2);
  await expect(tools("Write the log")).toHaveCSS("opacity", "0");
  const still = await sent("Write the log").boundingBox();
  await sent("Write the log").hover();
  await expect(tools("Write the log")).toHaveCSS("opacity", "1");
  expect(await sent("Write the log").boundingBox()).toEqual(still);
  await desktop.shot("sent-message-actions-dark.png");

  // Retry: the turn is taken back, files too, and runs again as it was sent.
  await box().fill("a thought of mine");
  const asked = desktop.asked.length;
  await tools("Write the log").getByRole("button", { name: "Retry turn", exact: true }).click();
  await expect.poll(() => desktop.asked.length, { timeout: 30_000 }).toBeGreaterThan(asked);
  await desktop.settled();
  expect((await messages(id)).map((message) => message.text)).toEqual(["Say good morning", "Write the log"]);
  await expect(page.locator(".message.user")).toHaveCount(2);
  await expect(page.locator(".message.assistant").last()).toContainText("The log has its line.");
  expect(readFileSync(log, "utf8")).toBe("one line\n");
  await expect(box()).toHaveValue("a thought of mine");
  await expect(page.locator(".conversation-history-notice")).toHaveCount(0);
  await box().fill("");

  // Edit & resend: the message is back in the box, and Redo can bring the turn back.
  await sent("Write the log").hover();
  await tools("Write the log").getByRole("button", { name: "Edit & resend", exact: true }).click();
  await expect(box()).toHaveValue("Write the log");
  await expect(page.locator(".conversation-history-notice")).toBeVisible();
  await expect(page.locator(".conversation-history-notice").getByRole("button", { name: /redo/i })).toBeVisible();
  await expect(sent("Write the log")).toHaveCount(0);
  expect(existsSync(log)).toBe(false);
  await box().fill("Write the log, please");
  await box().press("Enter");
  await expect(sent("Write the log, please")).toHaveCount(1);
  await desktop.settled();
  expect((await messages(id)).map((message) => message.text)).toEqual(["Say good morning", "Write the log, please"]);
  expect(readFileSync(log, "utf8")).toBe("one line\n");
  await expect(page.locator(".conversation-history-notice")).toHaveCount(0);
});

test("nothing is offered on sent messages while work runs", async () => {
  const { pass } = await atWork("Busy");
  await sent("Check the harbour lights").hover();
  await expect(page.getByRole("button", { name: "Copy message", exact: true }).first()).toBeVisible();
  await expect(page.getByRole("button", { name: "Edit & resend", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Retry turn", exact: true })).toHaveCount(0);
  pass();
  await desktop.settled();
  await expect(page.getByRole("button", { name: "Retry turn", exact: true })).toHaveCount(1);
});

test("a server that keeps steering as it was sent shows it, and offers nothing to change it", async () => {
  // The window hears of no `steer-edit.v1`, as from an older server.
  await desktop.app.evaluate(({ ipcMain }) => {
    const handlers = (ipcMain as unknown as { _invokeHandlers: Map<string, (...args: unknown[]) => Promise<any>> })._invokeHandlers;
    const without = (info: any) =>
      info?.capabilities ? { ...info, capabilities: info.capabilities.filter((name: string) => name !== "steer-edit.v1") } : info;
    const connect = handlers.get("haarness:connect")!;
    handlers.set("haarness:connect", async (...args) => {
      const result = await connect(...args);
      return result.ok && result.value?.info ? { ...result, value: { ...result.value, info: without(result.value.info) } } : result;
    });
    const real = handlers.get("haarness:api")!;
    handlers.set("haarness:api", async (event, raw) => {
      const result = await real(event, raw);
      return result.ok && (raw as { method: string }).method === "info" ? { ...result, value: without(result.value) } : result;
    });
  });
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  const { pass } = await atWork("Older");
  await steer("Leave the gate open");
  await expect(tray().locator("header")).toContainText("Steering · joins at the next step");
  await expect(row("Leave the gate open").getByRole("img", { name: "Already sent, so it can't be changed here", exact: true })).toBeVisible();
  await expect(tray().getByRole("button")).toHaveCount(0);
  await expect(sent("Leave the gate open")).toHaveCount(0);
  pass();
  await expect(sent("Leave the gate open")).toHaveCount(1, { timeout: 30_000 });
  await expect(tray()).toHaveCount(0);
  await desktop.settled();
});

test("without checkpoints both still work, and say that the earlier turn stays", async () => {
  test.setTimeout(300_000);
  const plain = await startDesktopApp("pending-steer-plain", { project: "shed", lines: LINES });
  try {
    const id = await plain.open("Plain");
    const input = plain.page.getByRole("textbox", { name: "Message", exact: true });
    const said = plain.page.getByText("Undo is off in this folder, so the earlier turn stays", { exact: true });
    const words = async () =>
      (await plain.client.listItems(id)).flatMap((item) => (item.data.type === "user_message" && !item.data.synthetic ? [item.data.text] : []));
    await plain.send("Say good morning");
    await plain.page.locator(".message.user").last().hover();
    await plain.page.getByRole("button", { name: "Retry turn", exact: true }).click();
    await expect(said).toBeVisible();
    await expect.poll(words, { timeout: 30_000 }).toEqual(["Say good morning", "Say good morning"]);
    await plain.settled();
    await expect(input).toHaveValue("");
    await plain.page.locator(".message.user").last().hover();
    await plain.page.getByRole("button", { name: "Edit & resend", exact: true }).click();
    await expect(input).toHaveValue("Say good morning");
    await expect(said).toBeVisible();
    expect(await words()).toHaveLength(2);
  } finally {
    await plain.stop();
  }
  expect(plain.errors).toEqual([]);
});
