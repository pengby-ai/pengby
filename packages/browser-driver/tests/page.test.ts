import test, { mock } from "node:test";
import assert from "node:assert/strict";
import { createPage, lastRef } from "../src/page";
import { Browser } from "../src/rpc";
import { BrowserCodeError, browserFailure } from "../src/errors";
import type { PageExtension } from "../src/types";
import { fakeCdp, fakeSurface, frameTree, memoryFiles, pathInput, tabID } from "./fake";

const signal = () => new AbortController().signal;
const ax = {
  nodes: [
    { nodeId: "1", ignored: false, role: { type: "role", value: "RootWebArea" }, name: { type: "computedString", value: "Shop" }, childIds: ["2", "3", "4"], backendDOMNodeId: 1 },
    { nodeId: "2", ignored: false, role: { type: "role", value: "button" }, name: { type: "computedString", value: "Buy now" }, backendDOMNodeId: 10 },
    { nodeId: "3", ignored: false, role: { type: "role", value: "textbox" }, name: { type: "computedString", value: "Name" }, value: { type: "string", value: "Ada" }, backendDOMNodeId: 11 },
    { nodeId: "4", ignored: false, role: { type: "role", value: "textbox" }, name: { type: "computedString", value: "Password" }, value: { type: "string", value: "secret" }, backendDOMNodeId: 12 },
  ],
};

function page(options: { surface?: Parameters<typeof fakeSurface>[0]; tree?: ReturnType<typeof frameTree>; extension?: PageExtension<Browser.File>; refSeed?: number } = {}) {
  const tree = options.tree ?? frameTree("https://shop.test/cart", "https://shop.test");
  const cdp = fakeCdp({
    "Page.getFrameTree": () => tree,
    "Accessibility.getFullAXTree": () => ax,
    "DOM.describeNode": ({ backendNodeId }) => ({ node: { attributes: backendNodeId === 12 ? ["type", "password"] : ["type", "text"] } }),
    "DOM.resolveNode": ({ backendNodeId }) => ({ object: { objectId: `node-${backendNodeId}` } }),
    "Runtime.callFunctionOn": ({ functionDeclaration }) => ({
      result: {
        value: String(functionDeclaration).includes("getBoundingClientRect")
          ? { x: 10, y: 20, width: 100, height: 40 }
          : String(functionDeclaration).includes("this.readOnly")
            ? "text"
            : undefined,
      },
    }),
    "Runtime.evaluate": () => ({ result: { value: { text: "Thanks", truncated: false } } }),
    "Page.getLayoutMetrics": () => ({ cssVisualViewport: { pageX: 0, pageY: 0, clientWidth: 800, clientHeight: 600 }, cssContentSize: { x: 0, y: 0, width: 800, height: 2000 } }),
    "Page.captureScreenshot": () => ({ data: "AQID" }),
  });
  const surface = fakeSurface(options.surface);
  surface.setURL(tree.frameTree.frame.url);
  const files = memoryFiles();
  const input = pathInput();
  const published: number[] = [];
  const created = createPage<Browser.File>(surface, cdp, {
    id: tabID,
    publish: () => published.push(created.state().generation),
    files,
    input,
    refSeed: options.refSeed,
    extension: options.extension,
  });
  return { page: created, cdp, surface, files, input, published };
}

test("ready enables the DevTools domains in Desktop's order, after the host's first load", async () => {
  const cdp = fakeCdp();
  const order: string[] = [];
  const created = createPage(fakeSurface(), cdp, {
    id: tabID,
    publish() {},
    files: memoryFiles(),
    input: pathInput(),
    start: async () => void order.push("start:" + cdp.methods().length),
  });
  await created.ready;
  assert.deepEqual(order, ["start:0"]);
  assert.deepEqual(cdp.methods(), [
    "Runtime.enable",
    "Page.enable",
    "DOM.enable",
    "Target.setAutoAttach",
    "Log.enable",
    "Network.enable",
  ]);
});

test("a navigation the browser reports while the first load starts moves the generation", async () => {
  const cdp = fakeCdp();
  const order: string[] = [];
  const created = createPage(fakeSurface(), cdp, {
    id: tabID,
    publish() {},
    generation: 4,
    files: memoryFiles(),
    input: pathInput(),
    start: async (page) => {
      // Electron emits did-start-navigation inside loadURL, before createPage returns.
      page.navigationStarted();
      order.push("start:" + page.state().generation);
    },
  });
  assert.equal(created.state().generation, 5);
  await created.ready;
  assert.deepEqual(order, ["start:5"]);
});

