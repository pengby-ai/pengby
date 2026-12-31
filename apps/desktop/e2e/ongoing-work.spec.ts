import { test, expect } from "@playwright/test";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { pickEntry } from "./fixtures/main-process";

/*
 * Goals, repeats and workflows above the message box, the workflow window,
 * and exporting a chat. HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

let desktop: DesktopApp;
let release: () => void = () => {};
const held = new Promise<void>((done) => (release = done));
const CRITERIA = [
  "Orders export without loading every row into memory",
  "A failed export resumes from the last page",
  "The nightly job finishes within ten minutes",
  "The export guide describes the new flow",
];
const option = { label: "Go on", description: "Go on from here" };
const WORKFLOW = `export const meta = {
  name: "release-check",
  description: "Reads the changes from three sides, then sums up what stands in the way of a release",
  phases: [{ title: "gather" }, { title: "review" }, { title: "sum up" }],
  arguments: {
    since: { type: "string", default: "v1.4", description: "Changes since" },
    strict: { type: "boolean", default: true, description: "Count warnings too" },
  },
}

phase("gather")
log("Changes since " + args.since)
await agent({ prompt: "List the changed packages", label: "packages" })
phase("review")
await parallel([
  () => agent({ prompt: "Check the migrations", label: "migrations" }),
  () => agent({ prompt: "Check the public API", label: "public API" }),
  () => agent({ prompt: "Slow check of the bundle size", label: "bundle size" }),
], { concurrencyLimit: 3 })
phase("sum up")
return { ready: true, strict: args.strict }
`;

test.beforeAll(async () => {
  test.setTimeout(300_000);
  desktop = await startDesktopApp("ongoing-work", {
    project: "orchard",
    files: { ".pengby/workflows/release-check.js": WORKFLOW },
    lines: [
      {
        when: /orders export/i,
        title: "Orders export",
        calls: [
          { name: "propose_goal_criteria", arguments: { criteria: CRITERIA, prompt: "What must hold for the export to be done?", label: "Goal criteria" } },
          {
            name: "update_goal",
            arguments: {
              status: "complete",
              criteria_evidence: [
                { index: 1, evidence: "Peak memory stays at 38 MB for 2.1 million rows." },
                { index: 2, evidence: "The export picks up at page 214 after a kill." },
              ],
              next_step_question: { title: "The goal is met. What next?", edit: option, new: option, clear: option, dismiss: option },
            },
          },
        ],
        say: "Two of the four hold now. Next is the nightly job.",
        until: () => held,
      },
      { when: /slow check/i, say: "The bundle grew by 2 kB.", until: () => held },
      { when: /changed packages|migrations|public api/i, say: "Nothing in the way." },
      { when: /still green/i, title: "Build watch", say: "The build is green." },
      { when: /tidy the notes/i, title: "Release notes", say: "Tidied: three entries moved under **Fixes**.\n\n```sh\ngit log --oneline\n```" },
    ],
  });
  await desktop.look("dark");
});
test.afterAll(async () => {
  release();
  await desktop?.stop();
});

const strip = () => desktop.page.getByRole("group", { name: "Ongoing work" });

test("a goal shows above the message box while there is one", async () => {
  test.setTimeout(120_000);
  const { page } = desktop;
  await desktop.open("Orders export");
  await expect(strip()).toHaveCount(0);
  await page.locator(".composer textarea").fill("/goal Make the orders export stream its rows");
  await page.locator(".composer textarea").press("Enter");
  // The agent asks what must hold; all of it is approved.
  await expect(page.locator(".prompt-dock")).toContainText(CRITERIA[0], { timeout: 60_000 });
  for (const criterion of CRITERIA) await page.locator(".prompt-dock").getByText(criterion, { exact: true }).last().click();
  // A busy computer can fail to tell the server who answers; the card then stays, to be sent again.
  const reply = page.locator(".prompt-dock").getByRole("button", { name: "Reply", exact: true });
  await expect(async () => {
    if (await reply.isVisible()) await reply.click();
    await expect(reply).toHaveCount(0, { timeout: 5_000 });
  }).toPass({ timeout: 60_000 });
  const pill = strip().getByRole("button", { name: /Goal/ });
  await expect(pill).toContainText("2/4 criteria", { timeout: 60_000 });
  await expect(pill).toContainText("Make the orders export stream its rows");
  await pill.click();
  const card = page.getByRole("dialog", { name: "Goal" });
  await expect(card.getByRole("listitem")).toHaveCount(4);
  await expect(card).toContainText("Peak memory stays at 38 MB");
  await desktop.shot("goal-card-dark.png");
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  await expect(pill).toBeFocused();
});

test("a goal is paused, resumed, edited and stopped from its card", async () => {
  test.setTimeout(120_000);
  const { page } = desktop;
  const pill = strip().getByRole("button", { name: /Goal/ });
  await pill.click();
  const card = page.getByRole("dialog", { name: "Goal" });
  await card.getByRole("button", { name: "Pause", exact: true }).click();
  await expect(pill).toContainText("Paused");
  await expect(card.getByRole("button", { name: "Resume", exact: true })).toBeVisible();
  await card.getByRole("button", { name: "Edit goal" }).click();
  const form = page.getByRole("dialog", { name: "Edit goal" });
  await expect(form.getByLabel("Objective")).toHaveValue("Make the orders export stream its rows");
  await expect(form.getByLabel(/Met when/)).toHaveValue(CRITERIA.join("\n"));
  await form.getByRole("button", { name: "Cancel" }).click();
  await pill.click();
  await card.getByRole("button", { name: "Stop goal" }).click();
  await expect(strip()).toHaveCount(0);
});

test("a workflow is started from its window and drawn as it runs", async () => {
  test.setTimeout(120_000);
  const { page } = desktop;
  await pickEntry(desktop, "Run workflow");
  const window = page.getByRole("dialog", { name: "Workflows" });
  await expect(window.getByLabel("Changes since")).toHaveValue("v1.4");
  await expect(window.getByLabel("Count warnings too")).toBeChecked();
  await window.getByLabel("Changes since").fill("v1.5");
  await window.getByRole("button", { name: "Start", exact: true }).click();
  const graph = window.locator(".workflow-graph svg");
  await expect(graph).toContainText("migrations", { timeout: 60_000 });
  await expect(graph).toContainText("bundle size");
  await expect(graph).toContainText("sum up");
  await expect(window.locator(".workflow-log")).toContainText("Changes since v1.5");
  await expect(window.locator(".workflow-agents li")).toHaveCount(4);
  await desktop.shot("workflow-window-dark.png");
  await window.locator(".workflow-graph").click();
  await expect(page.locator("dialog.figure-viewer[open], dialog[open] .figure-stage")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(window).toHaveCount(0);
  const pill = strip().getByRole("button", { name: "Open workflow runs" });
  await expect(pill).toContainText("release-check");
  await pill.click();
  await window.getByRole("button", { name: "Pause", exact: true }).click();
  await expect(window.locator(".workflow-head")).toContainText("Paused", { ignoreCase: true });
  await window.getByRole("button", { name: "Cancel run" }).click();
  await expect(window.locator(".workflow-head")).toContainText("Cancelled", { ignoreCase: true });
  await page.keyboard.press("Escape");
  await expect(strip()).toHaveCount(0);
});

test("/loop repeats a message until it is paused or stopped", async () => {
  test.setTimeout(120_000);
  const { page } = desktop;
  release();
  await desktop.settled();
  await desktop.open("Build watch");
  const box = page.locator(".composer textarea");
  await box.fill("/loop 5m Is the build still green?");
  await box.press("Enter");
  await expect(page.locator(".message.user").last()).toContainText("Is the build still green?");
  await desktop.settled();
  const pill = strip().getByRole("button", { name: /Every 5m/ });
  await expect(pill).toContainText("Sent once");
  await pill.click();
  const card = page.getByRole("dialog", { name: "Repeating message" });
  await expect(card).toContainText("Sends again in");
  await desktop.shot("loop-card-dark.png");
  await card.getByRole("button", { name: "Pause", exact: true }).click();
  await expect(pill).toContainText("Paused");
  const chat = (await desktop.client.listThreads({})).find((item) => item.title === "Build watch")!;
  expect(await desktop.client.getLoop(chat.id)).toEqual({ loop: null });
  await card.getByRole("button", { name: "Resume", exact: true }).click();
  await expect(pill).toContainText("Sent 2 times");
  await desktop.settled();
  await card.getByRole("button", { name: "Stop repeating" }).click();
  await expect(strip()).toHaveCount(0);
  await box.fill("/loop often hello");
  await box.press("Enter");
  await expect(page.getByText("Use /loop 5m and a message, or /loop stop.")).toBeVisible();
  await box.fill("");
});

test("a chat is exported as Markdown or an archive", async () => {
  test.setTimeout(90_000);
  const { page, app, temporary } = desktop;
  await desktop.open("Release notes");
  await desktop.send("Please tidy the notes");
  const target = join(temporary, "saved-chat");
  await app.evaluate(({ dialog }, path) => {
    (globalThis as any).offered = [];
    dialog.showSaveDialog = (async (_: unknown, options: { defaultPath: string }) => {
      (globalThis as any).offered.push(options.defaultPath);
      return { canceled: false, filePath: path };
    }) as never;
  }, target);
  const open = async () => {
    await pickEntry(desktop, "Export chat");
    return page.getByRole("dialog", { name: "Export chat" });
  };
  let dialog = await open();
  await expect(dialog.locator(".export-file")).toContainText("Release notes.md");
  await expect(dialog.locator(".export-file")).toContainText(/\d (byte|B|kB)/);
  await desktop.shot("export-chat-dark.png");
  await dialog.getByRole("button", { name: "Save…" }).click();
  await expect(dialog).toHaveCount(0);
  const markdown = await readFile(target, "utf8");
  expect(markdown).toMatch(/^# Release notes\n/);
  expect(markdown).toContain("## You\n\nPlease tidy the notes");
  expect(markdown).toContain("Tidied: three entries moved under **Fixes**.");
  dialog = await open();
  await dialog.getByText("Chat archive", { exact: true }).click();
  await dialog.getByLabel(/Redact/).check();
  await expect(dialog.locator(".export-file")).toContainText(/Release notes\.json/);
  await dialog.getByRole("button", { name: "Save…" }).click();
  await expect(dialog).toHaveCount(0);
  const archive = JSON.parse(await readFile(target, "utf8"));
  expect(archive).toMatchObject({ format: "haarness.session-archive", sanitized: true });
  expect(JSON.stringify(archive)).not.toContain("tidy the notes");
  expect(desktop.errors).toEqual([]);
});

test("permission rules and compaction are changed in Settings, in the person's own file", async () => {
  test.setTimeout(90_000);
  const { page, workspace } = desktop;
  const file = join(workspace, "pengby.json");
  await writeFile(file, '{\n  // kept as it is\n  "permission": { "bash": { "*": "ask", "git status *": "allow", "rm *": "deny" }, "mcp__docs__*": "ask" }\n}\n');
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.locator(".settings-dialog");
  await writeFile(join(workspace, ".pengby/pengby.json"), '{ "permission": { "webfetch": "ask" } }\n');
  await settings.getByRole("button", { name: "Permissions", exact: true }).click();
  await settings.getByRole("radio", { name: "This project" }).click();
  const commands = settings.locator('.permission-tool[data-setting="Run commands"]');
  await expect(commands.getByRole("radio", { name: "Ask" })).toBeChecked();
  await expect(commands.locator(".permission-patterns li")).toHaveCount(2);
  // One more file has a say here, and only the person changes it.
  await expect(settings.locator(".permission-file", { hasText: "Rules in this file count too" }).last()).toContainText(".pengby/pengby.json");
  await settings.locator('.permission-tool[data-setting="Folders outside the project"]').getByRole("radio", { name: "Deny" }).click();
  await commands.hover();
  await commands.getByRole("button", { name: "Add an exception to Run commands" }).click();
  await commands.getByLabel("Pattern").fill("npm publish *");
  await commands.getByRole("button", { name: "Add", exact: true }).click();
  await expect(commands.locator(".permission-patterns li > code")).toHaveText(["git status *", "rm *", "npm publish *"]);
  await expect(commands.getByLabel("Pattern")).toHaveCount(0);
  await desktop.shot("permissions-dark.png");
  const text = await readFile(file, "utf8");
  expect(text).toContain("// kept as it is");
  const written = JSON.parse(text.replace(/^\s*\/\/.*$/m, ""));
  expect(written.permission.external_directory).toBe("deny");
  expect(Object.keys(written.permission.bash)).toEqual(["*", "git status *", "rm *", "npm publish *"]);
  // The server follows: the file is reloaded and still read the same way.
  await settings.getByRole("radio", { name: "All projects" }).click();
  await expect(commands.getByRole("radio", { name: "Allow" })).toBeChecked();
  await settings.getByRole("button", { name: "General", exact: true }).click();
  const row = settings.locator('[data-setting="Automatic compaction"]');
  await row.scrollIntoViewIfNeeded();
  await expect(row).toContainText("tokens");
  await row.getByRole("button", { name: "Automatic compaction" }).or(row.getByRole("combobox")).first().click();
  await page.getByRole("option", { name: "Custom %" }).click();
  await expect(row.getByLabel("Share of the context window, in percent")).toHaveValue("70");
  await desktop.shot("compaction-dark.png");
  await page.keyboard.press("Escape");
  expect(desktop.errors).toEqual([]);
});
