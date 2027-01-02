import type { ServerInfo } from "@haarness/sdk";
import { stat } from "node:fs/promises";
import { isPengbyServer } from "./daemon-record";

/**
 * Going back to a project of this computer that is open already.
 *
 * `pengby desktop` finds or starts a project's server, which takes a few
 * hundred milliseconds of a process of its own. For a project this run of
 * Desktop opened before, its answer is known: the same server, as long as that
 * server is still the one running, this build still is the one that chose it
 * and the project is asked for with the same trust. So the server itself is
 * asked, which takes a millisecond or two; anything out of the ordinary goes
 * the long way, which replaces, upgrades or starts what it has to.
 */

/** Names the program that connects projects: another build of it, also one
 * put in the same place, has to look at the running servers itself. */
export async function programStamp(path: string) {
  const file = await stat(path);
  return [path, file.ino, file.size, file.mtimeMs].join("\n");
}

/** An open connection, and what it was made with. */
export interface OpenServer {
  trust: boolean;
  /** Kept although it is of an earlier build, until its work is done. */
  upgradePending?: boolean;
  /** What the server said of itself when it was connected. */
  info: ServerInfo;
  /** `programStamp` of the program that connected it; none once in doubt. */
  program?: string;
}

/** How long a server on this computer may take to say who it is. */
export const ANSWER_MS = 750;

/**
 * What the server says of itself now, when the connection to it can be used as
 * it is: nothing otherwise. The process is looked at first: the port of a
 * server that ended may be another program's, which must not get its token.
 */
export async function stillServing(
  server: OpenServer,
  wanted: { trust: boolean; program: string },
  ask: () => Promise<ServerInfo>,
  alive: (pid: number) => boolean,
): Promise<ServerInfo | undefined> {
  const { info } = server;
  if (server.upgradePending || server.trust !== wanted.trust || !server.program || server.program !== wanted.program)
    return undefined;
  if (typeof info.pid !== "number" || !alive(info.pid)) return undefined;
  const now = await ask().catch(() => undefined);
  return now &&
    isPengbyServer(now.name) &&
    now.schemaVersion === info.schemaVersion &&
    now.serverInstanceId === info.serverInstanceId &&
    now.pid === info.pid &&
    now.workspace === info.workspace &&
    now.projectTrusted === wanted.trust
    ? now
    : undefined;
}

/**
 * What opening a project also does, and nobody waits for, when its connection
 * was used as it was: `pengby desktop` lists the project as opened last and
 * shows it again on the person's other devices if it was hidden from them, and
 * the catalog says which worktrees there are. It follows a while after, once
 * for a run of switches, and for one id at most every `every` ms, always after
 * its latest switch.
 */
export function createFollowUps(options: {
  run: (id: string) => Promise<unknown>;
  after: number;
  every: number;
  now?: () => number;
  schedule?: (run: () => void, ms: number) => ReturnType<typeof setTimeout>;
  cancel?: (timer: ReturnType<typeof setTimeout>) => void;
}) {
  const { now = Date.now, schedule = setTimeout, cancel = clearTimeout } = options;
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  const ran = new Map<string, number>();
  return {
    later(id: string) {
      const before = timers.get(id);
      if (before !== undefined) cancel(before);
      const wait = Math.max(options.after, (ran.get(id) ?? -Infinity) + options.every - now());
      const timer = schedule(() => {
        timers.delete(id);
        ran.set(id, now());
        void options.run(id).catch(() => {});
      }, wait);
      (timer as { unref?: () => void }).unref?.();
      timers.set(id, timer);
    },
    get waiting() {
      return [...timers.keys()];
    },
  };
}
