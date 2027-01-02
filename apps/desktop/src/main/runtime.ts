import { isPengbyServer, processAlive } from "./daemon-record";
import { setting } from "../environment";
import { remoteLocationId } from "./remote-projects";
import { sshLocationId } from "../ssh";
import { app } from "electron";
import { spawn, type ChildProcess } from "node:child_process";
import { access, realpath } from "node:fs/promises";
import { constants } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { Pengby, type ServerAuth } from "@haarness/sdk";
import type { Connection, DesktopEvent } from "../shared";
import { localArgs } from "./validation";
import { giveInput } from "./child-input";
import { isChatHome } from "./chat-home";
import { toolEnvironment } from "./tool-path";
import { stopCommand } from "./stop-command";
import { surfaceFetch } from "./surface";
import { createLoopbackCheck } from "./loopback";
import { ANSWER_MS, programStamp, stillServing } from "./live-connection";
export { stopCommand };
export interface ProjectConnection {
  view: Connection;
  client: Pengby;
  url: string;
  auth: ServerAuth;
  /** Short-lived credentials asked for before each request or stream (a
   * computer reached through Pengby Cloud); `auth` is unused then. */
  resolveAuth?: () => Promise<ServerAuth>;
  /** Sends the connection's requests, renewing credentials Cloud refused. */
  fetch?: typeof fetch;
  /** The program that connected a project of this computer, while nothing
   * speaks against using the connection again as it is (`stillServing`). */
  program?: string;
}
export const connections = new Map<string, ProjectConnection>();
/** The credentials for one request or stream on this connection now. */
export const connectionAuth = (item: ProjectConnection) =>
  item.resolveAuth ? item.resolveAuth() : Promise.resolve(item.auth);
/** A new client of this connection's server, for a stream of its own. */
export function connectionClient(item: ProjectConnection, wrap?: (response: Response) => Response) {
  return new Pengby({
    baseUrl: item.url,
    ...(item.resolveAuth ? { resolveAuth: item.resolveAuth } : { auth: item.auth }),
    fetch: surfaceFetch(wrap ? (input, init) => (item.fetch ?? fetch)(input, init).then(wrap) : item.fetch),
  });
}
export const commands = new Map<string, ChildProcess>();
const root = resolve(fileURLToPath(new URL("../../../..", import.meta.url)));
export async function executable() {
  const program = process.platform === "win32" ? "pengby.exe" : "pengby";
  const candidates = [
    setting("PENGBY_BIN"),
    app.isPackaged ? join(process.resourcesPath, "bin", program) : undefined,
    resolve(root, "target/debug", program),
    resolve(root, "target/release", program),
  ].filter(Boolean) as string[];
  for (const path of candidates) {
    try {
      await access(path, constants.X_OK);
      return path;
    } catch {}
  }
  throw new Error(
    "Pengby executable is missing. Run npm run desktop:dev from the repository, or reinstall the desktop app.",
  );
}
// Worked out once per run: the folders are looked at on the main thread.
let tools: ReturnType<typeof toolEnvironment> | undefined;
export function environment() {
  tools ??= toolEnvironment({
    platform: process.platform,
    env: process.env,
    accountHome: app.getPath("home"),
    bundled: app.isPackaged ? [join(process.resourcesPath, "bin")] : [],
  });
  return { ...process.env, ...tools };
}
export async function invoke(
  workspace: string,
  trust: boolean,
  args: string[],
  input?: unknown,
  id?: string,
  emit?: (event: DesktopEvent) => void,
) {
  const binary = await executable();
  // The chat home always runs with project configuration off, which its flag
  // says: it marks the folder as the chat home too.
  const home = await isChatHome(workspace);
  return new Promise<{ output: string; value: unknown }>((resolve, reject) => {
    const child = spawn(
      binary,
      [
        "--workspace",
        workspace,
        ...(home ? ["--chat-home"] : !trust ? ["--disable-project-config"] : []),
        ...args,
      ],
      {
        cwd: workspace,
        env: environment(),
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
        detached: !!id && process.platform !== "win32",
      },
    );
    if (id) commands.set(id, child);
    let output = "",
      errors = "";
    let exceeded = false,
      timedOut = false;
    const action =
      args[0] === "desktop" ? (input as { action?: string })?.action : undefined;
    const timer = setTimeout(
      () => {
        timedOut = true;
        if (id) stopCommand(child);
        else child.kill();
      },
      args[0] === "auth"
        ? 600000
        : action === "connect" || action === "projects"
          ? 30000
          : 180000,
    );
    child.stdout.on("data", (chunk) => {
      output += chunk.toString();
      if (output.length > 16 * 1024 * 1024) {
        exceeded = true;
        if (id) stopCommand(child);
        else child.kill();
      }
      if (id) emit?.({ kind: "command", id, data: chunk.toString() });
    });
    child.stderr.on("data", (chunk) => {
      errors = (errors + chunk.toString()).slice(-12000);
    });
    let settled = false;
    let drain: ReturnType<typeof setTimeout> | undefined;
    child.once("error", (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clearTimeout(drain);
      if (id) commands.delete(id);
      reject(error);
    });
    const finish = (code: number | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clearTimeout(drain);
      if (id) commands.delete(id);
      if (code !== 0 || exceeded) {
        reject(
          new Error(
            timedOut
              ? action === "connect"
                ? "Opening this project took too long. Please retry."
                : "Pengby took too long to answer. Please retry."
              : exceeded
                ? "Command output exceeded its limit"
                : errors.trim() || "Command was cancelled or failed",
          ),
        );
        return;
      }
      let value: unknown = output.trim();
      try {
        value = JSON.parse(output);
      } catch {}
      resolve({ output, value });
    };
    // Output ends with the process. A server it started that kept the pipes
    // (Windows hands inheritable handles to every child) would hold "close"
    // back for as long as that server runs, so the exit is final once the
    // output has had a moment to drain.
    child.once("exit", (code) => {
      drain = setTimeout(() => finish(code), 1000);
    });
    child.once("close", (code) => finish(code));
    giveInput(child.stdin, input === undefined ? "" : JSON.stringify(input));
  });
}
const localConnections = new Map<string, Promise<Connection>>();
/** Whether this computer reaches itself, as far as opening projects knows. */
export const loopback = createLoopbackCheck();
/** Connects a project of this computer. With `reuse` (going back to a saved
 * project), a connection still good is used as it is. */
