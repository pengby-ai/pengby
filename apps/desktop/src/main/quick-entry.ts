import { app, BrowserWindow, ipcMain, screen } from "electron";
import { pathToFileURL } from "node:url";
import { z } from "zod";
import { readAttachments, type Attachment } from "../attachments";
import type { VoiceEvent } from "../shared";
import {
  QUICK_ENTRY_TEXTS,
  quickEntryBounds,
  quickEntryRoom,
  quickEntryScale,
  type QuickEntryEvent,
  type QuickEntryMessage,
  type QuickEntryView,
} from "../quick-entry";

/** A page that does not answer is shown as it is after this long. */
const READY_WITHIN = 400;
/** The keyboard can leave the window for an instant while another part of it
 * takes it; only a window that stays without it is put away. */
const BLUR_GRACE = 80;

const requests = z.discriminatedUnion("action", [
  z.object({ action: z.literal("loaded") }),
  z.object({ action: z.literal("ready"), value: z.number().finite().min(0).max(10_000) }),
  z.object({ action: z.literal("resize"), value: z.number().finite().min(0).max(10_000) }),
  z.object({ action: z.literal("dismiss") }),
  z.object({ action: z.literal("openMain") }),
  z.object({
    action: z.literal("submit"),
    value: z
      .object({
        id: z.string().uuid(),
        text: z.string().max(2 * 1024 * 1024),
        project: z.string().max(4000),
        attachments: z.unknown().transform(readAttachments).optional(),
        texts: z
          .array(z.object({ name: z.string().max(4096), text: z.string().min(1).max(1024 * 1024) }).strict())
          .max(QUICK_ENTRY_TEXTS)
          .optional(),
      })
      .strict()
      .refine((message) => !!message.text.trim() || !!message.attachments?.length || !!message.texts?.length),
  }),
  z.object({ action: z.literal("attach") }),
  z.object({
    action: z.literal("voice"),
    value: z.object({
      action: z.enum(["start", "stop", "cancel"]),
      id: z.string().uuid(),
      locale: z.string().max(80).optional(),
    }),
  }),
]);

/**
 * Quick Entry's window. It is none of the app's own windows: a panel over
 * whichever app is in front, which keeps its place there while the person
 * writes, with a page and a bridge of its own that can do no more than put
 * together a message and hand it over. It is made once and then only hidden, so it opens at once
 * and an unsent message is still in it.
 */
