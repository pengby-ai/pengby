import { test, expect } from "@playwright/test";
import { Pengby } from "@haarness/sdk";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, writeFileSync } from "node:fs";
import { mkdir, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { startDesktopApp, type DesktopApp } from "./fixtures/desktop-app";

/*
 * Going back to a chat or a project. What the window knows shows at once and
 * is read again behind it; what happened there meanwhile is part of it, and
 * nothing of one project ever shows in another.
 */
test.skip(process.platform === "win32", "the program is held with a shell script");
test.describe.configure({ mode: "serial" });

const real = resolve(process.env.HAARNESS_BIN ?? "../../target/debug/pengby");
let desktop: DesktopApp;
let harbour: Pengby;
const ids: Record<string, string> = {};
const held = () => join(desktop.temporary, "held");
const other = () => join(desktop.temporary, "harbour");

const row = (title: string) => desktop.page.locator(".sessions").getByRole("button", { name: title, exact: true });
const project = (name: string) => desktop.page.locator(".project-list").getByRole("button", { name, exact: true }).first();
const transcript = () => desktop.page.locator(".transcript");
const loading = () => desktop.page.getByRole("status", { name: "Loading chat…", exact: true });
const opened = async (name: string) => {
  await expect(desktop.page.locator(".titlebar-caption")).toContainText(name);
  await expect(desktop.page.locator(".application")).toHaveAttribute("data-project-ready", "true");
};
const say = async (client: Pengby, thread: string, text: string) =>
  client.waitTurn((await client.startTurn(thread, { requestId: crypto.randomUUID(), text })).id);
const server = (folder: string) => {
  const { url, token } = JSON.parse(
    execFileSync(real, ["--workspace", folder, "--trust-project", "desktop"], {
      env: desktop.env, input: '{"action":"connect"}', encoding: "utf8", timeout: 120_000,
    }),
  );
  return new Pengby({ baseUrl: url, token });
};
/** Holds the reads whose address has `match` until the answer is called. */
async function hold(match: string) {
  await desktop.app.evaluate((_, match) => {
    const state = globalThis as any;
    Object.assign(state, { match, held: 0, gate: new Promise<void>((resolve) => (state.release = resolve)) });
  }, match);
  return {
    count: () => desktop.app.evaluate(() => (globalThis as any).held as number),
    release: () =>
      desktop.app.evaluate(() => {
        const state = globalThis as any;
        state.match = "";
        state.release();
      }),
  };
}

test.beforeAll(async () => {
  test.setTimeout(240_000);
  desktop = await startDesktopApp("going-back", {
    project: "orchard",
    env: (temporary) => {
      // The program, which waits while a file named `held` is there.
      const path = join(temporary, "program");
      writeFileSync(path, `#!/bin/sh\nwhile [ -e "${join(temporary, "held")}" ]; do sleep 0.05; done\nexec "${real}" "$@"\n`);
      chmodSync(path, 0o755);
      return { HAARNESS_BIN: path };
    },
  });
  // Installed before the second project's client is made; the first project's
  // is made anew when it is opened again after its server ended.
  await desktop.app.evaluate(() => {
    const state = globalThis as any;
    const fetch = globalThis.fetch;
    state.held = 0;
    globalThis.fetch = async (...args) => {
      if (state.match && String(args[0]).includes(state.match) && (args[1]?.method ?? "GET") === "GET") {
        state.held++;
        await state.gate;
      }
      return fetch(...args);
    };
  });
  await mkdir(join(other(), ".pengby"), { recursive: true });
  await writeFile(join(other(), ".pengby/config.toml"), '[defaults]\nprovider="echo"\nmodel="echo-1"\n[snapshots]\nenabled = true\n');
  await desktop.app.evaluate(({ dialog }, directory) => {
    dialog.showOpenDialog = async () => ({ canceled: false, filePaths: [directory] });
  }, other());
  await desktop.page.getByRole("button", { name: /^Open (another )?project/ }).first().click();
  await opened("harbour");
  harbour = server(other());
  for (const title of ["Boats", "Ropes"]) {
    ids[title] = (await harbour.createThread({ title, provider: "echo", model: "echo-1" })).id;
    await say(harbour, ids[title], `${title} first`);
  }
  ids.Pears = (await desktop.client.createThread({ title: "Pears", provider: "echo", model: "echo-1" })).id;
  await say(desktop.client, ids.Pears, "Pears first");
});
test.afterAll(async () => {
  if (!desktop) return;
  await rm(held(), { force: true });
  harbour?.close();
  await desktop.stop(() => {
    try {
      execFileSync(real, ["--workspace", other(), "serve", "--stop"], { env: desktop.env, stdio: "ignore", timeout: 30_000 });
    } catch {}
  });
});

test("a chat seen before shows at once, with what happened in it meanwhile, while it is read again", async () => {
  await row("Ropes").click();
  await expect(transcript()).toContainText("Echo: Ropes first");
  await row("Boats").click();
  await expect(transcript()).toContainText("Echo: Boats first");
  await say(harbour, ids.Ropes, "Ropes while away");
  // Past the moment in which a chat just read is not read again.
  await desktop.page.waitForTimeout(1_200);

  const read = await hold(`/v1/threads/${ids.Ropes}/items`);
  await row("Ropes").click();
  await expect(transcript()).toContainText("Echo: Ropes while away");
  await expect(transcript()).not.toContainText("Boats");
  await expect(loading()).toHaveCount(0);
  await expect.poll(read.count).toBe(1);
  // What comes in while the read is on its way is in the chat, once.
  await say(harbour, ids.Ropes, "Ropes on screen");
  await expect(transcript()).toContainText("Echo: Ropes on screen");
  await read.release();
  await expect(transcript().locator(".message.user")).toHaveCount(3);
  await desktop.page.waitForTimeout(300);
  await expect(transcript().locator(".message.user")).toHaveCount(3);
  expect(await read.count()).toBe(1);
});

test("a code block keeps its one set of controls however often its chat is opened again", async () => {
  await say(harbour, ids.Boats, "Boats in code\n\n```sh\nhaul --slowly\n```");
  const reply = transcript().locator(".message:not(.user)", { hasText: "Echo: Boats in code" });
  for (let time = 0; time < 3; time++) {
    await row("Boats").click();
    await expect(reply.locator("pre")).toHaveText(/haul --slowly/);
    await expect(reply.locator("pre")).toHaveCount(1);
    await expect(reply.locator(".code-copy")).toHaveCount(1);
    await row("Ropes").click();
    await expect(transcript()).toContainText("Echo: Ropes on screen");
  }
});

test("a turn undone in a chat that is not on screen is not there when it is opened again", async () => {
  await row("Boats").click();
  await expect(transcript()).toContainText("Echo: Boats first");
  await harbour.revertThread(ids.Ropes, {});
  await row("Ropes").click();
  await expect(transcript()).toContainText("Echo: Ropes while away");
  await expect(transcript()).not.toContainText("Echo: Ropes on screen");
  // Sent in its place: the undone turn is gone from the server as well.
  await row("Boats").click();
  await expect(transcript()).toContainText("Echo: Boats first");
  await say(harbour, ids.Ropes, "Ropes instead");
  await row("Ropes").click();
  await expect(transcript()).toContainText("Echo: Ropes instead");
  await expect(transcript()).not.toContainText("Ropes on screen");
});

test("a project open already comes back without running the program, and never shows another's chat", async () => {
  await project("orchard").click();
  await opened("orchard");
  await row("Pears").click();
  await expect(transcript()).toContainText("Echo: Pears first");
  await project("harbour").click();
  await opened("harbour");
  await expect(transcript()).toContainText("Echo: Ropes instead");

  await writeFile(held(), "");
  await desktop.page.evaluate(() => {
    const state = window as unknown as { mixed: string[]; stop: () => void };
    state.mixed = [];
    let frame = 0;
    const tick = () => {
      const shown = document.querySelector<HTMLElement>(".transcript");
      const text = shown?.checkVisibility() ? (shown.textContent ?? "") : "";
      const caption = document.querySelector(".titlebar-caption")?.textContent ?? "";
      if ((caption.includes("orchard") && /Ropes|Boats/.test(text)) || (caption.includes("harbour") && text.includes("Pears")))
        state.mixed.push(caption + ": " + text.slice(0, 80));
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    state.stop = () => cancelAnimationFrame(frame);
  });
  for (const [name, text] of [["orchard", "Pears first"], ["harbour", "Ropes instead"], ["orchard", "Pears first"]] as const) {
    await project(name).click();
    await opened(name);
    await expect(transcript()).toContainText("Echo: " + text);
  }
  expect(existsSync(held())).toBe(true);
  expect(
    await desktop.page.evaluate(() => {
      const state = window as unknown as { mixed: string[]; stop: () => void };
      state.stop();
      return state.mixed;
    }),
  ).toEqual([]);
  // Of the project left before, what happened since is there as well.
  await say(harbour, ids.Ropes, "Ropes after all");
  await project("harbour").click();
  await opened("harbour");
  await expect(transcript()).toContainText("Echo: Ropes after all");
  await rm(held());
  // A message still goes where it is written.
  await desktop.send("Ropes by hand");
  await expect(transcript()).toContainText("Echo: Ropes by hand");
  expect((await harbour.listItems(ids.Ropes)).some((item) => JSON.stringify(item.data).includes("Ropes by hand"))).toBe(true);
});

test("a project whose server ended is started again when it is opened", async () => {
  test.setTimeout(180_000);
  await project("orchard").click();
  await opened("orchard");
  harbour.close();
  execFileSync(real, ["--workspace", other(), "serve", "--stop"], { env: desktop.env, stdio: "ignore", timeout: 30_000 });
  await project("harbour").click();
  await opened("harbour");
  await expect(transcript()).toContainText("Echo: Ropes by hand");
  harbour = server(other());
  await say(harbour, ids.Ropes, "Ropes on the new server");
  await expect(transcript()).toContainText("Echo: Ropes on the new server");
  await expect(desktop.page.locator(".error-banner")).toHaveCount(0);
  expect(desktop.errors).toEqual([]);
});

test("a project opened while the one before is still being removed stays open", async () => {
  await opened("harbour");
  // Removing it has the program hide it from the person's other devices, which takes until it is let go.
  await writeFile(held(), "");
  const { page } = desktop;
  await page.getByRole("button", { name: "Project options for harbour", exact: true }).click();
  await page.getByRole("menuitem", { name: "Remove project", exact: true }).click();
  await page
    .getByRole("dialog", { name: "Remove harbour from the sidebar?", exact: true })
    .getByRole("button", { name: "Remove project", exact: true })
    .click();
  await expect(page.getByRole("region", { name: "Project harbour", exact: true })).toHaveCount(0);
  await project("orchard").click();
  await opened("orchard");
  await expect(transcript()).toContainText("Echo: Pears first");
  await page.evaluate(() => {
    const root = document.querySelector(".application")!;
    const state = window as unknown as { readySeen: (string | null)[] };
    state.readySeen = [];
    new MutationObserver(() => state.readySeen.push(root.getAttribute("data-project-ready"))).observe(root, {
      attributes: true,
      attributeFilter: ["data-project-ready"],
    });
  });
  await rm(held());
  await page.waitForTimeout(4_000);
  expect(await page.evaluate(() => (window as unknown as { readySeen: string[] }).readySeen)).toEqual([]);
  await opened("orchard");
  expect(desktop.errors).toEqual([]);
});
