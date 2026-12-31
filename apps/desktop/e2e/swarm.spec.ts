import { test, expect as expectWithin, _electron as electron, type ElectronApplication, type Locator, type Page } from "@playwright/test";
import { Pengby, type TeamSnapshot } from "@haarness/sdk";
import { mkdtemp, mkdir, realpath, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { Server } from "node:http";
import { stopChatHome } from "./fixtures/chat-home";
import { isolatedEnv } from "./fixtures/isolated-env";
import type { Work } from "./fixtures/main-process";
import { gate, teamModel } from "./fixtures/team-model";

// A team in a real Desktop against a real server: it starts from /swarm, its members work in Git worktrees of
// their own, one waits for an approval, the board follows them live, the person writes on it and wakes a member,
// opens members' chats and stops one of them, then all. A chat without a team shows nothing of it.
test.describe.configure({ mode: "serial", timeout: 300_000 });

// Every step goes through a real server, Git and a model, which a busy machine takes its time over.
const expect = expectWithin.configure({ timeout: 45_000 });
let app: ElectronApplication, page: Page, client: Pengby;
let model: Server, root: string, workspace: string;
let env: Record<string, string>;
let team: TeamSnapshot;
const binary = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
const shots = process.env.HAARNESS_SCREENSHOTS;
const errors: string[] = [];
const backendGate = gate();
// Members report once the coordinator has started everyone, however long the approvals took.
const led = gate();
const forever = new Promise<never>(() => {});
const git = (...args: string[]) => execFileSync("git", args, { cwd: workspace, encoding: "utf8" });

const TASKS = [
  { title: "Agree on the passkey API", description: "Endpoints, payloads and error codes, written to docs/passkeys.md." },
  { title: "Store credentials beside sessions" },
  { title: "Registration and sign-in endpoints", depends_on: ["t1", "t2"] },
  { title: "Passkey button on the sign-in screen", depends_on: ["t1"] },
  { title: "Read every branch before it is merged", depends_on: ["t3", "t4"] },
];
const task = (id: string, status: string, owner = "me") => ({ call: { name: "team_task", arguments: { id, status, owner } } });
const post = (body: string) => ({ call: { name: "team_post", arguments: { body } } });

test.beforeAll(async () => {
  test.setTimeout(240000);
  root = await realpath(await mkdtemp(join(tmpdir(), "haarness-swarm-ui-")));
  workspace = join(root, "project");
  await mkdir(join(workspace, ".haarness"), { recursive: true });
  await writeFile(join(workspace, "README.md"), "# Shop\n");
  await writeFile(join(workspace, ".env"), "TOKEN=fixture\n");
  await writeFile(join(workspace, ".gitignore"), ".env\n.haarness\n");
  git("init", "-b", "main");
  git("add", ".");
  git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "commit", "-m", "Start");
  const spawn = (name: string, role: string, brief: string, workspace = "worktree") => ({
    call: { name: "team_spawn", arguments: { name, role, brief, workspace } },
  });
  const scripted = await teamModel({
    coordinator: [
      {
        call: {
          name: "team_create",
          arguments: {
            title: "Passkey sign-in",
            goal: "People sign in with a passkey, and every session that exists today keeps working.",
            tasks: TASKS,
          },
        },
      },
      spawn("backend", "Endpoints and storage", "Take `t1`, then `t2` and `t3`. The session table must not change."),
      spawn("ui", "Sign-in screen", "Take `t4` once `t1` is done."),
      spawn("review", "Reads every branch", "Wait until I name a branch to read.", "inherit"),
      post("@backend start with `t1`. The screen can begin once the API is written down."),
      { say: "Three people are on it. I will check each branch before it is merged.", then: led.open },
      { after: "The API is in", ...task("t1", "done", "backend") },
      { say: "The API is agreed." },
      { after: "stored beside sessions", say: "I read the branch next." },
      { after: "table of its own", say: "Good: nothing else to change there." },
    ],
    backend: [
      task("t1", "in_progress"),
      {
        until: led.opened,
        ...post(
          "The API is in `docs/passkeys.md`, @coordinator:\n\n- `POST /passkeys/challenge` starts a sign-in\n- `POST /passkeys/verify` ends it\n\nThe session table stays as it is.",
        ),
      },
      task("t2", "in_progress"),
      { until: backendGate.opened, ...task("t2", "review") },
      { say: "Credentials are stored beside sessions." },
      { after: "Which database", ...post("It is in SQLite, in a table of its own: `credentials`.") },
      { say: "Answered." },
    ],
    ui: [
      { until: led.opened, say: "I have read the sign-in screen. The button fits under the password field." },
      { after: "take `t4`", ...task("t4", "in_progress") },
      { call: { name: "read", arguments: { path: ".env" } } },
      { until: forever, say: "Never said." },
    ],
    review: [{ until: led.opened, say: "Ready when a branch is." }],
  });
  model = scripted.server;
  await writeFile(
    join(workspace, ".haarness/config.toml"),
    '[defaults]\nprovider="house"\nmodel="house-1"\napproval_mode="review"\n' +
      `[providers.house]\nname="House models"\nprotocol="openai-chat-completions"\nbase_url="http://127.0.0.1:${scripted.port}/v1"\nrequires_auth=false\ntools=true\n`,
  );
  env = isolatedEnv();
  Object.assign(env, {
    HAARNESS_BIN: binary,
    HAARNESS_HOME: join(root, "home"),
    HAARNESS_DATA_DIR: join(root, "data"),
    HAARNESS_DESKTOP_DATA: join(root, "desktop"),
    HAARNESS_TEST_PROVIDER: "1",
    HAARNESS_DESKTOP_TEST: "1",
  });
  delete env.ELECTRON_RUN_AS_NODE;
  delete env.ELECTRON_RENDERER_URL;
  app = await electron.launch({ args: ["."], env, timeout: 60000 });
  page = await app.firstWindow();
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1360, height: 900 });
  await app.evaluate(({ dialog }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
  }, workspace);
  await page.getByRole("button", { name: "Open another project", exact: true }).click();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 90000 });
  const connection = JSON.parse(
    execFileSync(binary, ["--workspace", workspace, "--trust-project", "desktop"], {
      env,
      input: '{"action":"connect"}',
      encoding: "utf8",
      timeout: 120000,
    }),
  );
  client = new Pengby({ baseUrl: connection.url, token: connection.token });
});