export function createQuickEntryWindow(options: {
  /** The built page and preload; the page comes from `devServer` in development. */
  files: () => { page: string; preload: string };
  devServer?: string;
  view: () => Omit<QuickEntryView, "room">;
  /** The zoom of the app's windows, which this one shares. */
  zoom: () => number;
  /** A solid colour behind the page where windows cannot be see-through. */
  background: () => string;
  submit: (message: QuickEntryMessage) => void;
  openMain: () => void;
  /** Asks for files in a dialog over the window. */
  attach: (win: BrowserWindow) => Promise<Attachment[]>;
  voice: {
    start: (owner: number, id: string, locale: string, emit: (event: VoiceEvent) => void) => void;
    stop: (owner: number, id?: string, cancel?: boolean) => void;
  };
  quitting: () => boolean;
  /** An end-to-end test on macOS: never put on the person's screen. */
  offscreen?: boolean;
}) {
  let win: BrowserWindow | undefined;
  /** Settles once the page listens. */
  let loaded: Promise<void> = Promise.resolve();
  let pageLoaded = () => {};
  let pageReady: ((height: number) => void) | undefined;
  let height = 0;
  let open = false;
  /** Counts openings and closings, so a slow page cannot undo a later one. */
  let turn = 0;
  let area = { x: 0, y: 0, width: 1, height: 1 };
  /** The app was hidden (⌘H) when this opened; it is again when it closes. */
  let appWasHidden = false;
  let blurred: ReturnType<typeof setTimeout> | undefined;
  /** What holds the window open while a dialog has the keyboard: the file
   * picker, or the system asking whether Pengby may use the microphone. */
  const holds = new Set<string>();

  const address = () =>
    options.devServer
      ? new URL("/quick-entry.html", options.devServer).href
      : pathToFileURL(options.files().page).href;
  const send = (event: QuickEntryEvent) => {
    if (win && !win.isDestroyed()) win.webContents.send("haarness:quick-entry-event", event);
  };

  function make() {
    if (win && !win.isDestroyed()) return win;
    const clear = process.platform !== "linux";
    const made = new BrowserWindow({
      show: false,
      width: 640,
      height: 112,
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
      // A macOS panel takes the keyboard without bringing the rest of the app
      // forward, so closing it leaves the person in the app they were in.
      ...(process.platform === "darwin" ? { type: "panel" } : {}),
      webPreferences: {
        preload: options.files().preload,
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        spellcheck: true,
        // Kept drawn while hidden: it opens as it is, not as it was.
        backgroundThrottling: false,
      },
    });
    win = made;
    made.setAlwaysOnTop(true, "floating");
    // On every space, and over an app in full screen.
    if (process.platform !== "win32")
      made.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true, skipTransformProcessType: true });
    made.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    made.webContents.on("will-navigate", (event) => event.preventDefault());
    // A page that stopped is made again the next time.
    made.webContents.on("render-process-gone", () => made.destroy());
    made.on("blur", () => {
      clearTimeout(blurred);
      blurred = setTimeout(() => {
        if (open && !holds.size && !made.isDestroyed() && !made.isFocused() && !made.webContents.isDevToolsFocused()) dismiss();
      }, BLUR_GRACE);
    });
    made.on("focus", () => clearTimeout(blurred));
    // ⌘W and Alt+F4 put it away, as Escape does.
    made.on("close", (event) => {
      if (options.quitting()) return;
      event.preventDefault();
      dismiss();
    });
    made.on("closed", () => {
      clearTimeout(blurred);
      if (win !== made) return;
      win = undefined;
      open = false;
      turn++;
    });
    loaded = new Promise((resolve) => (pageLoaded = resolve));
    const page = options.devServer ? made.loadURL(address()) : made.loadFile(options.files().page);
    page.catch((error) => {
      console.warn("Pengby Quick Entry could not load: " + String(error));
      if (!made.isDestroyed()) made.destroy();
    });
    return made;
  }

  function place() {
    if (!win || win.isDestroyed()) return;
    const zoom = options.zoom();
    win.setBounds(quickEntryBounds(area, quickEntryScale(options.view().look.fontSize) * zoom, height * zoom));
    // The shadow follows the page's outline, which has just changed.
    if (process.platform === "darwin") win.invalidateShadow();
  }

  /** Opens on the display the pointer is on; opened already, puts it away. */
  async function toggle() {
    if (open) return dismiss();
    const made = make();
    open = true;
    const mine = ++turn;
    area = screen.getDisplayNearestPoint(screen.getCursorScreenPoint()).workArea;
    await loaded;
    if (mine !== turn || made.isDestroyed()) return;
    const zoom = options.zoom();
    made.webContents.setZoomFactor(zoom);
    const ready = new Promise<void>((resolve) => {
      const late = setTimeout(resolve, READY_WITHIN);
      pageReady = (value) => {
        clearTimeout(late);
        height = value;
        resolve();
      };
    });
    send({ kind: "open", view: { ...options.view(), room: Math.floor(quickEntryRoom(area) / zoom) } });
    await ready;
    pageReady = undefined;
    if (mine !== turn || made.isDestroyed()) return;
    place();
    if (options.offscreen) return;
    if (process.platform === "darwin" && app.isHidden()) {
      appWasHidden = true;
      app.show();
    }
    made.show();
    made.focus();
    made.webContents.focus();
  }

  /** Puts it away. The system gives the keyboard back to the app that had it. */
  function dismiss() {
    if (!open) return;
    open = false;
    turn++;
    holds.clear();
    if (win && !win.isDestroyed()) {
      // Nobody is heard by a window that is not there.
      options.voice.stop(win.id);
      send({ kind: "hidden" });
      win.hide();
    }
    if (appWasHidden && !BrowserWindow.getFocusedWindow()) app.hide();
    appWasHidden = false;
  }

  function voice(owner: number, { action, id, locale }: { action: "start" | "stop" | "cancel"; id: string; locale?: string }) {
    if (action !== "start") return options.voice.stop(owner, id, action === "cancel");
    if (!open) return;
    holds.add(id);
    options.voice.start(owner, id, locale ?? "en-US", (data) => {
      // The system's question is answered: the keyboard comes back here.
      if (data.type !== "preparing" && holds.delete(id) && open && win && !win.isDestroyed() && !win.isFocused())
        win.focus();
      send({ kind: "voice", id, data });
    });
  }
  /** The files picked; none when the window was put away meanwhile. */
  async function attach(made: BrowserWindow) {
    if (!open || holds.has("files")) return [];
    const mine = turn;
    holds.add("files");
    try {
      const files = await options.attach(made);
      return mine === turn ? files : [];
    } finally {
      if (mine === turn) {
        holds.delete("files");
        if (!made.isDestroyed()) made.focus();
      }
    }
  }

  ipcMain.handle("haarness:quick-entry", (event, raw: unknown) => {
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
    else if (request.action === "ready") pageReady?.(request.value);
    else if (request.action === "resize") {
      height = request.value;
      if (open) place();
    } else if (request.action === "dismiss") dismiss();
    else if (request.action === "attach") return attach(win);
    else if (request.action === "voice") voice(win.id, request.value);
    else {
      // The main window comes first, so the app behind is not shown between.
      appWasHidden = false;
      if (request.action === "submit") options.submit(request.value);
      else options.openMain();
      dismiss();
    }
  });

  return {
    toggle,
    dismiss,
    /** Loads the page ahead of the first use. */
    prepare: () => void make(),
    /** Settings changed: the page follows them, also while it is open. */
    refresh() {
      if (!win || win.isDestroyed()) return;
      if (process.platform === "linux") win.setBackgroundColor(options.background());
      send({ kind: "look", look: options.view().look });
      if (open) place();
    },
    /** Ends the window, so an app whose last window closed can quit. */
    dispose() {
      if (win && !win.isDestroyed()) win.destroy();
    },
    /** For end-to-end tests. */
    inspect: () => ({
      open,
      window: win && !win.isDestroyed() ? win.id : undefined,
      bounds: win && !win.isDestroyed() ? win.getBounds() : undefined,
      area,
      onTop: !!win && !win.isDestroyed() && win.isAlwaysOnTop(),
      everywhere: !!win && !win.isDestroyed() && win.isVisibleOnAllWorkspaces(),
    }),
  };
}
