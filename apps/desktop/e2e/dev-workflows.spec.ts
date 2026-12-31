import { test, expect } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { fakeGh, fakeSsh } from "./fixtures/fake-remote";
import { pickNative } from "./fixtures/main-process";

/*
 * What goes on around a chat, in a real Desktop against real servers: pinned
 * chats, Now across projects, branches and worktrees, the branch's pull
 * request (a stand-in for gh answers), follow-ups, a rewritten draft and the
 * next message offered, and the settings of SSH servers (a stand-in for ssh),
 * MCP servers and memory. HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const mcp = resolve("../../crates/haarness-mcp/tests/fixtures/names.py");
let desktop: DesktopApp;
let other: Pengby;
let remote: ReturnType<typeof fakeSsh>;
let release: () => void = () => {};
const held = new Promise<void>((done) => (release = done));
const git = (folder: string, ...args: string[]) =>
  execFileSync("git", ["-c", "user.name=Ada", "-c", "user.email=ada@example.invalid", ...args], { cwd: folder, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
const box = () => desktop.page.locator(".composer textarea");
const branch = () => desktop.page.getByRole("button", { name: /^Branch: / });
const checkout = () => git(desktop.workspace, "branch", "--show-current").trim();
const rows = () => desktop.page.getByRole("region", { name: "Project harbour", exact: true }).locator(".sessions .session-row");

const check = (name: string, conclusion: string) => ({
  __typename: "CheckRun", name, workflowName: "CI", status: conclusion ? "COMPLETED" : "IN_PROGRESS", conclusion,
  startedAt: "2026-12-30T09:00:00Z", completedAt: conclusion ? "2026-12-30T09:04:10Z" : "0001-01-01T00:00:00Z",
  detailsUrl: "https://github.com/acme/harbour/actions/runs/1",
});
const PULL = {
  number: 142, title: "Keep the order of arrivals", state: "OPEN", isDraft: false,
  url: "https://github.com/acme/harbour/pull/142", headRefName: "keep-order", baseRefName: "main",
  author: { login: "ada", is_bot: false }, reviewDecision: "CHANGES_REQUESTED",
  statusCheckRollup: [check("test (macos)", "FAILURE"), check("lint", "SUCCESS"), check("test (linux)", "SUCCESS"), check("docs", "")],
  updatedAt: "2026-12-30T10:00:00Z", changedFiles: 3, additions: 86, deletions: 12,
  files: [
    { path: "src/arrivals/order.ts", additions: 61, deletions: 9, changeType: "MODIFIED" },
    { path: "src/arrivals/index.ts", additions: 3, deletions: 3, changeType: "MODIFIED" },
    { path: "tests/order.test.ts", additions: 22, deletions: 0, changeType: "ADDED" },
  ],
  comments: [{ author: { login: "bo" }, body: "Could the sort be stable for ships that arrive together?", createdAt: "2026-12-30T09:30:00Z", isMinimized: false, url: "https://github.com/acme/harbour/pull/142#issuecomment-1" }],
  latestReviews: [
    { author: { login: "bo" }, body: "Please add a test for two ships in the same minute.", state: "CHANGES_REQUESTED", submittedAt: "2026-12-30T09:31:00Z" },
    { author: { login: "cy" }, body: "", state: "APPROVED", submittedAt: "2026-12-30T09:40:00Z" },
  ],
};
const REPORT = {
  kind: "report", title: "Arrivals keep their order", summary: "Ships that arrive together stay in the order they were seen.",
  checks: [{ label: "38 tests passed", status: "passed" }], files: [{ path: "src/arrivals/order.ts", additions: 61, deletions: 9 }],
  next_steps: ["Add the order to the arrivals page"],
};

test.beforeAll(async () => {
  test.setTimeout(300_000);
  desktop = await startDesktopApp("dev-workflows", {
    project: "harbour",
    config: '\n[permissions]\nbash="ask"\n',
    files: {
      "src/arrivals/order.ts": "export const order = (ships) => ships.sort((a, b) => a.at - b.at);\n",
      "README.md": "# Harbour\n",
      ".pengby/pengby.json": JSON.stringify({
        mcp: {
          tides: { command: "python3", args: [mcp], env: { TOOLS: '["high_tide"]' }, idleTimeoutSecs: 1 },
          charts: { command: "python3", args: [mcp], env: { TOOLS: '["chart"]' }, keepAlive: true },
        },
      }),
    },
    lines: [
      { when: /<draft>/, say: "Sort arrivals in @src/arrivals/order.ts by time, keep ships that arrive together in the order they were seen, and add a test for it." },
      { when: /open the gate/i, title: "Gate", call: { name: "bash", arguments: { command: "node gate.js --open" } }, say: "The gate is open." },
      { when: /watch the tide/i, title: "Tide", say: "High tide.", until: () => held },
      { when: /finish the order/i, title: "Order", call: { name: "present", arguments: REPORT }, say: "Done." },
      { when: /once more/i, title: "Order", call: { name: "present", arguments: { ...REPORT, next_steps: ["Tell the harbour office"] } }, say: "Done." },
    ],
    env: (temporary) => {
      const folder = join(temporary, "harbour");
      const origin = join(temporary, "origin.git");
      git(temporary, "init", "-q", "--bare", "-b", "main", origin);
      git(folder, "init", "-q", "-b", "main");
      git(folder, "config", "user.name", "Ada");
      git(folder, "config", "user.email", "ada@example.invalid");
      git(folder, "remote", "add", "origin", "https://github.com/acme/harbour.git");
      git(folder, "config", `url.file://${origin}.insteadOf`, "https://github.com/acme/harbour.git");
      git(folder, "add", ".");
      git(folder, "commit", "-qm", "Start");
      git(folder, "push", "-q", "origin", "main", "main:refs/heads/tide-tables");
      git(folder, "fetch", "-q");
      git(folder, "switch", "-qc", "keep-order");
      writeFileSync(join(folder, "NOTES.md"), "Order\n");
      git(folder, "add", ".");
      git(folder, "commit", "-qm", "Keep the order");
      git(folder, "switch", "-q", "main");
      const tools = join(temporary, "tools");
      mkdirSync(join(temporary, "home/.ssh"), { recursive: true });
      writeFileSync(
        join(temporary, "home/.ssh/config"),
        "Host build-box\n  HostName 10.0.0.5\n  User me\n  Port 2222\n\nHost studio\n  HostName studio.local\n\nHost *\n  ServerAliveInterval 30\n",
      );
      mkdirSync(tools);
      remote = fakeSsh(tools, binary);
      return {
        HOME: join(temporary, "home"),
        PENGBY_GH_BIN: fakeGh(tools, "keep-order", PULL),
        PENGBY_SSH: remote.ssh,
      };
    },
  });
  await desktop.look("dark");
});
test.afterAll(async () => {
  // Four servers are stopped, on two computers.
  test.setTimeout(300_000);
  release();
  other?.close();
  // The other computer's servers are stopped there.
  const there: Record<string, string> = { ...desktop.env, HOME: remote.home, PENGBY_HOME: remote.home, PENGBY_DATA_DIR: join(remote.home, "../data") };
  for (const name of ["HAARNESS_HOME", "HAARNESS_DATA_DIR"]) delete there[name];
  const servers: [string, Record<string, string>][] = [
    [join(desktop.temporary, "lighthouse"), desktop.env],
    [remote.home, there],
    [join(remote.home, "code/app"), there],
  ];
  await desktop.stop(() => {
    for (const [folder, env] of servers)
      try {
        execFileSync(binary, ["--workspace", folder, "--trust-project", "serve", "--stop"], { env, stdio: "ignore", timeout: 30_000 });
      } catch {}
  });
  expect(desktop.errors).toEqual([]);
});

test("a chat is pinned to the top of its project and stays there", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  await desktop.open("Berth plan");
  await desktop.open("Harbour lights");
  await desktop.open("Fog signals");
  const row = page.locator(".sessions").getByRole("button", { name: "Berth plan", exact: true });
  await expect(rows().first()).not.toContainText("Berth plan");
  await pickNative(desktop, () => row.click({ button: "right" }), "Pin");
  await expect(rows().first()).toContainText("Berth plan");
  await expect(rows().first().locator(".session-pin")).toBeVisible();
  const { id } = (await desktop.client.listThreads()).find((thread) => thread.title === "Berth plan")!;
  await expect.poll(async () => (await desktop.client.getThread(id)).pinned).toBe(true);
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  await expect(rows().first()).toContainText("Berth plan");
  // Unpinned by another client: the list follows, and the row takes its place by age again.
  await desktop.client.updateThread(id, { pinned: false });
  await expect(rows().first()).not.toContainText("Berth plan");
  await desktop.client.updateThread(id, { pinned: true });
  await expect(rows().first()).toContainText("Berth plan");
});

test("Now gathers what waits, works and has finished in every project", async () => {
  test.setTimeout(300_000);
  const { page, client } = desktop;
  const entry = page.getByRole("button", { name: "Now", exact: true });
  await expect(entry.locator(".now-count")).toHaveCount(0);
  // A second project, whose chat finishes while the first is on screen.
  const second = join(desktop.temporary, "lighthouse");
  await mkdir(join(second, ".pengby"), { recursive: true });
  await writeFile(join(second, ".pengby/config.toml"), '[defaults]\nprovider="echo"\nmodel="echo-1"\n');
  await desktop.app.evaluate(({ dialog }, folder) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [folder] });
  }, second);
  await page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(page.getByRole("region", { name: "Project lighthouse", exact: true })).toHaveClass(/current/);
  const there = JSON.parse(
    execFileSync(binary, ["--workspace", second, "--trust-project", "desktop"], { env: desktop.env, input: '{"action":"connect"}', encoding: "utf8", timeout: 120_000 }),
  ) as { url: string; token: string };
  other = new Pengby({ baseUrl: there.url, token: there.token });
  await page.locator(".sessions").getByRole("button", { name: "Fog signals", exact: true }).click();
  await expect(box()).toBeEditable();
  const lamp = await other.createThread({ title: "Lamp oil", provider: "echo", model: "echo-1" });
  await other.startTurn(lamp.id, { text: "How much oil is left?", requestId: crypto.randomUUID() });
  const gate = await client.createThread({ title: "The gate", provider: "house", model: "house-1" });
  await client.setApprovalMode(gate.id, { mode: "review" });
  await client.startTurn(gate.id, { text: "Open the gate", requestId: crypto.randomUUID() });
  const tide = await client.createThread({ title: "The tide", provider: "house", model: "house-1" });
  await client.startTurn(tide.id, { text: "Watch the tide", requestId: crypto.randomUUID() });
  await expect(entry.locator(".now-count")).toHaveText("1", { timeout: 60_000 });
  await entry.click();
  const feed = page.getByRole("region", { name: "Now", exact: true });
  const waiting = feed.getByRole("region", { name: "Waiting on you", exact: true });
  await expect(waiting).toContainText("node gate.js --open");
  await expect(feed.getByRole("region", { name: "Working now", exact: true })).toContainText("The tide");
  const finished = feed.getByRole("region", { name: "Recently finished", exact: true });
  await expect(finished).toContainText("Lamp oil");
  await expect(finished).toContainText("lighthouse");
  await desktop.shot("desktop-now-pinned-dark.png");
  await waiting.getByRole("button", { name: "Allow once", exact: true }).click();
  await expect(waiting).toHaveCount(0);
  await expect(entry.locator(".now-count")).toHaveCount(0);
  await finished.getByRole("button", { name: "Mark Lamp oil as read", exact: true }).click();
  await expect(finished.getByText("Lamp oil", { exact: true })).toHaveCount(0);
  await feed.getByRole("region", { name: "Working now", exact: true }).getByText("The tide", { exact: true }).click();
  await expect(feed).toHaveCount(0);
  await expect(box()).toBeEditable();
  release();
  await desktop.settled();
});

test("the branch pill switches, creates and says why it cannot", async () => {
  test.setTimeout(240_000);
  const { page, workspace } = desktop;
  await page.locator(".sessions").getByRole("button", { name: "Fog signals", exact: true }).click();
  await expect(branch()).toHaveAccessibleName("Branch: main");
  await branch().click();
  const menu = page.getByRole("dialog", { name: "Switch to another branch", exact: true });
  await expect(menu.getByRole("option", { name: /^main/ })).toHaveAttribute("aria-selected", "true");
  await expect(menu.getByRole("option", { name: /tide-tables/ })).toBeVisible();
  await menu.getByRole("combobox", { name: "Find a branch", exact: true }).fill("keep");
  await expect(menu.getByRole("option")).toHaveCount(1);
  // Work that the switch would overwrite keeps the folder where it is.
  writeFileSync(join(workspace, "NOTES.md"), "Mine\n");
  await menu.getByRole("option", { name: /keep-order/ }).click();
  await expect(menu.getByRole("alert")).toBeVisible();
  expect(checkout()).toBe("main");
  expect(readFileSync(join(workspace, "NOTES.md"), "utf8")).toBe("Mine\n");
  await desktop.shot("branch-blocked-dark.png");
  rmSync(join(workspace, "NOTES.md"));
  await menu.getByRole("option", { name: /keep-order/ }).click();
  await expect(menu).toHaveCount(0);
  await expect(branch()).toHaveAccessibleName("Branch: keep-order");
  expect(checkout()).toBe("keep-order");
  await branch().click();
  await menu.getByRole("button", { name: "Create branch…", exact: true }).click();
  await menu.getByRole("textbox", { name: "New branch from keep-order", exact: true }).fill("fog-horn");
  await menu.getByRole("button", { name: "Create branch", exact: true }).click();
  await expect(branch()).toHaveAccessibleName("Branch: fog-horn");
  expect(checkout()).toBe("fog-horn");
  git(workspace, "switch", "-q", "keep-order");
});

test("finished worktrees go in one step, unsaved work only after a yes", async () => {
  test.setTimeout(240_000);
  const { page, client, workspace } = desktop;
  await branch().click();
  await expect(branch()).toHaveAccessibleName("Branch: keep-order");
  await page.keyboard.press("Escape");
  const [done, dirty] = await Promise.all(
    ["done", "half"].map(async (name) => (await client.createWorkspace({ name, branch: "berths-" + name })).workspace),
  );
  writeFileSync(join(dirty.path, "half.txt"), "not saved anywhere\n");
  await branch().click();
  await page.getByRole("button", { name: "Manage worktrees…", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Worktrees", exact: true });
  const row = (name: string) => dialog.getByRole("listitem", { name, exact: true });
  await expect(row("done")).toContainText("Clean");
  await expect(row("done")).toContainText("Merged");
  await expect(row("half")).toContainText("1 uncommitted file");
  await desktop.shot("worktrees-dark.png");
  await dialog.getByRole("button", { name: "Remove worktree done", exact: true }).click();
  // Pengby first starts a server there, to see that nothing runs in it.
  await expect(row("done")).toHaveCount(0, { timeout: 60_000 });
  expect(existsSync(done.path)).toBe(false);
  await dialog.getByRole("button", { name: "Remove worktree half", exact: true }).click();
  const ask = page.getByRole("dialog", { name: "Discard uncommitted work?", exact: true });
  await expect(ask).toContainText("1 file that was never committed");
  await ask.getByRole("button", { name: "Cancel", exact: true }).click();
  expect(existsSync(join(dirty.path, "half.txt"))).toBe(true);
  await dialog.getByRole("button", { name: "Remove worktree half", exact: true }).click();
  await ask.getByRole("button", { name: "Discard and remove", exact: true }).click();
  await expect(row("half")).toHaveCount(0, { timeout: 60_000 });
  expect(existsSync(dirty.path)).toBe(false);
  // Its branch stays, as nobody said to delete it.
  expect(git(workspace, "branch", "--list", "berths-*").trim()).toBe("berths-half");
  await dialog.getByRole("button", { name: "Close dialog", exact: true }).click();
  expect(git(workspace, "worktree", "list").trim().split("\n")).toHaveLength(1);
});

test("a pull request shows beside its branch, and its pane asks an agent about it", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  const badge = page.getByRole("button", { name: /^Pull request #142/ });
  await expect(badge).toBeVisible();
  await expect(badge).toHaveText(/#142/);
  await badge.click();
  const pane = page.getByRole("region", { name: "Pull request", exact: true });
  await expect(pane).toContainText("Keep the order of arrivals");
  await expect(pane.getByRole("region", { name: "Checks", exact: true })).toContainText("test (macos)");
  await expect(pane).toContainText("bo");
  await expect(pane).toContainText("order.ts");
  await branch().click();
  const branches = page.getByRole("dialog", { name: "Switch to another branch", exact: true });
  await expect(branches.getByRole("option", { name: /^fog-horn/ })).toBeVisible();
  await expect(branches.getByRole("option", { name: /^berths-done/ })).toHaveCount(0);
  // Its worktree has gone as well, and the list knows.
  await expect(branches.getByRole("option", { name: /^berths-half/ })).not.toContainText("in another worktree");
  await expect(page.getByText("Worktree removed.", { exact: true })).toHaveCount(0);
  await desktop.shot("desktop-branch-pr-pane-dark.png");
  await page.keyboard.press("Escape");
  await box().fill("");
  await pane.getByRole("button", { name: "Ask agent to address PR feedback", exact: true }).click();
  // Written for the person to send, and never quoting what others wrote there.
  await expect(box()).toHaveValue(/#142/);
  await expect(box()).not.toHaveValue(/same minute/);
  await box().fill("");
  await pane.getByRole("button", { name: "Review this PR", exact: true }).click();
  await expect(box()).toHaveValue(/#142/);
  await box().fill("");
  // A branch without one has no badge at all.
  git(desktop.workspace, "switch", "-q", "main");
  await branch().click();
  await page.keyboard.press("Escape");
  await expect(branch()).toHaveAccessibleName("Branch: main");
  await expect(badge).toHaveCount(0);
});

test("follow-ups are noted, ticked off and started as a chat", async () => {
  test.setTimeout(240_000);
  const { page, client } = desktop;
  await box().fill("/followups add Sort the buoys by colour");
  await box().press("Enter");
  await expect(page.getByText("FU-1 noted for later", { exact: true })).toBeVisible();
  await expect(box()).toHaveValue("");
  await client.createFollowup({ title: "Check the fog horn at night", notes: "It was silent on Tuesday; see src/arrivals/order.ts." });
  // The first Enter takes the command from the list, the second runs it.
  await box().fill("/followups");
  await box().press("Enter");
  await expect(box()).toHaveValue("/followups ");
  await box().press("Enter");
  await expect(box()).toHaveValue("");
  const list = page.getByRole("region", { name: "Follow-ups", exact: true });
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await list.getByRole("textbox", { name: "Add a follow-up", exact: true }).fill("Paint the pier");
  await list.getByRole("textbox", { name: "Add a follow-up", exact: true }).press("Enter");
  await expect(list.getByRole("listitem")).toHaveCount(3);
  await expect(list.getByRole("textbox", { name: "Add a follow-up", exact: true })).toHaveValue("");
  await list.getByRole("checkbox", { name: "Mark Sort the buoys by colour done", exact: true }).click();
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await expect.poll(async () => (await client.listFollowups({ status: "done" } as never)).map((item) => item.key)).toEqual(["FU-1"]);
  await list.getByRole("button", { name: /Done and dismissed/ }).click();
  await expect(list.getByRole("checkbox", { name: "Reopen Sort the buoys by colour", exact: true })).toBeChecked();
  // Another client's change shows here.
  await client.createFollowup({ title: "Order rope" });
  await expect(list).toContainText("Order rope");
  await list.getByRole("listitem").filter({ hasText: "fog horn" }).hover();
  await list.getByRole("listitem").filter({ hasText: "fog horn" }).getByRole("button", { name: "Start chat", exact: true }).click();
  await expect(box()).toHaveValue("Check the fog horn at night (FU-2)\n\nIt was silent on Tuesday; see src/arrivals/order.ts.");
  await box().fill("");
});

test("a draft is rewritten and brought back, and the next message is offered", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  await desktop.look("light");
  await desktop.open("Arrivals");
  const improve = page.getByRole("button", { name: "Improve this message", exact: true });
  await expect(improve).toHaveCount(0);
  await box().fill("sort ships in @src/arrivals/order.ts pls");
  await expect(improve).toBeVisible();
  await box().press("Meta+Alt+KeyE");
  await expect(box()).toHaveValue(/^Sort arrivals in @src\/arrivals\/order\.ts by time/);
  await expect(page.getByRole("button", { name: "Undo", exact: true })).toBeVisible();
  await expect(page.getByText("FU-1 noted for later", { exact: true })).toHaveCount(0);
  await desktop.shot("desktop-followups-enhance-light.png");
  await page.getByRole("button", { name: "Undo", exact: true }).click();
  await expect(box()).toHaveValue("sort ships in @src/arrivals/order.ts pls");
  await improve.click();
  await expect(box()).toHaveValue(/^Sort arrivals/);
  await box().press("Meta+KeyZ");
  await expect(box()).toHaveValue("sort ships in @src/arrivals/order.ts pls");
  await box().fill("");
  await desktop.send("Finish the order");
  const step = "Add the order to the arrivals page";
  await expect(box()).toHaveAttribute("placeholder", step);
  // Typing puts it away for good, and the box keeps its height.
  const height = (await box().boundingBox())!.height;
  await box().press("KeyA");
  await expect(box()).toHaveValue("a");
  await box().fill("");
  await expect(box()).not.toHaveAttribute("placeholder", step);
  expect((await box().boundingBox())!.height).toBe(height);
  await desktop.send("Once more");
  await expect(box()).toHaveAttribute("placeholder", "Tell the harbour office");
  await desktop.shot("ghost-light.png");
  await box().press("Tab");
  await expect(box()).toHaveValue("Tell the harbour office");
  await box().fill("");
  await desktop.send("Once more, please");
  await expect(box()).toHaveAttribute("placeholder", "Tell the harbour office");
  await page.evaluate(() => window.haarness.preferences({ suggestNext: false }));
  await expect(box()).not.toHaveAttribute("placeholder", "Tell the harbour office");
  await page.evaluate(() => window.haarness.preferences({ suggestNext: true }));
});

test("a computer is added over SSH, followed and disconnected", async () => {
  test.setTimeout(300_000);
  const { page } = desktop;
  await desktop.look("dark");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: "Servers", exact: true }).click();
  await settings.getByRole("button", { name: "Add SSH server", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Connect to server", exact: true });
  const computer = form.getByRole("combobox", { name: "Computer", exact: true });
  await expect(form.getByRole("option")).toHaveCount(2);
  await expect(form.getByRole("option").first()).toContainText("me@10.0.0.5:2222");
  await desktop.shot("ssh-hosts-dark.png");
  await computer.fill("bu");
  await computer.press("ArrowDown");
  await computer.press("Enter");
  await expect(computer).toHaveValue("build-box");
  await form.getByRole("textbox", { name: "Folder", exact: true }).fill("code/app");
  await form.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(form.getByRole("alert")).toContainText("doesn’t have Pengby yet", { timeout: 60_000 });
  await expect(form.locator("code")).toContainText("install.sh");
  await expect(form.getByRole("button", { name: "Install and connect", exact: true })).toBeVisible();
  await desktop.shot("ssh-not-installed-dark.png");
  // Installed there by hand meanwhile: typing again starts over.
  remote.install();
  await form.getByRole("textbox", { name: "Name", exact: true }).fill("Build box");
  await computer.fill("me@build-box:2222");
  await form.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(form).toHaveCount(0, { timeout: 120_000 });
  const row = settings.locator(".setting-row", { hasText: "Build box" });
  await expect(row.locator(".ssh-state")).toHaveText("Connected");
  await expect(row).toContainText("Current");
  await expect.poll(() => page.evaluate(async () => (await window.haarness.boot()).recent.find((item) => item.ssh)?.workspace)).toContain("code/app");
  await desktop.shot("desktop-ssh-mcp-memory-settings.png");
  // The tunnel is cut: it comes back by itself.
  const tunnel = Number(readFileSync(join(desktop.temporary, "tools/tunnel"), "utf8"));
  writeFileSync(join(desktop.temporary, "tools/refuse"), "ssh: connect to host build-box port 22: Connection refused\n");
  process.kill(tunnel);
  await expect(row.locator(".ssh-state")).toHaveText("Reconnecting", { timeout: 30_000 });
  rmSync(join(desktop.temporary, "tools/refuse"));
  await expect(row.locator(".ssh-state")).toHaveText("Connected", { timeout: 60_000 });
  await row.getByRole("button", { name: "Options for Build box", exact: true }).click();
  await page.getByRole("menuitem", { name: "Disconnect", exact: true }).click();
  await expect(row.locator(".ssh-state")).toHaveText("Disconnected", { timeout: 60_000 });
  await expect(row.getByRole("button", { name: "Connect", exact: true })).toBeVisible();
  const again = Number(readFileSync(join(desktop.temporary, "tools/tunnel"), "utf8"));
  await expect.poll(() => { try { process.kill(again, 0); return "runs"; } catch { return "gone"; } }).toBe("gone");
  await settings.getByRole("button", { name: "Close settings", exact: true }).click();
});

test("a local MCP server rests unless it is kept running", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  await page.getByRole("region", { name: "Project harbour", exact: true }).getByRole("button", { name: "Fog signals", exact: true }).click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 60_000 });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: "MCP servers", exact: true }).click();
  const block = (name: string) => settings.locator(".setting-block", { has: page.getByRole("heading", { name, exact: true }) });
  await expect(block("charts").locator(".mcp-process")).toHaveText("Running");
  await expect(block("tides").locator(".mcp-process")).toHaveText("Resting", { timeout: 60_000 });
  const keep = settings.getByRole("switch", { name: "Keep tides running when idle", exact: true });
  await expect(keep).not.toBeChecked();
  await expect(settings.getByRole("switch", { name: "Keep charts running when idle", exact: true })).toBeChecked();
  await expect(block("tides")).toContainText("Normally local servers rest after 5 minutes of inactivity and restart on demand.");
  await keep.click();
  await expect(keep).toBeChecked();
  await expect.poll(() => JSON.parse(readFileSync(join(desktop.workspace, ".pengby/pengby.json"), "utf8")).mcp.tides.keepAlive).toBe(true);
  await expect(block("tides").locator(".mcp-process")).toHaveText("Running", { timeout: 60_000 });
  await desktop.shot("mcp-dark.png");
});

test("memory is the project's or the person's own, and an extension can add one", async () => {
  test.setTimeout(240_000);
  const { page } = desktop;
  const team = join(desktop.temporary, "team-notes");
  await mkdir(team, { recursive: true });
  await writeFile(join(team, "index.ts"), 'export default { apiVersion: 1, name: "team_notes", memory: { recall: async () => "Ask Bo about the crane." } };\n');
  execFileSync(binary, ["--workspace", desktop.workspace, "extension", "install", join(team, "index.ts")], { env: desktop.env, timeout: 120_000 });
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: "Memory", exact: true }).click();
  const scope = settings.getByRole("radiogroup", { name: "Whose memory", exact: true });
  await expect(settings.getByText("0 memories", { exact: true })).toBeVisible();
  await scope.getByRole("radio", { name: "Your memory (all projects)", exact: true }).click();
  await expect(settings.getByRole("switch", { name: "Enable your memory", exact: true })).toBeChecked();
  await settings.getByRole("button", { name: "Add memory", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Add memory", exact: true });
  await editor.getByLabel("Memory name", { exact: true }).fill("short-answers");
  await editor.getByLabel("Memory description", { exact: true }).fill("Prefers short answers");
  await editor.getByLabel("Memory content", { exact: true }).fill("Keep answers to a few sentences.");
  await editor.getByRole("button", { name: "Save memory", exact: true }).click();
  await expect(settings.getByText("1 memory", { exact: true })).toBeVisible();
  const notes = settings.getByRole("switch", { name: "Use what team_notes remembers", exact: true });
  await expect(notes).not.toBeChecked({ timeout: 60_000 });
  await notes.click();
  await expect(notes).toBeChecked();
  await expect.poll(() => execFileSync(binary, ["--workspace", desktop.workspace, "extension", "memory"], { env: desktop.env, encoding: "utf8" }).trim(), { timeout: 30_000 }).toBe("team_notes");
  await desktop.shot("memory-dark.png");
  await scope.getByRole("radio", { name: "This project", exact: true }).click();
  await expect(settings.getByText("0 memories", { exact: true })).toBeVisible();
  await settings.getByRole("button", { name: "Close settings", exact: true }).click();
});

test("it all reads from right to left in Arabic", async () => {
  test.setTimeout(240_000);
  const { page, workspace } = desktop;
  git(workspace, "switch", "-q", "keep-order");
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  // The box an element takes, once it no longer moves.
  const at = async (selector: string) => (await page.locator(selector).first().boundingBox())!;
  const inside = async (selector: string) => {
    const box = await at(selector), view = page.viewportSize()!;
    expect(box.x, selector).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width, selector).toBeLessThanOrEqual(view.width);
    return box;
  };
  await page.locator(".branch-pill").click();
  await page.keyboard.press("Escape");
  await expect(page.locator(".pull-badge")).toContainText("#142");
  if (!(await page.locator(".pull-pane").isVisible())) await page.locator(".pull-badge").click();
  await expect(page.locator(".pull-pane")).toBeVisible();
  await page.locator(".branch-pill").click();
  await expect(page.locator(".branch-popover [role=option]").first()).toContainText("keep-order");
  // The menu hangs from the side its button begins on, and the panel is on the left.
  const pill = await at(".branch-pill"), menu = await inside(".branch-popover");
  expect(Math.abs(menu.x + menu.width - (pill.x + pill.width))).toBeLessThan(2);
  expect((await inside(".pull-pane")).x).toBeLessThan(pill.x);
  await desktop.shot("desktop-workflows-rtl.png");
  await page.keyboard.press("Escape");
  await page.locator(".now-entry").click();
  await inside(".now-feed");
  await desktop.shot("now-rtl.png");
  await page.locator(".sessions").getByText("Fog signals", { exact: true }).click();
  await box().fill("/followups ");
  await box().press("Enter");
  await expect(page.locator(".follow-up").first()).toBeVisible();
  await desktop.shot("follow-ups-rtl.png");
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");
});
