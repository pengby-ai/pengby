import { knownCloud } from "./cloud-address";
import type { Recent, SavedServer } from "./shared";
import { sshServerId } from "./ssh";

export const localServer: SavedServer = {
  id: "local",
  label: "This computer",
};

const cloudKey = (address: string, account: string) =>
  `cloud:${knownCloud(address)}:${account}`;

/** Local directory daemons share one server choice; remote origins stay separate. */
export function serverKey(location: {
  id: string;
  remote: boolean;
  url?: string;
  cloudAccount?: string;
  cloudApiUrl?: string;
  remoteHost?: string;
  ssh?: string;
}) {
  if (!location.remote) return localServer.id;
  // The port its tunnel has on this computer changes; the computer does not.
  if (location.ssh) return sshServerId(location.ssh);
  // Each of your other computers is a place of its own, whichever Cloud
  // address relays it.
  if (location.remoteHost) return "host:" + location.remoteHost;
  // Every Cloud workspace of one account is one place to switch to. Workspaces are
  // reached through the Cloud gateway's URL, but that origin is not a server
  // the user added and must not become one. Production is one Cloud at
  // either of its addresses.
  if (location.cloudAccount)
    return cloudKey(location.cloudApiUrl ?? "", location.cloudAccount);
  if (location.url) return "remote:" + new URL(location.url).origin;
  return location.id;
}

/** The Pengby Cloud entries implied by opened Cloud workspaces, one per account. */
export function cloudServers(recent: Recent[]): SavedServer[] {
  const servers = new Map<string, SavedServer>();
  for (const location of recent)
    if (location.remote && location.cloudAccount) {
      const id = serverKey(location);
      if (!servers.has(id)) servers.set(id, { id, label: "Pengby Cloud", cloud: true });
    }
  return [...servers.values()];
}

/** The server a window shows once it leaves a removed project: its own while
 * it is still listed, else this computer (a Cloud account's entry goes with
 * its last project). */
export function serverAfterRemoval(servers: SavedServer[], active: string) {
  return servers.some((item) => item.id === active) ? active : localServer.id;
}

export function migrateServers(recent: Recent[], saved: SavedServer[] = []) {
  // Earlier versions saved a Cloud gateway as a remote server the first time a
  // Cloud workspace opened. Drop those unless a real remote project uses them.
  const gateways = new Set(
    recent
      .filter((location) => location.cloudAccount && location.url)
      .map((location) => "remote:" + new URL(location.url!).origin),
  );
  const used = new Set(
    recent.filter((location) => !location.cloudAccount).map(serverKey),
  );
  const servers = new Map(
    saved
      .filter((server) => !gateways.has(server.id) || used.has(server.id))
      .map((server) => [server.id, server]),
  );
  for (const location of recent) {
    if (!location.remote || !location.url || location.cloudAccount) continue;
    const id = serverKey(location);
    if (!servers.has(id))
      servers.set(id, {
        id,
        url: new URL(location.url).origin,
        label: location.label,
      });
  }
  return [...servers.values()];
}

/** What windows remember by server (the one last shown, and each one's last
 * project), under the IDs `serverKey` gives now: production's former address
 * used to make an account a server of its own. The same object when nothing
 * in it changes. */
export function migrateServerValues(values: Record<string, unknown>) {
  const current = (id: string) => {
    const [, address, account] = /^cloud:(.*):([^:]+)$/.exec(id) ?? [];
    return account ? cloudKey(address, account) : id;
  };
  const project = "server-project:";
  let next = values;
  for (const [key, value] of Object.entries(values)) {
    if (key === "active-server" && typeof value === "string") {
      if (current(value) !== value) next = { ...next, [key]: current(value) };
    } else if (key.startsWith(project)) {
      const now = project + current(key.slice(project.length));
      if (now === key) continue;
      const { [key]: _, ...others } = next;
      // Remembered under both, the present address's is the later choice.
      next = { ...others, [now]: values[now] ?? value };
    }
  }
  return next;
}

export function serverProjects(recent: Recent[], server: string) {
  return recent.filter((location) => serverKey(location) === server);
}

/** Your other computers to show: online ones first, by name, then the ones
 * that are away, most recently seen first. */
export function sortComputers<T extends { name: string; connected: boolean; lastSeenAt?: string | null }>(
  computers: T[],
  locale?: string,
) {
  const seen = (item: T) => Date.parse(item.lastSeenAt ?? "") || 0;
  return [...computers].sort(
    (a, b) =>
      Number(b.connected) - Number(a.connected) ||
      (a.connected ? 0 : seen(b) - seen(a)) ||
      a.name.localeCompare(b.name, locale, { sensitivity: "base" }),
  );
}
