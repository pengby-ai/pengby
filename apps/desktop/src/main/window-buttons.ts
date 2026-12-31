import { release } from "node:os";

/** The title bar's height, `--titlebar` in the page's theme.css. */
const TITLEBAR = 46;

/**
 * Where macOS draws the window buttons, from the window's top left: on the
 * sidebar's rail, their centres on the title bar's own, which every control
 * in it shares. The buttons are 14 points tall since macOS 26 (Darwin 25)
 * and 16 before, and Electron places their top edge.
 */
export function windowButtons(darwin = Number.parseInt(release(), 10)) {
  const height = darwin >= 25 ? 14 : 16;
  return { x: 16, y: (TITLEBAR - height) / 2 };
}