test("snapshots mint process-wide refs from the seed, and a navigation expires them", async () => {
  const { page: tab, published } = page({ refSeed: lastRef() + 1_000 });
  await tab.ready;
  const seed = lastRef();
  const snapshot = await tab.execute({ action: { type: "snapshot", tabID }, files: [] }, signal());
  const content = (snapshot.value as { content: string }).content;
  assert.match(content, new RegExp(`@e${seed + 1} \\[button\\] "Buy now"`));
  assert.match(content, /\[textbox\] "Name" value="Ada"/);
  assert.match(content, /\[textbox\] "Password" value="\[redacted\]"/);
  assert.equal(lastRef(), seed + 3);
  // A second page continues the same counter.
  const other = page();
  await other.page.ready;
  const next = await other.page.execute({ action: { type: "snapshot", tabID }, files: [] }, signal());
  assert.match((next.value as { content: string }).content, new RegExp(`@e${seed + 4} `));
  tab.navigationStarted();
  assert.deepEqual(published, [1]);
  await assert.rejects(
    tab.execute({ action: { type: "hover", tabID, ref: Browser.Ref.make(`e${seed + 1}`) }, files: [] }, signal()),
    /Element ref is stale/,
  );
  await assert.rejects(
    tab.execute({ action: { type: "frames", tabID }, files: [], generation: 0 }, signal()),
    /The document changed before this operation ran/,
  );
});

test("Desktop targets list document URLs, and captures every frame document", async () => {
  const { page: tab, cdp } = page({
    tree: frameTree("https://shop.test/cart", "https://shop.test", [
      { id: "ad", url: "https://ads.test/frame", securityOrigin: "https://ads.test" },
    ]),
  });
  await tab.ready;
  assert.deepEqual(await tab.inspect({ type: "navigate", tabID, url: "example.com/a" }), {
    resources: ["https://example.com/a"],
    key: JSON.stringify([0, 0, []]),
  });
  assert.deepEqual((await tab.inspect({ type: "screenshot", tabID })).resources, [
    "https://ads.test/frame",
    "https://shop.test/cart",
  ]);
  assert.deepEqual(await tab.inspect({ type: "back", tabID }), {
    resources: ["https://back.test/"],
    key: JSON.stringify([0, 0, 2, "https://back.test/"]),
  });
  // A frame navigation changes the key, so a pending approval no longer matches.
  cdp.emit("Page.frameNavigated", { frame: { id: "ad", parentId: "main", url: "https://ads.test/next", securityOrigin: "https://ads.test" } });
  assert.equal((await tab.inspect({ type: "evaluate", tabID, script: "1" })).key, JSON.stringify([0, 1, []]));
});

test("Chrome targets list security origins, the www twin, and the top document for captures", async () => {
  const { page: tab, files } = page({
    surface: { resourceOrigins: "securityOrigin", gateTopDocumentOnly: true, wwwTwin: true },
    tree: frameTree("https://shop.test/cart", "https://shop.test", [
      { id: "blank", url: "about:blank", securityOrigin: "https://shop.test" },
      { id: "sandbox", url: "https://evil.test/x", securityOrigin: "null" },
    ]),
  });
  await tab.ready;
  assert.deepEqual((await tab.inspect({ type: "navigate", tabID, url: "https://example.com/a?b" })).resources, [
    "https://example.com",
    "https://www.example.com",
  ]);
  assert.deepEqual((await tab.inspect({ type: "navigate", tabID, url: "about:blank" })).resources, ["about:blank"]);
  assert.deepEqual((await tab.inspect({ type: "screenshot", tabID })).resources, ["https://shop.test"]);
  assert.deepEqual((await tab.inspect({ type: "evaluate", tabID, script: "1", frameID: "blank" })).resources, ["https://shop.test"]);
  assert.deepEqual((await tab.inspect({ type: "evaluate", tabID, script: "1", frameID: "sandbox" })).resources, ["https://evil.test"]);
  assert.deepEqual((await tab.inspect({ type: "console", tabID })).resources, ["https://shop.test"]);
  const shot = await tab.execute(
    { action: { type: "screenshot", tabID }, files: [], target: { resources: ["https://shop.test"], key: JSON.stringify([0, 0, []]) } },
    signal(),
  );
  assert.deepEqual([...shot.files[0].data], [1, 2, 3]);
  assert.deepEqual(files.get(shot.files[0].id).resources, ["https://shop.test"]);
});

test("a tool the browser lacks fails as unsupported before it is inspected", async () => {
  const { page: tab, cdp } = page({ surface: { supports: (method) => method !== "evaluate" } });
  await tab.ready;
  const before = cdp.sent.length;
  const error = await tab
    .execute({ action: { type: "evaluate", tabID, script: "1" }, files: [], inspect: true }, signal())
    .catch((error: unknown) => error);
  assert.ok(error instanceof BrowserCodeError);
  assert.equal(cdp.sent.length, before);
  assert.deepEqual(browserFailure({ type: "evaluate", tabID, script: "1" }, error), {
    type: "failure",
    code: "unsupported",
    message: "This browser tool is not available in this browser.",
  });
});