export async function connectLocal(workspace: string, trust: boolean, reuse = false) {
  // Match the CLI launch policy, including an explicit application-wide opt-out.
  trust = trust && !["1", "true", "yes", "on"].includes(
    setting("PENGBY_DISABLE_PROJECT_CONFIG")?.toLowerCase() ?? "",
  );
  workspace = await realpath(workspace);
  // Sidebar hydration, activation and other windows share one launch per
  // workspace. A slow project never serializes unrelated project connections.
  const key = [workspace, trust, reuse].join(":");
  let pending = localConnections.get(key);
  if (!pending) {
    pending = (async () => (reuse && (await reuseLocal(workspace, trust))) || openLocal(workspace, trust))().finally(() =>
      localConnections.delete(key),
    );
    localConnections.set(key, pending);
  }
  return pending;
}
/** The open connection of a project, when its server still is what opening
 * the project again would find. */
async function reuseLocal(workspace: string, trust: boolean) {
  const id = "local:" + workspace;
  const item = connections.get(id);
  if (!item || item.view.remote || !item.program) return undefined;
  const program = await executable().then(programStamp).catch(() => undefined);
  const info =
    program &&
    (await stillServing(
      { ...item.view, program: item.program },
      { trust, program },
      () => item.client.info({ timeoutMs: ANSWER_MS }),
      processAlive,
    ));
  // Opened anew meanwhile, or the long way's to find out about.
  if (!info || connections.get(id) !== item) {
    loopback.doubt();
    return undefined;
  }
  // As `establish` would answer: what an opening adds to its view (the folder
  // asked for, the catalog's word on the project) is that opening's own.
  const { askedFolder: _asked, project: _project, checkout: _checkout, ...view } = item.view;
  item.view = { ...view, info };
  return item.view;
}
interface LocalServer {
  url: string;
  token: string;
  upgradePending?: boolean;
}
/** Has the CLI find, upgrade or start a project's server. */
async function findServer(workspace: string, trust: boolean) {
  const result = await invoke(workspace, trust, ["desktop"], { action: "connect" });
  const value = result.value as LocalServer;
  if (typeof value.url !== "string" || typeof value.token !== "string")
    throw new Error("Invalid local server connection");
  return value;
}
async function openLocal(workspace: string, trust: boolean) {
  await loopback.ensure();
  try {
    const program = await executable().then(programStamp).catch(() => undefined);
    const value = await findServer(workspace, trust);
    const view = await establish(workspace, value.url, value.token, false, trust, undefined, value.upgradePending);
    const item = connections.get(view.id);
    if (item) item.program = program;
    if (view.upgradePending) upgradeLater?.(view.id);
    return view;
  } catch (error) {
    return loopback.explain(error);
  }
}
/** Opens a project in the CLI's books after its connection was used as it was
 * (see `createFollowUps`). When the CLI names another server or fails, the next
 * opening goes the long way, and says why if it has to. */
