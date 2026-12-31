import { BrowserWindow, ipcMain, Menu, nativeImage, nativeTheme, screen, Tray } from "electron";
import { pathToFileURL } from "node:url";
import { z } from "zod";
import type { ChatPlace, TrayEvent, TrayView } from "../activity";
import { panelBounds, panelRoom, trayTitle } from "../tray-panel";
import { failureMessage } from "../renderer/error-text";
import { trayIcons } from "./tray-icons";

/** The keyboard can leave the panel for an instant while another part of it
 * takes it; only one that stays without it is put away. */
const BLUR_GRACE = 80;
/** A press on the icon takes the keyboard from the open panel first, which
 * puts it away; the click that follows must not bring it straight back. */
const REOPEN_GRACE = 250;

const place = z.object({ connection: z.string().min(1).max(4096), thread: z.string().max(200) }).strict();
const requests = z.discriminatedUnion("action", [
  z.object({ action: z.literal("loaded") }),
  z.object({ action: z.literal("resize"), value: z.number().finite().min(0).max(10_000) }),
  z.object({
    action: z.literal("answer"),
    value: z
      .object({ connection: z.string().min(1).max(4096), id: z.string().min(1).max(400), allow: z.boolean() })
      .strict(),
  }),
  z.object({ action: z.literal("open"), value: place }),
  z.object({ action: z.literal("openMain") }),
  z.object({ action: z.literal("dismiss") }),
]);

/**
 * Pengby in the menu bar (the system tray on Windows and Linux): an icon
 * that says how many requests wait and whether anything works, and a panel
 * under it that answers them without bringing the app forward. The panel is
 * a window of its own whose page can do that and nothing more; it is made
 * the first time it opens. Off, there is neither.
 */
