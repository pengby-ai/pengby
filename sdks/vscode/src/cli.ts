/** The `pengby` program: where it is, and how a folder's server is started through it. */

import { spawn } from "node:child_process";
import { constants } from "node:fs";
import { access } from "node:fs/promises";
import { homedir } from "node:os";
import { delimiter, isAbsolute, join } from "node:path";
import { isLocal, type Server } from "./discovery.ts";

export class NotInstalled extends Error {
  constructor(configured?: string) {
    super(
      configured
        ? `There is no program at ${configured} (setting pengby.path).`
        : "The pengby program was not found. Install Pengby from https://pengby.com, or name the program in the setting pengby.path.",
    );
    this.name = "NotInstalled";
  }
}

/** Where `pengby` may be. An editor started from the Dock or a launcher has a short `PATH`. */
export function candidates(env: NodeJS.ProcessEnv = process.env, home = homedir(), platform = process.platform): string[] {
  const name = platform === "win32" ? "pengby.exe" : "pengby";
  const path = (env.PATH ?? env.Path ?? "").split(delimiter).filter(isAbsolute);
  const usual =
    platform === "win32"
      ? [env.LOCALAPPDATA && join(env.LOCALAPPDATA, "Pengby", "bin"), join(home, ".local", "bin")]
      : [join(home, ".local", "bin"), "/opt/homebrew/bin", "/usr/local/bin", join(home, ".cargo", "bin")];
  return [...new Set([...path, ...usual.filter((folder): folder is string => !!folder)])].map((folder) => join(folder, name));
}

export async function findProgram(configured = "", env = process.env, home = homedir()): Promise<string> {
  const wanted = configured.trim().replace(/^~(?=[\\/])/, home);
  for (const file of wanted ? [wanted] : candidates(env, home)) {
    if (await access(file, constants.X_OK).then(() => true, () => false)) return file;
  }
  throw new NotInstalled(wanted || undefined);
}

/**
 * The environment for `pengby`, without what the editor sets for its own processes: a server started here outlives the
 * window, and `ELECTRON_RUN_AS_NODE` or `NODE_OPTIONS` would change every program its agents run.
 */
export function childEnvironment(env: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
  return Object.fromEntries(
    Object.entries(env).filter(([name]) => !/^(ELECTRON_|VSCODE_|CHROME_|NODE_OPTIONS$|APPLICATION_INSIGHTS_)/.test(name)),
  );
}

/** The server for `folder`: the one that runs, else one started now. It goes on when the editor closes. */
export async function startServer(program: string, folder: string, signal?: AbortSignal, timeoutMs = 60_000): Promise<Server> {
  const deadline = AbortSignal.timeout(timeoutMs);
  const output = await new Promise<string>((resolve, reject) => {
    const child = spawn(program, ["--workspace", folder, "desktop"], {
      cwd: folder,
      env: childEnvironment(),
      signal: signal ? AbortSignal.any([signal, deadline]) : deadline,
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    let out = "";
    let said = "";
    child.stdout.setEncoding("utf8").on("data", (text: string) => (out = (out + text).slice(-1_000_000)));
    child.stderr.setEncoding("utf8").on("data", (text: string) => (said = (said + text).slice(-4_000)));
    child.stdin.on("error", () => {});
    child.on("error", (error) =>
      reject(deadline.aborted ? new Error(`Pengby's server did not start within ${timeoutMs / 1000} seconds.`) : error),
    );
    // `exit`, not `close`: the server it leaves running may hold the pipes open.
    child.on("exit", (code) =>
      setTimeout(() => {
        child.stdout.destroy();
        child.stderr.destroy();
        if (code === 0) resolve(out);
        else reject(new Error(lastWords(said) || `pengby ended with code ${code}.`));
      }, 20),
    );
    child.stdin.end(JSON.stringify({ action: "connect" }) + "\n");
  });
  return readServer(output);
}

/** The address and token in the program's answer. */
export function readServer(output: string): Server {
  for (const line of output.split("\n").reverse()) {
    if (!line.trimStart().startsWith("{")) continue;
    try {
      const answer = JSON.parse(line) as Record<string, unknown>;
      if (typeof answer.url === "string" && typeof answer.token === "string" && isLocal(answer.url))
        return { url: answer.url, token: answer.token };
    } catch {
      // Not the answer.
    }
  }
  throw new Error("This version of pengby did not say where its server is. Update it with pengby upgrade.");
}

function lastWords(text: string): string {
  // oxlint-disable-next-line no-control-regex
  const plain = text.replace(/\u001b\[[0-9;]*[A-Za-z]/g, "");
  return plain
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean)
    .slice(-3)
    .join(" ")
    .replace(/^Error: /, "")
    .slice(0, 600);
}

/** The link that opens a folder, and a chat in it, in Pengby Desktop. */
export function desktopLink(folder: string, chat?: string): string {
  const query = new URLSearchParams({ workspace: folder, ...(chat ? { session: chat } : {}) });
  return `pengby://open?${query.toString().replace(/\+/g, "%20")}`;
}
