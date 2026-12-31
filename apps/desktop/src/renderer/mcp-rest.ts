import { createSignal } from "solid-js";
import type * as T from "@haarness/sdk";

/** Switches flipped here that the server has not reported back yet: it reads
 * its configuration again only once the work in progress is done. */
const [flipped, setFlipped] = createSignal<Record<string, boolean>>({});
const key = (connection: string, server: string) => `${connection}\u0000${server}`;

/** Whether a server rests while unused at all: one that is a program on the
 * computer, on a Pengby that says how its program is. */
export const canRest = (server: T.McpServerInfo) => server.transport === "stdio" && typeof server.keepAlive === "boolean";

/** The word for how a local server's program is now; none while it is off,
 * failed or not there yet, which its status says. */
export const restingState = (server: T.McpServerInfo) =>
  server.process === "idle" ? "Resting" : server.process === "running" ? "Running" : undefined;

export function keepsRunning(connection: string, server: T.McpServerInfo) {
  return flipped()[key(connection, server.name)] ?? server.keepAlive === true;
}

/** A flip the server now agrees with has done its work. */
export function noteResting(connection: string, servers: readonly T.McpServerInfo[]) {
  setFlipped((all) => {
    const next = { ...all };
    for (const server of servers) {
      const id = key(connection, server.name);
      if (next[id] === server.keepAlive) delete next[id];
    }
    return next;
  });
}

/** Saves the choice in the file the server is set up in. It shows at once,
 * and goes back when saving fails. */
export async function setKeepRunning(connection: string, server: string, on: boolean) {
  const id = key(connection, server);
  setFlipped((all) => ({ ...all, [id]: on }));
  try {
    await window.haarness.native(connection, {
      action: "asset",
      kind: "mcp",
      input: { action: "edit", name: server, keepAlive: on },
    });
  } catch (error) {
    setFlipped(({ [id]: _, ...all }) => all);
    throw error;
  }
}