export function createTray(options: {
  files: () => { page: string; preload: string };
  devServer?: string;
  view: () => Omit<TrayView, "room">;
  scale: () => number;
  background: () => string;
  t: (key: string) => string;
  answer: (connection: string, id: string, allow: boolean) => Promise<void>;
  open: (place: ChatPlace) => void;
  openMain: () => void;
  quit: () => void;
  quitting: () => boolean;
  /** An end-to-end test: nothing goes in the person's menu bar or on their
   * screen, and the panel opens through `toggle`. */
  offscreen?: boolean;
}) {
  let tray: Tray | undefined;
  let win: BrowserWindow | undefined;
  let loaded: Promise<void> = Promise.resolve();
  let pageLoaded = () => {};
  let on = false;
  let open = false;
  let closedAt = 0;
  let height = 160;
  let shown = "";
  let blurred: ReturnType<typeof setTimeout> | undefined;

  const address = () =>
    options.devServer ? new URL("/tray.html", options.devServer).href : pathToFileURL(options.files().page).href;
  const area = () => {
    const icon = tray?.getBounds();
    const pointer = screen.getCursorScreenPoint();
    const at = icon && icon.width ? { x: icon.x, y: icon.y } : pointer;
    return { icon: icon ?? { x: 0, y: 0, width: 0, height: 0 }, pointer, room: screen.getDisplayNearestPoint(at).workArea };
  };
  const view = (): TrayView => ({ ...options.view(), room: Math.floor(panelRoom(area().room) / options.scale()) });
  const send = (event: TrayEvent) => {
    if (win && !win.isDestroyed()) win.webContents.send("haarness:tray-event", event);
  };

  function image(busy: boolean) {
    if (process.platform === "darwin") {
      const icon = nativeImage.createFromBuffer(Buffer.from(busy ? trayIcons.templateBusy : trayIcons.template, "base64"), { scaleFactor: 1 });
      icon.addRepresentation({
        scaleFactor: 2,
        buffer: Buffer.from(busy ? trayIcons.templateBusy2x : trayIcons.template2x, "base64"),
      });
      icon.setTemplateImage(true);
      return icon;
    }
    const dark = nativeTheme.shouldUseDarkColors;
    return nativeImage.createFromBuffer(
      Buffer.from(busy ? (dark ? trayIcons.darkBusy : trayIcons.lightBusy) : dark ? trayIcons.dark : trayIcons.light, "base64"),
    );
  }
  /** What the icon says, in words. */
  function words() {
    const { waiting, working } = options.view();
    const say = (one: string, many: string, count: number) => options.t(count === 1 ? one : many).replace("{count}", String(count));
    return [
      waiting.length ? say("1 request waits for you", "{count} requests wait for you", waiting.length) : "",
      working.length ? say("1 agent is working", "{count} agents are working", working.length) : "",
    ].filter(Boolean);
  }
  function draw() {
    if (!tray) return;
    const { waiting, working } = options.view();
    const tip = ["Pengby", ...words()].join(" · ");
    const state = JSON.stringify([tip, !!working.length, waiting.length, nativeTheme.shouldUseDarkColors]);
    if (state === shown) return;
    shown = state;
    tray.setImage(image(!!working.length));
    if (process.platform === "darwin") tray.setTitle(trayTitle(waiting.length), { fontType: "monospacedDigit" });
    tray.setToolTip(tip);
    if (process.platform === "linux") tray.setContextMenu(menu());
  }
  const menu = () =>
    Menu.buildFromTemplate([
      { label: options.t("Waiting and working…"), click: () => void toggle(true) },
      { label: options.t("Open Pengby"), click: options.openMain },
      { type: "separator" },
      { label: options.t("Quit Pengby"), click: options.quit },
    ]);

  function make() {
    if (win && !win.isDestroyed()) return win;
    const clear = process.platform !== "linux";
    const made = new BrowserWindow({
      show: false,
      width: 360,
      height: 160,
      title: "Pengby",
      frame: false,
      transparent: clear,
      backgroundColor: clear ? "#00000000" : options.background(),
      hasShadow: true,
      resizable: false,
      minimizable: false,
      maximizable: false,
      fullscreenable: false,
      skipTaskbar: true,
      alwaysOnTop: true,
      ...(process.platform === "darwin" ? { type: "panel" } : {}),
      webPreferences: {
        preload: options.files().preload,
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        spellcheck: false,
        backgroundThrottling: false,
      },
    });
    win = made;
    made.setAlwaysOnTop(true, "pop-up-menu");
    if (process.platform !== "win32")
      made.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true, skipTransformProcessType: true });
    made.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    made.webContents.on("will-navigate", (event) => event.preventDefault());
    made.webContents.on("render-process-gone", () => made.destroy());
    made.on("blur", () => {
      clearTimeout(blurred);
      blurred = setTimeout(() => {
        if (open && !made.isDestroyed() && !made.isFocused() && !made.webContents.isDevToolsFocused()) dismiss();
      }, BLUR_GRACE);
    });
    made.on("focus", () => clearTimeout(blurred));
    made.on("close", (event) => {
      if (options.quitting() || !on) return;
      event.preventDefault();
      dismiss();
    });
    made.on("closed", () => {
      clearTimeout(blurred);
      if (win !== made) return;
      win = undefined;
      open = false;
    });
    loaded = new Promise((resolve) => (pageLoaded = resolve));
    const page = options.devServer ? made.loadURL(address()) : made.loadFile(options.files().page);
    page.catch((error) => {
      console.warn("Pengby menu bar panel could not load: " + String(error));
      if (!made.isDestroyed()) made.destroy();
    });
    return made;
  }
  function put() {
    if (!win || win.isDestroyed()) return;
    const { icon, pointer, room } = area();
    win.setBounds(panelBounds(room, icon, pointer, options.scale(), height * options.scale()));
    if (process.platform === "darwin") win.invalidateShadow();
  }

  async function toggle(force?: boolean) {
    if (!on) return;
    if (open && !force) return dismiss();
    if (!force && Date.now() - closedAt < REOPEN_GRACE) return;
    const made = make();
    open = true;
    await loaded;
    if (!open || made.isDestroyed()) return;
    made.webContents.setZoomFactor(options.scale());
    send({ kind: "view", view: view() });
    put();
    if (options.offscreen) return;
    made.show();
    made.focus();
    made.webContents.focus();
  }
  function dismiss() {
    if (!open) return;
    open = false;
    closedAt = Date.now();
    if (win && !win.isDestroyed()) win.hide();
  }

  ipcMain.handle("haarness:tray", async (event, raw: unknown) => {
    if (
      !win ||
      win.isDestroyed() ||
      event.sender !== win.webContents ||
      event.senderFrame !== event.sender.mainFrame ||
      event.senderFrame.url !== address()
    )
      throw new Error("Untrusted desktop request");
    const request = requests.parse(raw);
    if (request.action === "loaded") pageLoaded();
    else if (request.action === "resize") {
      height = request.value;
      if (open) put();
    } else if (request.action === "answer") {
      // Why it could not be given is said on the card, in plain words.
      try {
        await options.answer(request.value.connection, request.value.id, request.value.allow);
      } catch (error) {
        return failureMessage(error);
      }
    } else {
      dismiss();
      if (request.action === "open") options.open(request.value);
      else if (request.action === "openMain") options.openMain();
    }
  });

  return {
    toggle,
    dismiss,
    /** The setting changed, or the app starts. */
    enable(value: boolean) {
      on = value;
      if (value && !tray && !options.offscreen) {
        shown = "";
        tray = new Tray(image(false));
        tray.setIgnoreDoubleClickEvents(true);
        tray.on("click", () => void toggle());
        // Linux shows its menu itself, and most desktops send no click.
        if (process.platform !== "linux") tray.on("right-click", () => tray?.popUpContextMenu(menu()));
      }
      if (!value) {
        tray?.destroy();
        tray = undefined;
        if (win && !win.isDestroyed()) win.destroy();
      }
      draw();
    },
    /** Something it shows changed. */
    refresh() {
      if (!on) return;
      draw();
      if (process.platform === "linux" && win && !win.isDestroyed()) win.setBackgroundColor(options.background());
      if (open) send({ kind: "view", view: view() });
    },
    dispose() {
      on = false;
      tray?.destroy();
      tray = undefined;
      if (win && !win.isDestroyed()) win.destroy();
    },
    /** For end-to-end tests. */
    inspect: () => ({ on, open, window: win && !win.isDestroyed() ? win.id : undefined, words: words() }),
  };
}