test("fill selects a field's text with the host's chord or an editing command", async () => {
  for (const [selectAll, expected] of [
    [{ keys: "Meta+A" }, { type: "keyDown", key: "A", windowsVirtualKeyCode: 65, modifiers: 4 }],
    [{ commands: ["selectAll"] }, { type: "rawKeyDown", key: "a", code: "KeyA", windowsVirtualKeyCode: 65, commands: ["selectAll"] }],
  ] as const) {
    const { page: tab, cdp, surface } = page({ surface: { selectAll, repaint: async () => void surface.calls.push("repaint") } });
    await tab.ready;
    const snapshot = await tab.execute({ action: { type: "snapshot", tabID }, files: [] }, signal());
    const ref = /@(e\d+) \[textbox\] "Name"/.exec((snapshot.value as { content: string }).content)![1];
    await tab.execute({ action: { type: "fill", tabID, ref: Browser.Ref.make(ref), text: "Grace" }, files: [] }, signal());
    const keys = cdp.sent.filter((entry) => entry.method === "Input.dispatchKeyEvent").map((entry) => entry.params);
    assert.deepEqual(keys[0], expected);
    assert.equal(keys[2].key, "Backspace");
    // macOS gives the chord to the app in front only, so the field selects its text before it.
    const at = (found: (entry: (typeof cdp.sent)[number]) => boolean) => cdp.sent.findIndex(found);
    const selected = at((entry) => String(entry.params.functionDeclaration).includes("this.select()"));
    assert.ok(selected > at((entry) => entry.method === "DOM.focus"));
    assert.ok(selected < at((entry) => entry.method === "Input.dispatchKeyEvent"));
    assert.deepEqual(cdp.sent.filter((entry) => entry.method === "Input.insertText"), [
      { method: "Input.insertText", params: { text: "Grace" }, sessionID: undefined },
    ]);
    assert.ok(surface.calls.includes("repaint"));
  }
});

test("uploads go to the element as the paths the host staged", async () => {
  const { page: tab, cdp, input } = page();
  await tab.ready;
  const snapshot = await tab.execute({ action: { type: "snapshot", tabID }, files: [] }, signal());
  const ref = Browser.Ref.make(/@(e\d+) \[button\]/.exec((snapshot.value as { content: string }).content)![1]);
  const staged = { id: Browser.FileID.make("file_00000000-0000-4000-8000-000000000009"), name: "cv.pdf", mime: "application/pdf", bytes: 4, path: "/uploads/1/cv.pdf" };
  await tab.execute({ action: { type: "files.upload", tabID, ref, paths: ["cv.pdf"] }, files: [staged] }, signal());
  assert.deepEqual(input.staged, [{ files: [staged], sources: ["https://shop.test/cart"] }]);
  assert.deepEqual(cdp.sent.at(-1), { method: "DOM.setFileInputFiles", params: { files: ["/uploads/1/cv.pdf"], backendNodeId: 10 }, sessionID: undefined });
  await assert.rejects(
    tab.execute({ action: { type: "files.drop", tabID, ref, paths: ["cv.pdf"] }, files: [] }, signal()),
    /Upload command has no file bytes/,
  );
});

test("a dialog that opens during a click returns the click as dispatched", async () => {
  const { page: tab, cdp } = page();
  await tab.ready;
  const snapshot = await tab.execute({ action: { type: "snapshot", tabID }, files: [] }, signal());
  const ref = Browser.Ref.make(/@(e\d+) \[button\]/.exec((snapshot.value as { content: string }).content)![1]);
  cdp.handlers["Input.dispatchMouseEvent"] = (params) => {
    if (params.type === "mousePressed")
      cdp.emit("Page.javascriptDialogOpening", { url: "https://shop.test/cart", message: "Sure?", type: "confirm", hasBrowserHandler: false });
    return {};
  };
  const result = await tab.execute({ action: { type: "click", tabID, ref }, files: [] }, signal());
  assert.deepEqual((result.value as { dialog: unknown }).dialog, { type: "confirm", message: "Sure?", defaultValue: "" });
  await assert.rejects(
    tab.execute({ action: { type: "frames", tabID }, files: [] }, signal()),
    /A JavaScript dialog is open/,
  );
  assert.deepEqual(await tab.inspect({ type: "dialog", tabID, action: "get" }), {
    resources: ["https://shop.test/cart"],
    key: "0:1:true",
  });
});

/** A page with a clickable button, and the chooser holds it has sent so far. */
async function chooserPage() {
  const made = page();
  await made.page.ready;
  const snapshot = await made.page.execute({ action: { type: "snapshot", tabID }, files: [] }, signal());
  const ref = Browser.Ref.make(/@(e\d+) \[button\]/.exec((snapshot.value as { content: string }).content)![1]);
  const holds = () =>
    made.cdp.sent
      .filter((entry) => entry.method === "Page.setInterceptFileChooserDialog")
      .map((entry) => ({ ...entry.params, ...(entry.sessionID ? { sessionID: entry.sessionID } : {}) }));
  const click = () => made.page.execute({ action: { type: "click", tabID, ref }, files: [] }, signal());
  const opened = () => made.cdp.emit("Page.fileChooserOpened", { frameId: "main", mode: "selectSingle", backendNodeId: 10 });
  return { ...made, ref, holds, click, opened };
}
const held = { enabled: true, cancel: true };
const note = (result: { value: unknown }) => (result.value as { fileChooser?: string }).fileChooser;

