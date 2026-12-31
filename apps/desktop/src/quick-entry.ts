import type { Attachment } from "./attachments";
import type { Preferences, Recent, SavedServer, VoiceEvent } from "./shared";
import { groupProjects, primaryLocation, projectKey, projectLocations, readProjectMeta } from "./projects";
import { orderedIds, readOrdering } from "./renderer/ordering";
import { serverKey } from "./servers";

/**
 * Quick Entry: a small message box over whichever app is in front, opened by
 * the global shortcut. What is written there starts a new chat in Pengby's
 * main window.
 */

/** Where a chat can start: a saved project's own location, or `""` for a
 * chat that needs no folder. */
export interface QuickEntryProject {
  id: string;
  /** Empty for a chat without a folder; the page has the words for it. */
  label: string;
  /** What tells it from another: its server, or where it is when two have
   * one name. */
  detail?: string;
  /** On another computer, which cannot read the paths of this one. */
  remote?: true;
}

/** The settings of the app its page follows. */
export type QuickEntryLook = Pick<
  Preferences,
  "theme" | "palette" | "fontSize" | "language" | "sendKey"
>;

export interface QuickEntryView {
  look: QuickEntryLook;
  platform: string;
  projects: QuickEntryProject[];
  /** The project last open in the app, where a chat starts unless another is picked. */
  current: string;
  /** The tallest the page may get on this display, in its own pixels. */
  room: number;
}

/** The most files one message takes as their text. */
export const QUICK_ENTRY_TEXTS = 20;

/** A message on its way from Quick Entry to a window. */
export interface QuickEntryMessage {
  id: string;
  text: string;
  /** The saved location its chat starts in; `""` without a folder. */
  project: string;
  /** Images, PDFs, audio and video dropped or pasted there. */
  attachments?: Attachment[];
  /** Files without a path on this computer, as their text. */
  texts?: { name: string; text: string }[];
}

/** `open`: about to be shown, answered with `ready`. `look`: settings changed.
 * `hidden`: put away. `voice`: what dictation run `id` hears. */
export type QuickEntryEvent =
  | { kind: "open"; view: QuickEntryView }
  | { kind: "look"; look: QuickEntryLook }
  | { kind: "hidden" }
  | { kind: "voice"; id: string; data: VoiceEvent };

/** What Quick Entry's page can ask of the app, and nothing else. */
export interface QuickEntryBridge {
  /** The page has listened from now on. */
  loaded(): Promise<void>;
  /** The page shows what `open` brought, this tall. */
  ready(height: number): Promise<void>;
  resize(height: number): Promise<void>;
  submit(message: QuickEntryMessage): Promise<void>;
  /** Files picked in the system's dialog, over the page. */
  attach(): Promise<Attachment[]>;
  /** The system's dictation, where Pengby has a helper for it (macOS). */
  voice(action: "start" | "stop" | "cancel", id: string, locale?: string): Promise<void>;
  dismiss(): Promise<void>;
  /** Shows Pengby's main window instead. */
  openMain(): Promise<void>;
  /** Where a dropped or pasted file is on this computer; "" without a path. */
  pathForFile(file: File): string;
  onEvent(callback: (event: QuickEntryEvent) => void): () => void;
}

export const quickEntryLook = ({
  theme, palette, fontSize, language, sendKey,
}: Preferences): QuickEntryLook => ({ theme, palette, fontSize, language, sendKey });

/** The size everything in Quick Entry is drawn at, from the text size chosen
 * in Settings; 14 px is the design's own. */
export const quickEntryScale = (fontSize: number) => fontSize / 14;

const WIDTH = 640;
const MARGIN = 16;
/** Its top edge, down the display's free area: the upper middle, where the
 * eyes already are and the box has room to grow. */
const DROP = 0.22;

type Rectangle = { x: number; y: number; width: number; height: number };

/** Where the box goes on the display whose free area is `area`: centered,
 * and its top edge never moves while it grows. `scale` is the text size's,
 * with the window's zoom. */
export function quickEntryBounds(area: Rectangle, scale: number, height: number): Rectangle {
  const width = Math.round(Math.min(WIDTH * scale, area.width - 2 * MARGIN));
  const y = Math.round(area.y + area.height * DROP);
  return {
    x: Math.round(area.x + (area.width - width) / 2),
    y,
    width,
    height: Math.max(1, Math.min(Math.ceil(height), quickEntryRoom(area))),
  };
}
/** The height it has on that display. */
export const quickEntryRoom = (area: Rectangle) =>
  Math.floor(area.height * (1 - DROP)) - MARGIN;

/** The places a chat can start, in the sidebar's order after the one that
 * needs no folder, and the one to start with. `values` is what the app
 * keeps for its windows. */
export function quickEntryProjects(
  recent: Recent[],
  servers: SavedServer[],
  values: Record<string, unknown>,
): Pick<QuickEntryView, "projects" | "current"> {
  const names = readProjectMeta(values["project-presentation:v1"]);
  const groups = groupProjects(
    projectLocations(recent).filter((item) => item.checkout?.exists !== false),
  );
  const order = orderedIds(
    groups.map((item) => item.id),
    readOrdering(values["ordering:v1"])["list:projects"],
  );
  const listed = order
    .map((id) => groups.find((item) => item.id === id)!)
    .map((group) => ({ group, label: names[group.id]?.name ?? group.label }));
  const projects = listed.map(({ group, label }) => {
    const location = primaryLocation(group);
    const server = location.remote
      ? servers.find((item) => item.id === serverKey(location))?.label ?? (location.cloudAccount ? "Pengby Cloud" : undefined)
      : undefined;
    const twin = listed.filter((item) => item.label === label).length > 1;
    return {
      id: location.id,
      label,
      ...(server || twin ? { detail: server ?? group.root } : {}),
      ...(location.remote ? { remote: true as const } : {}),
    };
  });
  const active = recent.find((item) => item.id === values["active-project"]);
  const project = active && !active.chatHome
    ? listed.find(({ group }) => group.id === projectKey(active))
    : undefined;
  return {
    projects: [{ id: "", label: "" }, ...projects],
    current: project ? primaryLocation(project.group).id : "",
  };
}

/**
 * Messages on their way to a window. One stays here until that window has it
 * in a chat or a message box: a window still starting, or reloading, asks for
 * what waits, and one that closes leaves it to the next.
 */
export function createQuickEntryMail(deliver: (window: number, message: QuickEntryMessage) => void) {
  const waiting: { message: QuickEntryMessage; window?: number }[] = [];
  const listening = new Set<number>();
  return {
    post(window: number, message: QuickEntryMessage) {
      waiting.push({ message, window });
      if (listening.has(window)) deliver(window, message);
    },
    /** What waits for `window`, which hears the rest as it comes. */
    listen(window: number) {
      listening.add(window);
      for (const item of waiting) item.window ??= window;
      return waiting.filter((item) => item.window === window).map((item) => item.message);
    },
    /** The page went (a reload), and with it what it had not taken yet. */
    pause: (window: number) => void listening.delete(window),
    taken(id: string) {
      const index = waiting.findIndex((item) => item.message.id === id);
      if (index >= 0) waiting.splice(index, 1);
    },
    closed(window: number) {
      listening.delete(window);
      for (const item of waiting) if (item.window === window) item.window = undefined;
    },
  };
}
