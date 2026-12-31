/** Where the menu bar's panel goes, what it lists, and what its icon says. */
import type { WaitingRequest, WorkingChat } from "./activity";

type Rectangle = { x: number; y: number; width: number; height: number };

export const PANEL_WIDTH = 360;
const GAP = 6;
const MARGIN = 8;

/** The tallest the panel may get on the display whose free area is `area`. */
export const panelRoom = (area: Rectangle) => Math.max(200, Math.min(560, area.height - 2 * MARGIN - GAP));

/**
 * The panel hangs from its icon, centred on it and kept on the display: under
 * a menu bar at the top, over a taskbar at the bottom, beside one at a side.
 * A desktop that does not say where the icon is gets it at `pointer`.
 */
export function panelBounds(area: Rectangle, icon: Rectangle, pointer: { x: number; y: number }, scale: number, height: number): Rectangle {
  const at = icon.width > 0 && icon.height > 0 ? icon : { ...pointer, width: 0, height: 0 };
  const width = Math.round(Math.min(PANEL_WIDTH * scale, area.width - 2 * MARGIN));
  const tall = Math.max(1, Math.min(Math.ceil(height), panelRoom(area)));
  const hold = (value: number, start: number, room: number) =>
    Math.round(Math.max(start + MARGIN, Math.min(value, start + room - MARGIN)));
  const middle = at.y + at.height / 2;
  const below = middle < area.y + area.height / 2;
  return {
    x: hold(at.x + at.width / 2 - width / 2, area.x, area.width - width),
    y: hold(below ? at.y + at.height + GAP : at.y - tall - GAP, area.y, area.height - tall),
    width,
    height: tall,
  };
}

/** The chats that get on without the person: one that waits for them is
 * listed by its request alone. */
export function atWork(working: WorkingChat[], waiting: WaitingRequest[]) {
  const held = new Set(waiting.map((item) => item.connection + "\n" + item.thread));
  return working.filter((chat) => !held.has(chat.connection + "\n" + chat.thread));
}

/** The words beside the icon on macOS: how many requests wait. */
export const trayTitle = (waiting: number) => (waiting ? "!" + (waiting > 99 ? "99+" : waiting) : "");