test("a file chooser the page opens during an action is held back, and the action says how to upload instead", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const { page: tab, cdp, holds, click, opened } = await chooserPage();
    // Reading the page acts on nothing: the person's choosers are left alone.
    assert.deepEqual(holds(), []);
    cdp.handlers["Input.dispatchMouseEvent"] = (params) => {
      if (params.type === "mouseReleased") {
        // The page's click handler asked for a chooser while choosers were held.
        assert.deepEqual(holds(), [held]);
        opened();
      }
      return {};
    };
    const result = await click();
    assert.match(note(result) ?? "", /^The page opened a file chooser, which Pengby kept from appearing.*browser_files_upload/);
    assert.equal((result.value as { dispatched: boolean }).dispatched, true);
    // A click that opens nothing says nothing, and holding continues across it without asking twice.
    cdp.handlers["Input.dispatchMouseEvent"] = () => ({});
    assert.equal(note(await click()), undefined);
    assert.deepEqual(holds(), [held]);
    // Chromium lets a page open a chooser for seconds after a click: the hold lasts as long.
    mock.timers.tick(4_000);
    assert.deepEqual(holds(), [held]);
    mock.timers.tick(1_000);
    assert.deepEqual(holds(), [held, { enabled: false }]);
    tab.dispose();
  } finally {
    mock.timers.reset();
  }
});

test("a chooser the page opens shortly after an action is held too, and the next result says so once", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const { page: tab, holds, click, opened } = await chooserPage();
    assert.equal(note(await click()), undefined);
    // An upload widget that first awaited a request opens its chooser 2 s later.
    mock.timers.tick(2_000);
    opened();
    assert.deepEqual(holds(), [held]);
    const next = await tab.execute({ action: { type: "frames", tabID }, files: [] }, signal());
    assert.match(note(next) ?? "", /^Shortly after your last action, the page opened a file chooser.*browser_files_upload/);
    const after = await tab.execute({ action: { type: "frames", tabID }, files: [] }, signal());
    assert.equal(note(after), undefined);
    tab.dispose();
  } finally {
    mock.timers.reset();
  }
});

test("the person acting in the page ends the hold at once, but input during an agent's action does not", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const { page: tab, cdp, holds, click } = await chooserPage();
    cdp.handlers["Input.dispatchMouseEvent"] = () => {
      // The agent's own click reaches the host as input too.
      tab.personActed();
      return {};
    };
    await click();
    assert.deepEqual(holds(), [held]);
    tab.personActed();
    assert.deepEqual(holds(), [held, { enabled: false }]);
    // The timer that would have ended it changes nothing later.
    mock.timers.tick(5_000);
    assert.deepEqual(holds(), [held, { enabled: false }]);
    tab.dispose();
  } finally {
    mock.timers.reset();
  }
});

test("a frame that attaches while choosers are held is held too", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const { page: tab, cdp, holds, click } = await chooserPage();
    const frame = (sessionId: string, targetId: string) =>
      cdp.emit("Target.attachedToTarget", { sessionId, targetInfo: { targetId, type: "iframe", title: "", url: "https://pay.test/", attached: true, canAccessOpener: false }, waitingForDebugger: false });
    frame("before", "frame-before");
    await click();
    frame("during", "frame-during");
    await Promise.resolve();
    assert.deepEqual(holds(), [held, { ...held, sessionID: "before" }, { ...held, sessionID: "during" }]);
    mock.timers.tick(5_000);
    assert.deepEqual(holds().slice(3), [{ enabled: false }, { enabled: false, sessionID: "before" }, { enabled: false, sessionID: "during" }]);
    // A frame that attaches after the hold ended is left alone.
    frame("after", "frame-after");
    await Promise.resolve();
    assert.equal(holds().length, 6);
    tab.dispose();
  } finally {
    mock.timers.reset();
  }
});

test("the host runs its own tools and their permission targets", async () => {
  const extension: PageExtension<Browser.File> = {
    methods: new Set<Browser.Method>(["cpu.start", "cpu.stop"]),
    inspect: (action) => (action.type === "cpu.stop" ? { resources: ["https://profiled.test/"], key: "cpu" } : undefined),
    async execute(action, context) {
      const id = await store.save("profile.cpuprofile", "application/json", new Uint8Array([123, 125]), context.sources);
      return context.result({ tab: context.state(), started: action.type }, [await context.transfer(id)]);
    },
  };
  const { page: tab, files: store } = page({ extension });
  await tab.ready;
  assert.deepEqual(await tab.inspect({ type: "cpu.stop", tabID }), { resources: ["https://profiled.test/"], key: "cpu" });
  // Without its own rule, a host tool keeps the driver's: cpu.start is a capture.
  assert.deepEqual((await tab.inspect({ type: "cpu.start", tabID })).resources, ["https://shop.test/cart"]);
  const result = await tab.execute({ action: { type: "cpu.start", tabID }, files: [] }, signal());
  assert.equal((result.value as { started: string }).started, "cpu.start");
  assert.equal(result.files[0].name, "profile.cpuprofile");
  // A tool neither the driver nor the host runs is a routing mismatch.
  await assert.rejects(
    tab.execute({ action: { type: "heap.snapshot", tabID }, files: [] }, signal()),
    /routed to a page instead of the tab manager/,
  );
});

test("a disposed page refuses commands and stops listening", async () => {
  const { page: tab, cdp, published } = page();
  await tab.ready;
  tab.dispose();
  cdp.emit("Page.javascriptDialogOpening", { url: "https://shop.test/", message: "x", type: "alert", hasBrowserHandler: false });
  assert.deepEqual(published, []);
  await assert.rejects(
    tab.execute({ action: { type: "frames", tabID }, files: [] }, signal()),
    /Browser tab was closed/,
  );
});

