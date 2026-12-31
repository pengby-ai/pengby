/**
 * Finds the Pengby server that already runs for a folder. Each server writes its address and token to
 * `<cache>/workspaces/<id>/runtime.json`, readable by its user alone, and may leave the file behind when it is killed.
 * So a record counts only once the server at its address has answered with that token, and for that folder.
 */

import { readFile, readdir, realpath } from "node:fs/promises";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";
import { Api } from "../../typescript/src/api.js";

export interface Server {
  url: string;
  token: string;
}

export interface FindOptions {
  env?: NodeJS.ProcessEnv;
  home?: string;
  fetch?: typeof globalThis.fetch;
}

/** The cache folders of this user's Pengby, under its name and its former one. */
export function cacheFolders(env: NodeJS.ProcessEnv = process.env, home = homedir()): string[] {
  const absolute = (name: string) => {
    const value = env[name];
    return value && isAbsolute(value) ? value : undefined;
  };
  const own = absolute("PENGBY_DATA_DIR") ?? absolute("PENGBY_HOME");
  if (own) return [join(own, "cache")];
  const base = absolute("XDG_CACHE_HOME") ?? join(home, ".cache");
  return [join(base, "pengby"), join(base, "haarness")];
}

/** Whether `url` is this computer: a token is never sent anywhere else, whatever a record says. */
export function isLocal(url: string): boolean {
  try {
    const { protocol, hostname } = new URL(url);
    return protocol === "http:" && (hostname === "localhost" || hostname === "[::1]" || /^127(\.\d{1,3}){3}$/.test(hostname));
  } catch {
    return false;
  }
}

async function real(path: string): Promise<string> {
  const found = await realpath(path).catch(() => path);
  return process.platform === "win32" ? found.toLowerCase() : found;
}

interface Found extends Server {
  pid: number;
}

/** The servers recorded for `folder`, whether or not they still run. */
export async function records(folder: string, options: FindOptions = {}): Promise<Server[]> {
  const wanted = await real(folder);
  const found = new Map<string, Found>();
  for (const cache of cacheFolders(options.env, options.home)) {
    const workspaces = join(cache, "workspaces");
    const ids = await readdir(workspaces).catch(() => []);
    await Promise.all(
      ids.map(async (id) => {
        try {
          const record = JSON.parse(await readFile(join(workspaces, id, "runtime.json"), "utf8")) as Record<string, unknown>;
          const { url, token, pid, workspace } = record;
          if (typeof url !== "string" || typeof token !== "string" || typeof workspace !== "string") return;
          if (!isLocal(url) || (await real(workspace)) !== wanted) return;
          found.set(url, { url, token, pid: typeof pid === "number" ? pid : 0 });
        } catch {
          // A folder without a server, or a record that is being written.
        }
      }),
    );
  }
  return [...found.values()].filter(({ pid }) => alive(pid)).map(({ url, token }) => ({ url, token }));
}

function alive(pid: number): boolean {
  if (!pid) return true;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

/** The server that runs for `folder` now, or `undefined`. Starts nothing. */
export async function findServer(folder: string, options: FindOptions = {}): Promise<Server | undefined> {
  const wanted = await real(folder);
  for (const server of await records(folder, options)) {
    const api = new Api({ baseUrl: server.url, token: server.token, timeoutMs: 3_000, fetch: options.fetch });
    try {
      const { workspace } = await api.info();
      if (workspace && (await real(workspace)) === wanted) return server;
    } catch {
      // Gone, or another program has its port now.
    } finally {
      api.close();
    }
  }
  return undefined;
}