test.afterAll(async () => {
  // Electron alone can take a minute to end on a busy machine.
  test.setTimeout(300_000);
  client?.close();
  await app?.close();
  model?.closeAllConnections();
  model?.close();
  // Desktop opened a server for each member's worktree too, and those outlive the window.
  const folders = git("worktree", "list", "--porcelain").match(/(?<=^worktree ).+$/gm) ?? [];
  for (const folder of folders)
    try {
      execFileSync(binary, ["--workspace", folder, "--trust-project", "serve", "--stop"], { env, stdio: "ignore", timeout: 30000 });
    } catch {}
  stopChatHome(binary, env);
  if (root) await rm(root, { recursive: true, force: true }).catch(() => {});
});

const strip = () => page.locator(".swarm-strip");
const board = () => page.getByRole("region", { name: "Team board" });
const member = (name: string) => board().locator(".swarm-member").filter({ has: page.getByRole("button", { name: `Open ${name}`, exact: true }) });
const taskRow = (title: string) => board().locator(".swarm-task", { hasText: title });
const composer = () => page.locator("[data-composer-input]");
const box = () => board().getByRole("combobox", { name: "Post to the board, or @mention a teammate…" });
async function theme(theme: "dark" | "light") {
  await page.evaluate((theme) => window.haarness.preferences({ theme }), theme);
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.waitForTimeout(500);
}
/** Presses `button` until `took`, as a person does: the server asks for another try when a busy machine keeps it
 * from telling which program sent the request. */
const press = (button: Locator, took: (within: { timeout: number }) => Promise<void>) =>
  expect(async () => {
    if (await button.isVisible()) await button.click({ timeout: 5000 });
    await took({ timeout: 10_000 });
  }).toPass({ timeout: 120_000 });
/** Whether the app keeps the computer awake for its chats. */
const awake = () => app.evaluate(() => (globalThis as unknown as { haarnessWork: Work }).haarnessWork.awake());
async function picture(name: string) {
  await page.mouse.move(640, 300);
  if (shots) await page.screenshot({ path: join(shots, `${name}.png`) });
}