test("a wait for text looks again when a navigation replaces the document it was reading", async () => {
  const { page: tab, cdp } = page();
  await tab.ready;
  let reads = 0;
  cdp.handlers["Runtime.evaluate"] = () => {
    reads += 1;
    if (reads === 1) throw new Error("Execution context was destroyed.");
    return { result: { value: true } };
  };
  await tab.execute({ action: { type: "wait", tabID, condition: "text", text: "Thanks", timeoutMs: 2_000 }, files: [] }, signal());
  assert.equal(reads, 2);
  // Any other failure still ends the wait.
  cdp.handlers["Runtime.evaluate"] = () => {
    throw new Error("Object reference chain is too long");
  };
  await assert.rejects(
    tab.execute({ action: { type: "wait", tabID, condition: "text", text: "Thanks", timeoutMs: 2_000 }, files: [] }, signal()),
    /^Error: Condition "text" was not met \(timeoutMs: 2000\)/,
  );
});

test("a wait on a tab that closes fails at once", async () => {
  const { page: tab, cdp } = page();
  await tab.ready;
  // DevTools words a closed tab as it does a navigation.
  cdp.handlers["Runtime.evaluate"] = () => {
    tab.dispose();
    throw new Error("Inspected target navigated or closed");
  };
  const started = Date.now();
  await assert.rejects(
    tab.execute({ action: { type: "wait", tabID, condition: "text", text: "Thanks", timeoutMs: 5_000 }, files: [] }, signal()),
    /^Error: Browser tab was closed\./,
  );
  assert.ok(Date.now() - started < 2_000, `${Date.now() - started} ms`);
});

type AX = { nodeId: string; ignored: boolean; role: { type: string; value: string }; name: { type: string; value: string }; properties: { name: string; value: { type: string; value: unknown } }[]; childIds: string[]; backendDOMNodeId: number };
/** An accessibility tree from nested [role, name, children, properties]; a text gets the line box Chromium gives it. */
type Outline = [role: string, name?: string, children?: Outline[], properties?: Record<string, unknown>];
function tree(root: Outline) {
  const nodes: AX[] = [];
  const add = ([role, name = "", children = [], properties = {}]: Outline): string => {
    const node: AX = { nodeId: String(nodes.length + 1), ignored: false, role: { type: "role", value: role }, name: { type: "computedString", value: name }, properties: Object.entries(properties).map(([key, value]) => ({ name: key, value: { type: "boolean", value } })), childIds: [], backendDOMNodeId: nodes.length + 100 };
    nodes.push(node);
    node.childIds = (role === "StaticText" ? [["InlineTextBox", name] as Outline] : children).map(add);
    return node.nodeId;
  };
  add(root);
  return { nodes };
}
const text = (value: string): Outline => ["StaticText", value];
type Tab = ReturnType<typeof page>;
const read = async (made: Tab, action: { type: "snapshot" } | { type: "find"; text: string } = { type: "snapshot" }) =>
  (await made.page.execute({ action: { ...action, tabID }, files: [] }, signal())).value as { content: string; truncated: boolean };
const refOn = (content: string, line: string) => Browser.Ref.make(new RegExp(`@(e\\d+) ${line.replace(/[[\]]/g, "\\$&")}`).exec(content)![1]);
const hover = (made: Tab, ref: Browser.Ref) => made.page.execute({ action: { type: "hover", tabID, ref }, files: [] }, signal());

test("a find keeps the refs of the snapshot before it, and an element keeps one ref until its page navigates", async () => {
  const made = page();
  await made.page.ready;
  const first = (await read(made)).content;
  const buy = refOn(first, '[button] "Buy now"');
  const name = refOn(first, '[textbox] "Name"');
  const minted = lastRef();
  const found = (await read(made, { type: "find", text: "BUY" })).content;
  assert.match(found, new RegExp(`^\\s*@${buy} \\[button\\] "Buy now"$`));
  await hover(made, name);
  // The next snapshot shows the same elements under the same refs, with their current names.
  made.cdp.handlers["Accessibility.getFullAXTree"] = () => ({
    nodes: ax.nodes.map((node) => (node.backendDOMNodeId === 10 ? { ...node, name: { type: "computedString", value: "Bought" } } : node)),
  });
  assert.equal(refOn((await read(made)).content, '[button] "Bought"'), buy);
  assert.equal(lastRef(), minted);
  made.page.navigationStarted();
  await assert.rejects(hover(made, buy), /Element ref is stale/);
  assert.notEqual(refOn((await read(made)).content, '[button] "Bought"'), buy);
});

test("a frame that loads another document expires its own refs and no others", async () => {
  const made = page({ tree: frameTree("https://shop.test/cart", "https://shop.test", [{ id: "ad", url: "https://ads.test/", securityOrigin: "https://ads.test" }]) });
  await made.page.ready;
  const main = refOn((await read(made)).content, '[button] "Buy now"');
  const framed = (await made.page.execute({ action: { type: "snapshot", tabID, frameID: "ad" }, files: [] }, signal())).value as { content: string };
  // The two frames may number their nodes alike: each still has its own ref.
  const inner = refOn(framed.content, '[button] "Buy now"');
  assert.notEqual(inner, main);
  made.cdp.emit("Page.frameNavigated", { frame: { id: "ad", parentId: "main", url: "https://ads.test/next", securityOrigin: "https://ads.test" } });
  await assert.rejects(hover(made, inner), /Element ref is stale/);
  await hover(made, main);
});