export async function confirmLocal(id: string) {
  const item = connections.get(id);
  if (!item || item.view.remote || !item.program) return;
  const same = await findServer(item.view.workspace, item.view.trust).then(
    ({ url, token }) => new URL(url).origin === item.url && item.auth.type === "bearer" && item.auth.token === token,
    () => false,
  );
  if (!same) item.program = undefined;
}
let upgradeLater: ((id: string) => void) | undefined;
/** Told of each project connected to a server of an earlier build that had
 * work under way, so it was used as it is (see `server-upgrade.ts`). */
export function onUpgradePending(listener: (id: string) => void) {
  upgradeLater = listener;
}
export async function establish(
  workspace: string,
  url: string,
  credential: string | ServerAuth,
  remote: boolean,
  trust = false,
  label?: string,
  upgradePending = false,
  remoteWorkspace?: string,
  /** The computer `url`'s port of this one leads to over SSH: the project is
   * that computer's, whichever port it is today. */
  ssh?: string,
) {
  const parsed = new URL(url);
  if (
    !["http:", "https:"].includes(parsed.protocol) ||
    parsed.username ||
    parsed.password ||
    parsed.search ||
    parsed.hash
  )
    throw new Error("Use a plain HTTP(S) server URL");
  if (
    parsed.protocol === "http:" &&
    !["localhost", "127.0.0.1", "[::1]"].includes(parsed.hostname)
  )
    throw new Error(
      "Remote servers require HTTPS. For HTTP servers, connect through a local SSH tunnel.",
    );
  const id = ssh
    ? sshLocationId(ssh, remoteWorkspace)
    : remote
    ? remoteLocationId(url, remoteWorkspace)
    : "local:" + workspace;
  const endpoint =
    parsed.origin +
    (remoteWorkspace
      ? "/v1/host/workspaces/" + encodeURIComponent(remoteWorkspace)
      : "");
  const auth: ServerAuth =
    typeof credential === "string"
      ? credential
        ? { type: "bearer", token: credential }
        : { type: "none" }
      : credential;
  const client = new Pengby({
    baseUrl: endpoint,
    auth,
    fetch: surfaceFetch(),
    timeoutMs: 30000,
  });
  const info = await client.info();
  if (!isPengbyServer(info.name) || info.schemaVersion !== "1")
    throw new Error("Incompatible Pengby server");
  const view: Connection = {
    id,
    ...(ssh ? { ssh } : remote ? { url: parsed.origin } : {}),
    label:
      label ||
      (remote ? String(info.workspace) : workspace).split(/[\\/]/).pop() ||
      parsed.hostname,
    workspace: remote ? String(info.workspace) : workspace,
    remote,
    remoteWorkspace,
    trust,
    info,
    upgradePending,
  };
  const old = connections.get(id);
  old?.client.close();
  connections.set(id, { view, client, url: endpoint, auth });
  return view;
}
export function connection(id: string) {
  const value = connections.get(id);
  if (!value) throw new Error("Open this project first");
  return value;
}
export async function command(
  id: string,
  args: string[],
  task: string,
  emit: (event: DesktopEvent) => void,
) {
  const item = connection(id);
  if (item.view.remote)
    throw new Error(
      "This operation manages the local installation. Open a local project to use it.",
    );
  localArgs(args);
  return invoke(
    item.view.workspace,
    item.view.trust,
    args,
    undefined,
    task,
    emit,
  );
}
