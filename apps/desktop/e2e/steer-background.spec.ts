import { test, expect, type Locator } from "@playwright/test";
import type { Item, Thread, Turn } from "@haarness/sdk";
import { existsSync } from "node:fs";
import { rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";
import { writeEngine } from "./fixtures/mock-engine.mjs";

/*
 * Work a chat waits for and need not: sent to the background from its card,
 * or moved there because the person wrote while it went on. Either way it is
 * never stopped, the chat answers at once, and the result comes back by
 * itself. The engine is a stand-in program (fixtures/mock-engine.mjs) that
 * works until the file `release` is there, and so does Pengby's own agent.
 * HAARNESS_SHOTS=<folder> keeps pictures there.
 */
test.describe.configure({ mode: "serial" });

const ASKED = "how is it going?";
/** The reply Pengby gives the person while the work goes on. */
const PROGRESS = "Still going: Claude Code is on `npm test`, its first step. I'll post the result here as soon as it is done.";
let desktop: DesktopApp;
let release: string;
const released = async () => {
  while (!existsSync(release)) await new Promise((done) => setTimeout(done, 50));
};

const button = (name: string | RegExp, within: Locator | DesktopApp["page"] = desktop.page) =>
  within.getByRole("button", { name, exact: typeof name === "string" });
const transcript = () => desktop.page.locator(".transcript");
const replies = () => transcript().locator("article.assistant");
const row = (title: string) => transcript().locator(".agent-task-row", { hasText: title });
const card = (title: string) => row(title).locator(".agent-task");
const toBackground = (title: string) => button(/^Send to background/, row(title));
const working = async () => (await desktop.client.activeTurns()).map((turn: Turn) => turn.threadId).sort();

async function say(text: string) {
  await desktop.page.locator(".composer textarea").fill(text);
  await desktop.page.locator(".composer textarea").press("Enter");
  await expect(transcript().locator(".message.user").last()).toContainText(text);
}
/** Lets the chat hand work out: each engine is asked about first. */
async function allow() {
  const asked = desktop.page.locator(".prompt-dock.approval");
  await expect(asked).toContainText("Hand work to an external engine");
  // A busy computer may not find out in time which program answered; the card then asks to try again.
  await expect(async () => {
    if (await asked.count()) await button("Allow once", asked).click({ timeout: 2_000 });
    await expect(asked).toHaveCount(0, { timeout: 5_000 });
  }).toPass();
}
async function agentAtWork(title: string): Promise<string> {
  await expect(card(title)).toHaveAttribute("data-status", "running");
  await expect(toBackground(title)).toBeVisible();
  return (await card(title).getAttribute("data-child-id"))!;
}
/** What the agent's own chat holds: it ran once, to its end, and was never stopped. */
async function endedByItself(agent: string) {
  await expect.poll(async () => (await desktop.client.threadActivity(agent)).lastTurn?.status).toBe("completed");
  const items: Item[] = await desktop.client.listItems(agent);
  expect(items.filter((item) => item.data.type === "user_message" && !item.data.synthetic)).toHaveLength(1);
  expect(items.some((item) => item.data.type === "tool_result" && item.data.is_error)).toBe(false);
}
/** The card's parts stay inside it, in one line, and never under each other. */
async function tidy(title: string) {
  const found = await row(title).evaluate((element) => {
    const box = (selector: string) => element.querySelector(selector)?.getBoundingClientRect();
    const whole = element.getBoundingClientRect();
    const [send, stop, body] = [box(".agent-task-send"), box(".agent-task-stop"), box(".agent-task-body")];
    const inside = [send, stop, body].every((part) => !part || (part.left >= whole.left && part.right <= whole.right + 0.5 && part.top >= whole.top && part.bottom <= whole.bottom + 0.5));
    const meta = [...element.querySelectorAll<HTMLElement>(".agent-task-meta > *")].map((part) => part.getBoundingClientRect()).filter((part) => part.width);
    return {
      inside,
      textClear: !send || !body || body.right <= send.left,
      metaClear: !send || meta.every((part) => part.right <= send.left + 0.5),
      metaInOneLine: meta.every((part) => Math.abs(part.top + part.height / 2 - (meta[0].top + meta[0].height / 2)) < 3),
      buttonsClear: !send || !stop || send.right <= stop.left,
      level: !send || !stop || Math.abs(send.top + send.height / 2 - (stop.top + stop.height / 2)) <= 1,
      wider: element.scrollWidth - element.clientWidth,
    };
  });
  expect(found).toEqual({ inside: true, textClear: true, metaClear: true, metaInOneLine: true, buttonsClear: true, level: true, wider: 0 });
}
async function pictures(name: string) {
  for (const theme of ["light", "dark"] as const) {
    await desktop.look(theme);
    await desktop.shot(`${name}-${theme}.png`);
  }
}

test.beforeAll(async () => {
  test.setTimeout(300_000);
  const hand = (description: string, more = {}) => ({
    name: "delegate_harness",
    arguments: { engine: "claude-code", prompt: "Run the whole test suite and hold until it ends.", description, ...more },
  });
  const own = (description: string, prompt: string) => ({ name: "task", arguments: { agent: "general", description, prompt } });
  desktop = await startDesktopApp("steer-background", {
    project: "orchard",
    config: '[permissions]\nbash="allow"\n',
    env: (temporary) => {
      release = join(temporary, "release");
      writeEngine(join(temporary, "claude"), "claude");
      return {
        MOCK_ENGINE_RELEASE: release,
        PENGBY_CLAUDE_CODE_PATH: join(temporary, "claude"),
      };
    },
    lines: [
      // What comes back by itself, before what was asked: it names the same work.
      { when: /<summary>Run the orchard tests.*: completed/, say: "Claude Code is done: all 42 tests pass, so the release can be tagged." },
      { when: /<summary>Check the payment tests: completed/, say: "The payment tests pass too: 42 of 42. Nothing stands in the way of the refund change." },
      { when: /<summary>Read the pruning guide: completed/, say: "The guide says to prune in late winter." },
      { when: /<summary>Test the irrigation: completed/, say: "The irrigation tests pass." },
      { when: /how is it going/, say: PROGRESS },
      { when: /and the build/, say: "It is compiling: 3 of 8 packages so far." },
      { when: /<command id=/, say: "The build is done: all 8 packages linked." },
      {
        when: /before we tag the release/, title: "Tests before the release", 
        call: hand("Run the orchard tests and every other check the release needs", { model: "opus", effort: "high" }),
        say: "Claude Code runs the suite in the background. I'll tell you how it ends.",
      },
      { when: /refund change safe/, title: "Is the refund change safe?", call: hand("Check the payment tests"), say: "The payment tests pass." },
      {
        when: /guide and the irrigation/, title: "Guide and irrigation",
        together: [own("Read the pruning guide", "Read the pruning guide to its end"), hand("Test the irrigation")],
        say: "Both are done.",
      },
      { when: /Read the pruning guide to its end/, say: "Prune in late winter.", until: released },
      {
        when: /build the orchard/, title: "Build",
        call: { name: "bash", arguments: { command: "echo 'compiled 3 of 8'; until [ -f ../release ]; do sleep 0.1; done; echo 'linked 8 packages'", description: "Build every package" } },
        say: "Built.",
      },
    ],
  });
  await desktop.client.updateEngine("claude-code", { enabled: true });
  await expect.poll(async () => (await desktop.client.listEngines()).find((engine) => engine.id === "claude-code")?.enabled).toBe(true);
});
test.beforeEach(async () => {
  await rm(release, { force: true });
});
test.afterAll(async () => {
  if (!desktop) return;
  await writeFile(release, "").catch(() => {});
  await desktop.stop();
});

test("an engine's card sends its work to the background, where it ends by itself and reports back", async () => {
  const chat = await desktop.open("Tests before the release");
  await say("Have @claude-code run the tests before we tag the release");
  await allow();
  const agent = await agentAtWork("Run the orchard tests");
  await expect(row("Run the orchard tests").locator(".agent-task-engine")).toContainText("Claude Code");
  await expect(row("Run the orchard tests").locator(".agent-task-detail")).toContainText(/npm test|Run the tests/);
  await expect(button(/^Stop agent task/, row("Run the orchard tests"))).toBeVisible();
  await tidy("Run the orchard tests");
  await pictures("engine-card-send-to-background");
  // As narrow as the window goes, too.
  const { width, height } = desktop.page.viewportSize()!;
  await desktop.page.setViewportSize({ width: 900, height });
  await tidy("Run the orchard tests");
  await pictures("engine-card-send-to-background-narrow");
  // And with little left of it for the chat.
  await button("Show side panel").click();
  await expect(desktop.page.locator(".side-panel")).toBeVisible();
  await tidy("Run the orchard tests");
  await pictures("engine-card-send-to-background-beside-panel");
  await button("Hide side panel").click();
  await desktop.page.setViewportSize({ width, height });
  expect(await working()).toEqual([agent, chat].sort());

  await toBackground("Run the orchard tests").click();
  await expect(card("Run the orchard tests")).toHaveAttribute("data-status", "background");
  await expect(card("Run the orchard tests")).toHaveAttribute("aria-description", "Working in background");
  await expect(toBackground("Run the orchard tests")).toHaveCount(0);
  // The chat goes on without it, and the engine works on.
  await expect(replies().last()).toContainText("runs the suite in the background");
  await expect.poll(working).toEqual([agent]);
  await expect(button(/^Stop agent task/, row("Run the orchard tests"))).toBeVisible();
  await tidy("Run the orchard tests");
  await pictures("engine-card-in-background");

  await writeFile(release, "");
  await expect(replies().last()).toContainText("all 42 tests pass, so the release can be tagged");
  await expect(card("Run the orchard tests")).toHaveAttribute("data-status", "completed");
  await expect(row("Run the orchard tests").locator(".agent-task-engine")).toContainText("Claude Code");
  await desktop.settled();
  await endedByItself(agent);
  await pictures("engine-card-reported");
});

test("a message sent while an engine works is answered right away, and the engine still delivers", async () => {
  const chat = await desktop.open("Is the refund change safe?");
  await say("Is the refund change safe? Ask @claude-code to check the payment tests");
  await allow();
  const agent = await agentAtWork("Check the payment tests");
  await expect(row("Check the payment tests").locator(".agent-task-detail")).toContainText(/npm test|Run the tests/);

  await say(ASKED);
  // No one has to wait for the tests: they are still held.
  await expect(replies().last()).toContainText("Still going: Claude Code is on npm test");
  await expect(card("Check the payment tests")).toHaveAttribute("data-status", "background");
  await expect(toBackground("Check the payment tests")).toHaveCount(0);
  await expect.poll(working).toEqual([agent]);
  await tidy("Check the payment tests");
  await pictures("answered-while-engine-works");

  // The model answered from what the call said of the work so far.
  const items: Item[] = await desktop.client.listItems(chat);
  const result = items.flatMap((item) => (item.data.type === "tool_result" ? [item.data] : []))[0];
  expect(result.is_error).toBe(false);
  for (const fact of ["engine: Claude Code", "state: running", `childThreadId: ${agent}`, "Answer the person now", "Progress so far:", "latest step: "])
    expect(result.output).toContain(fact);
  expect(result.metadata).toMatchObject({ state: "running", background: true, childThreadId: agent, engineName: "Claude Code" });

  await writeFile(release, "");
  await expect(replies().last()).toContainText("The payment tests pass too: 42 of 42");
  await expect(card("Check the payment tests")).toHaveAttribute("data-status", "completed");
  await desktop.settled();
  await endedByItself(agent);
  await expect(transcript().locator(".message.user")).toHaveCount(2);
  await pictures("engine-delivered-after-the-answer");
});

test("one message frees the chat from Pengby's own agent and an engine at once", async () => {
  const chat = await desktop.open("Guide and irrigation");
  await say("Look at the guide and the irrigation, with @claude-code for the tests");
  await allow();
  const agents = [await agentAtWork("Read the pruning guide"), await agentAtWork("Test the irrigation")];

  await say(ASKED);
  await expect(replies().last()).toContainText("Still going");
  for (const title of ["Read the pruning guide", "Test the irrigation"]) {
    await expect(card(title)).toHaveAttribute("data-status", "background");
    await tidy(title);
  }
  await expect.poll(working).toEqual([...agents].sort());
  await expect(replies().filter({ hasText: "Still going" })).toHaveCount(1);
  await pictures("answered-while-both-work");

  await writeFile(release, "");
  for (const title of ["Read the pruning guide", "Test the irrigation"])
    await expect(card(title)).toHaveAttribute("data-status", "completed");
  // Both results came back, each once. Ending together, one reply may answer both.
  const delivered = async () =>
    (await desktop.client.listItems(chat)).flatMap((item: Item) =>
      item.data.type === "user_message" && item.data.synthetic ? [item.data.text.match(/^<task id="([^"]+)" state="completed">/)?.[1]] : [],
    );
  await expect.poll(async () => (await delivered()).sort()).toEqual([...agents].sort());
  await expect(replies().last()).toContainText(/prune in late winter|irrigation tests pass/);
  await desktop.settled();
  for (const agent of agents) await endedByItself(agent);
});

test("a message sent while a long command runs is answered, and the command runs on", async () => {
  const chat = await desktop.open("Build");
  await say("Please build the orchard");
  const command = async () => (await desktop.client.listShellCommands(chat))[0];
  await expect.poll(async () => (await command())?.state).toBe("running");

  await say("and the build?");
  await expect(replies().last()).toContainText("It is compiling");
  expect(await command()).toMatchObject({ state: "running", background: true, movedBy: "person" });
  await expect.poll(working).toEqual([]);
  await pictures("answered-while-a-command-runs");

  await writeFile(release, "");
  await expect(replies().last()).toContainText("all 8 packages linked");
  expect(await command()).toMatchObject({ state: "exited", exitCode: 0 });
  await desktop.settled();
  expect((await desktop.client.listThreads()).filter((thread: Thread) => thread.id === chat)).toHaveLength(1);
  expect(desktop.errors).toEqual([]);
});