test("a page that keeps making elements loses the refs unseen longest first", async () => {
  const made = page();
  await made.page.ready;
  let batch = 0;
  made.cdp.handlers["Accessibility.getFullAXTree"] = () => ({
    nodes: tree(["RootWebArea", "", Array.from({ length: 400 }, (_, index): Outline => ["button", `B${index}`])]).nodes.map((node) => ({ ...node, backendDOMNodeId: node.backendDOMNodeId + batch * 1_000 })),
  });
  const first = refOn((await read(made)).content, '[button] "B0"');
  let last = first;
  for (batch = 1; batch <= 10; batch++) last = refOn((await read(made)).content, '[button] "B0"');
  await assert.rejects(hover(made, first), /Element ref is stale/);
  await hover(made, last);
});

test("snapshots say each text once and give refs only to what can be acted on", async () => {
  const made = page();
  await made.page.ready;
  made.cdp.handlers["Accessibility.getFullAXTree"] = () =>
    tree(["RootWebArea", "Forum", [
      ["link", "Skip to main content", [text("Skip to main content")], { focusable: true }],
      ["banner", "", [text("Rate limit exceeded. Wait 8 minutes.")]],
      ["navigation", "Topics", [["list", "", [["listitem", "", [["ListMarker", "• "], ["link", "Paper  lanterns", [text("Paper"), text(" lanterns")], { focusable: true }]]]]]]],
      ["separator"],
      ["heading", "Which lasted?", [text("Which lasted?")]],
      ["paragraph", "", [text("Wax "), ["LineBreak", "\n"], text("matters")]],
      ["button", "Upvote", [text("▲ 12")], { focusable: true }],
      ["generic", "", [["paragraph", "", [text("Draft")], { editable: "richtext" }]], { focusable: true, editable: "richtext" }],
      ["group", "", [["image", "A lantern"]], { focusable: true }],
      ["region", "Drop zone", [text("Drop here")]],
      ["generic", "", [text("  ")]],
    ], { focusable: true }]);
  const { content, truncated } = await read(made);
  assert.equal(content.replace(/@e\d+/g, "@"), [
    '[RootWebArea] "Forum"',
    '  @ [link] "Skip to main content"',
    '  [banner] ""',
    '    [StaticText] "Rate limit exceeded. Wait 8 minutes."',
    '  @ [navigation] "Topics"',
    '    [list] ""',
    '      @ [listitem] ""',
    '        @ [link] "Paper lanterns"',
    '  [separator] ""',
    '  @ [heading] "Which lasted?"',
    '  [paragraph] ""',
    '    [StaticText] "Wax "',
    '    [StaticText] "matters"',
    '  @ [button] "Upvote"',
    '    [StaticText] "▲ 12"',
    '  @ [generic] ""',
    '  @ [group] ""',
    '    @ [image] "A lantern"',
    '  @ [region] "Drop zone"',
    '    [StaticText] "Drop here"',
  ].join("\n"));
  assert.equal(truncated, false);
  // Finding an unlabelled text answers its line without minting refs for the rest of the page.
  const minted = lastRef();
  assert.equal((await read(made, { type: "find", text: "rate limit" })).content.trim(), '[StaticText] "Rate limit exceeded. Wait 8 minutes."');
  assert.equal(lastRef(), minted);
});

test("a long discussion's snapshot is under half of its full outline and covers as much of the page", async () => {
  const made = page();
  await made.page.ready;
  const comment = (index: number): Outline => ["article", "", [
    ["link", `member_${index}`, [text(`member_${index}`)], { focusable: true }],
    ["paragraph", "", [text(`Comment ${index} says why the lanterns from this booth lasted all evening.`)]],
    ["button", "Reply", [text("Reply")], { focusable: true }],
    ["button", "Share", [text("Share")], { focusable: true }],
  ]];
  const outline = tree(["RootWebArea", "Forum", Array.from({ length: 80 }, (_, index) => comment(index))]);
  made.cdp.handlers["Accessibility.getFullAXTree"] = () => outline;
  const { content, truncated } = await read(made);
  // Every node on its own line with a ref, as far as 500 lines reach.
  const full = outline.nodes.slice(0, 500);
  const whole = full.map((node) => `    @e1000 [${node.role.value}] ${JSON.stringify(node.name.value)} `).join("\n");
  assert.ok(content.length < whole.length / 2, `${content.length} of ${whole.length}`);
  assert.equal(truncated, true);
  for (const node of full.slice(0, 490)) assert.ok(content.includes(JSON.stringify(node.name.value).slice(1, -1)), node.name.value);
});

