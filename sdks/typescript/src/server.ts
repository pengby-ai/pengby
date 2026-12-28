import { existsSync } from "node:fs";
import { delimiter, join } from "node:path";
import { spawn, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { Pengby } from "./index.js";
export interface ServerOptions {
  workspace: string;
  executable?: string;
  dataDir?: string;
  env?: Record<string, string | undefined>;
  /** Ignore project configuration and integrations; global settings still apply. */
  disableProjectConfig?: boolean;
  /** @deprecated Project configuration is enabled by default. False is an explicit opt-out. */
  trustProject?: boolean;
  yolo?: boolean;
  startupTimeoutMs?: number;
}
/** The command on `path`: `pengby`, or `haarness` where only an earlier version is installed. */
function installed(path = "") {
  const suffix = process.platform === "win32" ? ".exe" : "";
  const found = (name: string) => path.split(delimiter).some((folder) => folder && existsSync(join(folder, name + suffix)));
  return !found("pengby") && found("haarness") ? "haarness" : "pengby";
}
export class LocalServer {
  private stopped = false;
  private constructor(
    readonly client: Pengby,
    private readonly child: ChildProcess,
  ) {}
  /** Spawn an owned foreground process. Existing workspace servers are never replaced. */
  static async start(options: ServerOptions): Promise<LocalServer> {
    const token = randomBytes(32).toString("hex");
    const args = [
      "--workspace",
      options.workspace,
      ...(options.disableProjectConfig || options.trustProject === false
        ? ["--disable-project-config"] : []),
      ...(options.yolo ? ["--yolo"] : []),
      "serve",
      "--port",
      "0",
    ];
    const child = spawn(options.executable ?? installed(options.env?.PATH ?? process.env.PATH), args, {
      env: {
        ...process.env,
        ...options.env,
        // Under both names: the command may be from before it was Pengby.
        ...(options.dataDir ? { PENGBY_DATA_DIR: options.dataDir, HAARNESS_DATA_DIR: options.dataDir } : {}),
        PENGBY_SERVER_TOKEN: token,
        HAARNESS_SERVER_TOKEN: token,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    // What the server last said on stderr, kept (and the pipe drained) for as long as it runs: a failed start
    // reports why, such as another server already running in that folder.
    let said = "";
    child.stderr!.on("data", (chunk: Buffer) => {
      said = (said + chunk.toString()).slice(-4096);
    });
    const failure = (what: string) => {
      const reason = said.trim().split("\n").filter((line) => line.trim()).at(-1)?.trim();
      return new Error(reason ? `${what}: ${reason}` : what);
    };
    try {
      const url = await new Promise<string>((resolve, reject) => {
        let text = "";
        const timer = setTimeout(
          () => finish(failure("Pengby startup timed out")),
          options.startupTimeoutMs ?? 30_000,
        );
        const data = (chunk: Buffer) => {
          text = (text + chunk.toString()).slice(-8192);
          const match = /(?:Pengby|Haarness) server listening on (http:\/\/[^\s]+)/.exec(
            text,
          );
          if (match) finish(undefined, match[1]);
        };
        const failed = (error?: Error) =>
          finish(error instanceof Error ? error : failure("Pengby failed to start"));
        function finish(error?: Error, url?: string) {
          clearTimeout(timer);
          child.stdout?.off("data", data);
          child.off("error", failed);
          child.off("close", failed);
          error ? reject(error) : resolve(url!);
        }
        child.stdout!.on("data", data);
        child.once("error", failed);
        // `close` comes after the output is read, so the reason is in `said`.
        child.once("close", () => failed());
      });
      child.stdout?.resume();
      const client = new Pengby({ baseUrl: url, token });
      const info = await client.info();
      if (!["haarness", "pengby"].includes(info.name) || info.schemaVersion !== "1") {
        client.close();
        throw new Error("Incompatible Pengby server");
      }
      return new LocalServer(client, child);
    } catch (error) {
      await terminate(child);
      throw error;
    }
  }
  /** Shut down only this helper's child process and release client resources. */
  async close(): Promise<void> {
    if (this.stopped) return;
    this.stopped = true;
    try {
      if (this.child.exitCode === null)
        await this.client.shutdownServer({ timeoutMs: 3000 });
    } catch {
      /* Owned-process fallback. */
    } finally {
      this.client.close();
      await terminate(this.child);
    }
  }
}
async function terminate(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null || !child.pid)
    return;
  child.kill("SIGTERM");
  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
    }, 5000);
    child.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
    if (child.exitCode !== null) {
      clearTimeout(timer);
      resolve();
    }
  });
}
