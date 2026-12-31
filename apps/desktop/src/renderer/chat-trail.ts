/**
 * The chats this window has shown, in the order they were, for Back and
 * Forward. Going back leaves the ones after it to go forward to, until
 * another chat is opened from there, as in a browser.
 */
export interface Stop {
  connection: string;
  thread: string;
}
export interface Trail {
  stops: readonly Stop[];
  /** The stop shown now, or last shown while no chat is open. */
  at: number;
}
export const emptyTrail: Trail = { stops: [], at: -1 };
const KEPT = 60;
const same = (a?: Stop, b?: Stop) => !!a && !!b && a.connection === b.connection && a.thread === b.thread;

/** The trail once `stop` is on screen. */
export function visited(trail: Trail, stop: Stop): Trail {
  if (same(trail.stops[trail.at], stop)) return trail;
  const stops = [...trail.stops.slice(0, trail.at + 1), stop].slice(-KEPT);
  return { stops, at: stops.length - 1 };
}
/**
 * Where a step of -1 or 1 leads: the nearest stop that way that is still
 * there (`alive`), or nothing. `shown` is the chat on screen; with none (a
 * new chat, the project home), Back leads to the last one shown.
 */
export function stepped(trail: Trail, step: -1 | 1, shown: Stop | undefined, alive: (stop: Stop) => boolean) {
  const here = same(trail.stops[trail.at], shown);
  for (let at = trail.at + (step < 0 && !here ? 0 : step); at >= 0 && at < trail.stops.length; at += step) {
    const stop = trail.stops[at];
    if (alive(stop) && !same(stop, shown)) return { trail: { ...trail, at }, stop };
  }
  return undefined;
}