test("a chat without a team shows none, and /swarm starts one after each kind of member is allowed", async () => {
  const { id } = await client.createThread({ title: "Something else", provider: "house", model: "house-1" });
  await page.locator(".sessions").getByRole("button", { name: "Something else", exact: true }).click();
  await expect(composer()).toBeVisible();
  await expect(strip()).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Show Team panel" })).toHaveCount(0);
  await client.updateThread(id, { archived: true });

  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await composer().fill("/swarm People sign in with a passkey. Every session that exists today keeps working.");
  await composer().press("Enter");
  // Who joins, and what it is told, is the person's to allow.
  const approval = page.locator(".approval");
  await expect(approval).toContainText("Start a team member");
  await expect(approval).toContainText("@backend · Endpoints and storage · Worktree");
  await expect(approval).toContainText("The session table must not change.");
  await picture("swarm-approval");
  const once = approval.getByRole("button", { name: "Allow once", exact: true });
  await press(once, (within) => expect(approval).not.toContainText("@backend", within));
  await expect(approval).toContainText("@ui · Sign-in screen · Worktree");
  await press(once, (within) => expect(approval).not.toContainText("@ui", within));
  await expect(approval).toContainText("@review · Reads every branch");
  await expect(approval).not.toContainText("Worktree");
  await press(once, (within) => expect(approval).toHaveCount(0, within));
  await expect(strip()).toContainText("Passkey sign-in");
});

test("the strip opens the board, which follows its members, tasks and messages", async () => {
  await expect(strip()).toContainText("1 working");
  await expect(strip()).toContainText("1/5 tasks");
  await expect(strip()).toHaveAttribute("aria-pressed", "false");
  await strip().click();
  await expect(board()).toBeVisible();
  await expect(strip()).toHaveAttribute("aria-pressed", "true");
  await expect(board().getByRole("heading", { name: "Passkey sign-in" })).toBeVisible();
  await expect(member("backend")).toContainText("Working");
  await expect(member("backend")).toContainText("Endpoints and storage");
  await expect(member("backend").locator(".swarm-branch")).toHaveAttribute("title", /^swarm\/passkey-sign-in-\w+\/backend$/);
  await expect(member("review").locator(".swarm-branch")).toHaveCount(0);
  await expect(taskRow("Agree on the passkey API")).toContainText("Done");
  await expect(taskRow("Store credentials")).toContainText("In progress");
  await expect(taskRow("Store credentials")).toContainText("backend");
  await expect(board().getByRole("log")).toContainText("POST /passkeys/challenge");
  await expect(board().locator(".markdown ul").first()).toHaveCSS("list-style-type", "disc");
  // Two worktrees of the real repository, beside the project and not in it.
  [team] = await Promise.all((await client.listTeams()).map((item) => client.getTeam(item.id)));
  const paths = team.members.flatMap((item) => (item.worktreePath ? [item.worktreePath] : []));
  expect(paths).toHaveLength(2);
  for (const path of paths) expect(git("worktree", "list")).toContain(path);
  // The transcript says what the coordinator did in words.
  await expect(page.locator(".transcript, .messages, main").first()).toContainText("Started a team");
});

test("the person mentions a member on the board, and it wakes and waits for an approval", async () => {
  await box().fill("");
  await box().pressSequentially("@u");
  const options = page.getByRole("listbox", { name: "Members" });
  await expect(options.getByRole("option")).toHaveCount(1);
  await box().press("Enter");
  await expect(box()).toHaveValue("@ui ");
  await box().pressSequentially("take `t4`, the API is written down.");
  await box().press("Enter");
  await expect(box()).toHaveValue("");
  await expect(board().getByRole("log")).toContainText("take t4, the API is written down.");
  await expect(member("ui")).toContainText("Waiting for you");
  await expect(strip()).toContainText("1 working");
  await expect(strip()).toContainText("1 waiting");
  // The request of a member is answered in the coordinator's chat.
  await expect(page.locator(".approval")).toContainText(".env");
  const active = await client.activeTurns();
  expect(active.map((turn) => turn.threadId).sort()).toEqual(
    team.members.filter((item) => ["backend", "ui"].includes(item.name)).map((item) => item.threadId).sort(),
  );
  // The coordinator rests, yet the team's work keeps the computer awake, and quitting asks about its one chat.
  await expect.poll(awake).toBe(true);
  await app.evaluate(({ app }) => {
    const { signals } = (globalThis as unknown as { haarnessWork: Work }).haarnessWork;
    const asked: number[] = ((globalThis as { askedToQuit?: number[] }).askedToQuit = []);
    signals.ask = async (chats) => (asked.push(chats), false);
    app.quit();
  });
  await expect.poll(() => app.evaluate(() => (globalThis as { askedToQuit?: number[] }).askedToQuit)).toEqual([1]);
  await app.evaluate(() => void delete (globalThis as unknown as { haarnessWork: Work }).haarnessWork.signals.ask);
  await theme("dark");
  await picture("swarm-waiting-dark");
  await press(page.locator(".approval").getByRole("button", { name: "Allow once", exact: true }), (within) =>
    expect(page.locator(".approval")).toHaveCount(0, within),
  );
  await expect(member("ui")).toContainText("Working");
  await expect(strip()).toContainText("2 working");
});