/** A page whose main frame answers a look with `texts` in turn (the last one stays). */
async function clickable(texts: { url?: string; text: string }[], during?: (made: Tab) => void) {
  const made = page();
  await made.page.ready;
  made.cdp.emit("Runtime.executionContextCreated", { context: { id: 1, origin: "", name: "", uniqueId: "1", auxData: { frameId: "main", isDefault: true } } });
  const ref = refOn((await read(made)).content, '[button] "Buy now"');
  let looks = 0;
  made.cdp.handlers["Runtime.evaluate"] = ({ expression }) => {
    if (!String(expression).includes("innerText")) return { result: { value: false } };
    const answer = texts[Math.min(looks++, texts.length - 1)];
    return { result: { value: { url: "https://shop.test/cart", length: answer.text.length, loading: false, ...answer } } };
  };
  made.cdp.handlers["Input.dispatchMouseEvent"] = ({ type }) => {
    if (type === "mouseReleased") during?.(made);
    return {};
  };
  const before = made.cdp.sent.length;
  const result = await made.page.execute({ action: { type: "click", tabID, ref }, files: [] }, signal());
  return { made, sent: made.cdp.sent.slice(before), value: result.value as { dispatched: boolean; observation: Record<string, unknown> }, looks: () => looks };
}

test("a click measures its target once and reports only what it changed, even a moment later", async () => {
  const { sent, value, looks } = await clickable([{ text: "Menu\nCart" }, { text: "Menu\nCart" }, { text: "Menu\nCart\nSold out" }]);
  assert.equal(sent.filter((entry) => entry.method === "DOM.scrollIntoViewIfNeeded").length, 1);
  assert.deepEqual(sent.filter((entry) => entry.method.startsWith("Input.")).map((entry) => entry.params.type), ["mouseMoved", "mousePressed", "mouseReleased"]);
  assert.equal(value.dispatched, true);
  assert.deepEqual(value.observation, { text: "Sold out", truncated: false, changed: true, added: ["Sold out"] });
  assert.equal(looks(), 3);
  // A shown tab is left as it is.
  assert.ok(!sent.some((entry) => entry.method.startsWith("Emulation.")));
  const quiet = await clickable([{ text: "Menu\nCart" }]);
  assert.deepEqual(quiet.value.observation, { text: "", truncated: false, changed: false });
});

test("a click that loads another document waits for it and gives its start", async () => {
  const { value } = await clickable([{ text: "Cart" }, { url: "https://shop.test/done", text: "Order placed" }], (made) => {
    made.page.navigationStarted();
    setTimeout(() => made.cdp.emit("Runtime.executionContextCreated", { context: { id: 2, origin: "", name: "", uniqueId: "2", auxData: { frameId: "main", isDefault: true } } }), 80);
  });
  assert.deepEqual(value.observation, { text: "Order placed", truncated: false, changed: true, navigated: true });
  // One that never arrives (a download, a slow server) says what to do instead of showing the old page.
  const started = Date.now();
  const away = await clickable([{ text: "Cart" }], (made) => made.page.navigationStarted());
  assert.equal(away.value.observation.text, "");
  assert.match(String(away.value.observation.unavailable), /browser_wait with condition "load"/);
  assert.ok(Date.now() - started < 2_500, `${Date.now() - started} ms`);
});

test("a hidden tab is woken before input reaches it, stays awake between actions, and is let go after", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const made = page();
    await made.page.ready;
    const ref = refOn((await read(made)).content, '[button] "Buy now"');
    let hidden = true;
    const scripts: string[] = [];
    made.cdp.handlers["Emulation.setFocusEmulationEnabled"] = ({ enabled }) => ((hidden = !enabled), {});
    made.cdp.handlers["Runtime.evaluate"] = ({ expression }) => {
      scripts.push(String(expression));
      if (expression === "document.hidden") return { result: { value: hidden } };
      return { result: { value: String(expression).includes("WheelEvent") ? "scrolled" : 0 } };
    };
    const from = made.cdp.sent.length;
    const emulation = () => made.cdp.sent.filter((entry) => entry.method === "Emulation.setFocusEmulationEnabled").map((entry) => entry.params.enabled);
    // Reading a hidden tab leaves it hidden.
    await read(made);
    assert.deepEqual(emulation(), []);
    await hover(made, ref);
    const order = made.cdp.sent.slice(from).map((entry) => entry.method);
    assert.ok(order.indexOf("Emulation.setFocusEmulationEnabled") < order.indexOf("Input.dispatchMouseEvent"));
    assert.ok(scripts.some((script) => script.includes("requestAnimationFrame")), "waits for the first frame");
    // A background tab is scrolled by script: no wheel that waits for a frame.
    await made.page.execute({ action: { type: "scroll", tabID, deltaY: 600 }, files: [] }, signal());
    assert.ok(!made.cdp.sent.some((entry) => entry.params.type === "mouseWheel"));
    assert.ok(scripts.at(-1)!.includes("dy = 600"));
    assert.deepEqual(emulation(), [true]);
    mock.timers.tick(5_000);
    assert.deepEqual(emulation(), [true, false]);
    made.page.dispose();
  } finally {
    mock.timers.reset();
  }
});

