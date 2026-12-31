/**
 * The page tools on a tab nobody has looked at, in a Chromium whose only
 * DevTools client is the extension (see fixtures/background.ts for why).
 */
import { comment, openBackground, ref, type Background } from "./fixtures/background";
import { expect, test as base } from "./fixtures/extension";

const test = base.extend<{ tab: Background }>({
  tab: async ({}, use, info) => {
    const tab = await openBackground(info.outputPath("host.log"));
    await use(tab);
    await tab.close();
  },
});

const snapshot = async (tab: Background) => (await tab.value({ type: "snapshot", tabID: tab.tabID })).value as { content: string };
/** Runs a tool and notes how long it took, for the report. */
async function timed(tab: Background, name: string, action: Record<string, unknown>) {
  const result = await tab.value({ ...action, tabID: tab.tabID });
  test.info().annotations.push({ type: "ms", description: `${name}: ${Math.round(result.ms)}` });
  return result;
}

test("clicks land on a background tab without delay and report what they changed", async ({ tab }) => {
  expect(await tab.page("document.visibilityState")).toBe("hidden");
  const page = await snapshot(tab);
  // A find in between takes nothing from the snapshot's refs.
  const found = await tab.value({ type: "find", tabID: tab.tabID, text: "Upvote comment 7" });
  expect(found.value.content).toContain(ref(page, "Upvote comment 7"));

  const quiet = await timed(tab, "click that changes nothing", { type: "click", ref: ref(page, "Do nothing") });
  expect(quiet.value.observation).toEqual({ text: "", truncated: false, changed: false });
  expect(quiet.ms).toBeLessThan(2_500);
  const limited = await timed(tab, "click that shows an error", { type: "click", ref: ref(page, "Post reply") });
  expect(limited.value.observation).toEqual({
    text: "Rate limit exceeded. Please wait 8 minutes and try again.",
    truncated: false,
    changed: true,
    added: ["Rate limit exceeded. Please wait 8 minutes and try again."],
  });
  expect(limited.ms).toBeLessThan(2_500);
  // Trusted input: the page's own handlers and a user's activation, not a scripted click.
  expect(await tab.page("heard.join()")).toBe("mousedown,click,mousedown,click");

  // The file chooser stays held back there too.
  const chooser = await timed(tab, "click that opens a file chooser", { type: "click", ref: ref(page, "Attach") });
  expect(chooser.value.fileChooser).toContain("browser_files_upload");

  const next = await timed(tab, "click on a link", { type: "click", ref: ref(page, "Next page") });
  expect(next.value).toMatchObject({ url: `${tab.origin}/next`, observation: { navigated: true, text: expect.stringContaining("Another thread starts here.") } });
  const stale = await tab.tool({ type: "click", tabID: tab.tabID, ref: ref(page, "Do nothing") });
  expect(stale.outcome).toMatchObject({ type: "failure", message: expect.stringContaining("Element ref is stale") });

  // Once the agent is quiet for 5 s the tab is hidden again, as the person left it.
  expect(await tab.page("document.visibilityState")).toBe("visible");
  await new Promise((resolve) => setTimeout(resolve, 5_500));
  expect(await tab.page("document.visibilityState")).toBe("hidden");
});

test("a background tab scrolls at once, and the page can draw what came into view", async ({ tab }) => {
  const down = await timed(tab, "scroll down", { type: "scroll", deltaY: 600 });
  const more = await timed(tab, "scroll further", { type: "scroll", deltaY: 600 });
  // A few milliseconds on a quiet machine. A wheel that waits for the tab to be shown never comes back.
  for (const { ms } of [down, more]) expect(ms).toBeLessThan(2_500);
  expect(await tab.page("scrollY")).toBe(1_200);
  await expect.poll(() => tab.page("heard.join()")).toContain("scroll");
  await tab.value({ type: "scroll", tabID: tab.tabID, deltaY: -10_000 });
  expect(await tab.page("scrollY")).toBe(0);

  // The innermost scroller under the middle of the view moves first, then the page around it.
  await tab.page(`(() => { const box = document.createElement("div"); box.id = "box"; box.style.cssText = "position:fixed;inset:20%;overflow:auto;background:#fff"; box.innerHTML = '<div style="height:3000px">Long list</div>'; document.body.append(box); return 0; })()`);
  await tab.value({ type: "scroll", tabID: tab.tabID, deltaY: 300 });
  expect(await tab.page("[box.scrollTop, scrollY].join()")).toBe("300,0");
  await tab.value({ type: "scroll", tabID: tab.tabID, deltaY: 10_000 });
  await tab.value({ type: "scroll", tabID: tab.tabID, deltaY: 300 });
  expect(await tab.page("scrollY")).toBe(300);
  // A page that handles the wheel itself (a map, say) keeps it.
  await tab.page(`(() => { box.addEventListener("wheel", (event) => { event.preventDefault(); window.zoomed = event.deltaY; }); return 0; })()`);
  await tab.value({ type: "scroll", tabID: tab.tabID, deltaY: 120 });
  expect(await tab.page("[zoomed, scrollY].join()")).toBe("120,300");
});

test("a snapshot says each text once and gives every control a ref", async ({ tab }) => {
  const { content } = await snapshot(tab);
  expect(content).not.toMatch(/InlineTextBox|LineBreak|ListMarker| $/m);
  expect(content).not.toMatch(/@e\d+ \[(StaticText|separator|RootWebArea|paragraph|list)\]/);
  const times = (text: string) => content.split(text).length - 1;
  for (const text of ["Skip to main content", "Topic number 7", "Which lanterns lasted?", comment(3), "Upvote comment 3"]) expect(times(JSON.stringify(text)), text).toBe(1);
  for (const name of ["Log in", "Search", "Post reply", "Plain editor", "Shadow editor", "member_3", "Upvote comment 3"]) ref({ content }, name);
  // An editor without a name is still one to fill.
  expect(content).toMatch(/@e\d+ \[generic\] ""/);
});

test("fill replaces the text of every kind of field, and says when an editor takes none", async ({ tab }) => {
  const page = await snapshot(tab);
  const text = "Wax matters most";
  const editors = {
    Search: "document.querySelector('input').value",
    "Plain editor": "plain.innerText",
    "Shadow editor": "document.querySelector('x-editor').shadowRoot.getElementById('inner').innerText",
    "Opening editor": "document.getElementById('opened')?.innerText",
  };
  for (const [name, read] of Object.entries(editors)) {
    await timed(tab, `fill ${name}`, { type: "fill", ref: ref(page, name), text });
    expect(await tab.page(read), name).toBe(text);
  }
  const locked = await tab.tool({ type: "fill", tabID: tab.tabID, ref: ref(page, "Locked editor"), text });
  expect(locked.outcome).toMatchObject({ type: "failure", message: expect.stringMatching(/^browser_fill failed\. The editor did not take the text/) });
});

test("a failed wait names its tool once", async ({ tab }) => {
  const { outcome } = await tab.tool({ type: "wait", tabID: tab.tabID, condition: "text", text: "Never shown", timeoutMs: 300 });
  expect(outcome).toMatchObject({ type: "failure", message: expect.stringMatching(/^browser_wait failed\. Condition "text" was not met/) });
  expect((outcome as { message: string }).message).not.toMatch(/browser\.|wait failed.*wait failed/);
});