test("the board reads well in dark, in light and from right to left", async () => {
  for (const shade of ["dark", "light"] as const) {
    await theme(shade);
    await picture(`desktop-swarm-board-${shade}`);
  }
  await theme("dark");
  await page.evaluate(() => window.haarness.preferences({ language: "ar" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
  await expect(page.locator(".swarm-board")).toContainText("المنسّق");
  await page.waitForTimeout(300);
  await picture("desktop-swarm-board-rtl");
  // Nothing in the panel is wider than it, at its usual width and at its narrowest.
  const fits = () =>
    page.locator(".swarm-board").evaluate((element) =>
      [element, ...element.querySelectorAll(".swarm-work, .swarm-feed")].every((part) => part.scrollWidth <= part.clientWidth + 1),
    );
  expect(await fits()).toBe(true);
  await page.evaluate(() => window.haarness.preferences({ language: "en" }));
  await expect(page.locator("html")).toHaveAttribute("dir", "ltr");
  await page.setViewportSize({ width: 960, height: 640 });
  await page.waitForTimeout(300);
  expect(await fits()).toBe(true);
  await expect(box()).toBeInViewport();
  await picture("swarm-small");
  await page.setViewportSize({ width: 1360, height: 900 });
});

test("a member's chat opens from the board, and the board stays beside it", async () => {
  await member("backend").getByRole("button", { name: "Open backend" }).click();
  await expect(member("backend")).toHaveAttribute("data-here", "true");
  await expect(board()).toBeVisible();
  await expect(strip()).toBeVisible();
  await picture("swarm-member-chat");
  // Its work goes on meanwhile, and the board says so.
  backendGate.open();
  await expect(taskRow("Store credentials")).toContainText("Review");
  await expect(member("backend")).not.toContainText("Working");
  await member("Coordinator").getByRole("button", { name: "Open Coordinator" }).click();
  await expect(member("Coordinator")).toHaveAttribute("data-here", "true");
});

test("an idle member wakes when it is named, and answers on the board", async () => {
  await box().fill("@backend Which database holds the credentials?");
  // The offer of names is gone once the name is whole.
  await expect(page.getByRole("listbox", { name: "Members" })).toHaveCount(0);
  await box().press("Enter");
  await expect(board().getByRole("log")).toContainText("a table of its own");
});

test("a window that opens later finds the board as it is", async () => {
  await page.reload();
  await expect(page.locator(".application")).toHaveAttribute("data-project-ready", "true", { timeout: 90000 });
  await expect(strip()).toContainText("1/5 tasks");
  await expect(strip()).toContainText("1 working");
  // Without a goal, the command shows the board.
  await composer().fill("/swarm");
  await page.keyboard.press("Escape");
  await composer().press("Enter");
  await expect(board()).toBeVisible();
  await expect(composer()).toHaveText("");
  await expect(board().getByRole("log")).toContainText("a table of its own");
});

test("one member stops at once, the whole team after a question, and its work stays", async () => {
  await member("ui").hover();
  await press(member("ui").getByRole("button", { name: "Stop ui" }), (within) => expect(member("ui")).toContainText("Stopped", within));
  expect((await client.activeTurns()).length).toBe(0);
  await expect.poll(awake).toBe(false);

  const dialog = page.getByRole("dialog", { name: "Stop the whole team?" });
  await press(board().getByRole("button", { name: "Stop team", exact: true }), async (within) => {
    await expect(dialog).toContainText("One with uncommitted changes or unmerged commits always stays.", within);
    await picture("swarm-stop");
    await dialog.getByRole("button", { name: "Stop team", exact: true }).click();
    await expect(dialog).toHaveCount(0, within);
    await expect(box()).toHaveCount(0, within);
  });
  await expect(strip()).toContainText("Stopped");
  await expect(board().getByRole("log")).toContainText("a table of its own");
  for (const item of team.members) if (item.worktreePath) expect(existsSync(item.worktreePath)).toBe(true);
  await picture("swarm-stopped");

  // Another chat has no board, and the panel goes with it.
  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await expect(page.locator(".swarm-board")).toHaveCount(0);
  await expect(strip()).toHaveCount(0);
  expect(errors).toEqual([]);
});