test("a wheel the page never answers becomes a scroll by script, and one that a busy page answers late does not", async () => {
  const made = page();
  await made.page.ready;
  const scripts: string[] = [];
  let wheel: () => Promise<unknown> = () => new Promise(() => {});
  made.cdp.handlers["Input.dispatchMouseEvent"] = () => wheel();
  made.cdp.handlers["Runtime.evaluate"] = ({ expression }) => {
    scripts.push(String(expression));
    return { result: { value: expression === "document.hidden" ? false : String(expression).includes("WheelEvent") ? "scrolled" : 0 } };
  };
  const scroll = () => made.page.execute({ action: { type: "scroll", tabID, deltaY: 600 }, files: [] }, signal());
  const started = Date.now();
  await scroll();
  assert.ok(Date.now() - started < 2_000, `${Date.now() - started} ms`);
  assert.equal(scripts.filter((script) => script.includes("WheelEvent")).length, 1);
  scripts.length = 0;
  // Busy for longer than a wheel is waited for: it answers the wheel, then the question after it.
  let answer!: (value: unknown) => void;
  wheel = () => new Promise((resolve) => (answer = resolve));
  const evaluate = made.cdp.handlers["Runtime.evaluate"];
  made.cdp.handlers["Runtime.evaluate"] = async (params) => {
    if (params.expression === "0") answer({});
    return evaluate(params);
  };
  await scroll();
  assert.ok(!scripts.some((script) => script.includes("WheelEvent")), "scrolled twice");
});

/** Fills the "Name" field of a page whose field behaves as `editor` says, and lists what was sent. */
async function filled(kind: string, editor: { focused?: boolean; read(sent: string[]): { own: string | null; active: string | null } }, value = "Wax matters") {
  const made = page();
  await made.page.ready;
  const ref = refOn((await read(made)).content, '[textbox] "Name"');
  const from = made.cdp.sent.length;
  const sent = () => made.cdp.sent.slice(from).filter((entry) => entry.method.startsWith("Input.") || entry.method === "DOM.focus").map((entry) => (entry.params.type as string | undefined) ?? entry.method);
  made.cdp.handlers["Runtime.callFunctionOn"] = ({ functionDeclaration }) => {
    const source = String(functionDeclaration);
    if (source.includes("getBoundingClientRect")) return { result: { value: { x: 10, y: 20, width: 100, height: 40 } } };
    if (source.includes("this.readOnly")) return { result: { value: kind } };
    if (source.includes("setBaseAndExtent")) return { result: { value: editor.focused ?? true } };
    return { result: { value: source.includes("own:") ? editor.read(sent()) : undefined } };
  };
  const error = await made.page.execute({ action: { type: "fill", tabID, ref, text: value }, files: [] }, signal()).then(() => undefined, (error: Error) => error);
  return { error, sent: sent() };
}
const typed = ["keyDown", "keyUp", "keyDown", "keyUp", "Input.insertText"];

test("a fill checks that the field took the text", async () => {
  const took = (text: string) => ({ read: (sent: string[]) => ({ own: sent.includes("Input.insertText") ? text : "Old", active: null }) });
  for (const [kind, text] of [["text", "Wax matters"], ["rich", "Wax matters\n"], ["rich", "Wax\u00a0matters\u200b"], ["text", "(Wax) mat"]])
    assert.deepEqual(await filled(kind, took(text)), { error: undefined, sent: ["DOM.focus", ...typed] }, `${kind} ${text}`);
  // Never read back, so never in a message either.
  assert.equal((await filled("text", { read: () => ({ own: null, active: null }) }, "hunter2")).error, undefined);
  const refused = (await filled("text", took(""))).error;
  assert.match(refused!.message, /field is empty or unchanged after typing/);
  assert.doesNotMatch(refused!.message, /Wax/);
  // The old text still there proves nothing, though the new one is part of it.
  assert.match((await filled("text", { read: () => ({ own: "Wax matters most", active: null }) })).error!.message, /unchanged/);
  // Clearing a field leaves nothing to look for.
  assert.equal((await filled("rich", { read: () => ({ own: "", active: null }) }, "")).error, undefined);
});

test("an editor that ignores the text when focused is pressed and filled again, and a fill that still fails says so", async () => {
  const pressed = (sent: string[]) => sent.includes("mouseReleased");
  const press = ["mouseMoved", "mousePressed", "mouseReleased"];
  // It opens on the press, with the real field in another element.
  const opens = await filled("rich", { read: (sent) => ({ own: "", active: pressed(sent) && sent.at(-1) === "Input.insertText" ? "Wax matters" : "" }) });
  assert.deepEqual(opens, { error: undefined, sent: ["DOM.focus", ...typed, ...press, ...typed] });
  // Not focusable from outside: nothing is typed until the press.
  const shy = await filled("rich", { focused: false, read: (sent) => ({ own: pressed(sent) && sent.at(-1) === "Input.insertText" ? "Wax matters" : "", active: "" }) });
  assert.deepEqual(shy, { error: undefined, sent: ["DOM.focus", ...press, ...typed] });
  const locked = await filled("rich", { read: () => ({ own: "", active: "" }) });
  assert.match(locked.error!.message, /editor did not take the text.*browser_snapshot/);
  // The press opened no field: typing would reach the page's own shortcuts.
  const elsewhere = await filled("rich", { read: () => ({ own: "", active: null }) });
  assert.match(elsewhere.error!.message, /editor did not take the text/);
  assert.deepEqual(elsewhere.sent, ["DOM.focus", ...typed, ...press]);
});
