/*
 * Stops on their way to a server, one for each chat. A chat being stopped
 * takes no second Stop and no new message until the server has answered, and
 * no other chat waits for it. A server that does not answer (a remote
 * computer that stalled) holds its chat for five seconds only.
 */
import { createSignal } from "solid-js";

/** How long a Stop without an answer keeps its chat from another. */
export const STOP_RETRY_MS = 5_000;

export interface StopClock {
  now: () => number;
  /** Runs `run` after `ms`, unless what it returns is called before. */
  after: (ms: number, run: () => void) => () => void;
}

const clock: StopClock = {
  now: () => Date.now(),
  after: (ms, run) => {
    const timer = setTimeout(run, ms);
    return () => clearTimeout(timer);
  },
};

export function createStops({ now, after }: StopClock = clock) {
  /** When the Stop on its way was pressed, by the chat's `sessionKey`. */
  const [sent, setSent] = createSignal<Readonly<Record<string, number>>>({});
  const releases = new Map<string, () => void>();

  const stopping = (key: string) => {
    const at = sent()[key];
    // The timer may come late (a hidden window, a sleeping computer).
    return at !== undefined && now() - at < STOP_RETRY_MS;
  };
  /** Lets `key` be stopped again: its turn ended, or its Stop is over. */
  const release = (key: string) => {
    releases.get(key)?.();
    releases.delete(key);
    setSent((all) => {
      if (!(key in all)) return all;
      const { [key]: _, ...others } = all;
      return others;
    });
  };
  /**
   * Has `request` stop the chat, unless its last Stop is still on its way:
   * pressed again and again, one goes out. Fails as `request` does.
   */
  async function stop(key: string, request: () => Promise<unknown>) {
    if (stopping(key)) return;
    release(key);
    const cancel = after(STOP_RETRY_MS, () => release(key));
    releases.set(key, cancel);
    setSent((all) => ({ ...all, [key]: now() }));
    try {
      await request();
    } finally {
      // A Stop that took too long leaves the one sent after it alone.
      if (releases.get(key) === cancel) release(key);
    }
  }
  return { stopping, stop, ended: release };
}
