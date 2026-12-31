import type { ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { readSshLine, type SshHost, type SshLine, type SshStatus } from "../ssh";

export interface SshEndpoint {
  url: string;
  token: string;
  /** The folder the server there was opened for. */
  workspace: string;
}
export interface SshOptions {
  folder?: string;
  install?: boolean;
}
/** Says why there is no connection; its status has the rest. */
export class SshError extends Error {}

interface Tunnel {
  child: ChildProcess;
  status: SshStatus;
  endpoint?: SshEndpoint;
  waiting: { resolve: (endpoint: SshEndpoint) => void; reject: (error: Error) => void }[];
  errors: string;
}
/** How long an opening waits for a connection that is being made again. */
const AGAIN_MS = 20_000;
/** A tunnel asked to end is made to after this. */
const END_MS = 1_500;

/**
 * The tunnels Desktop holds, one for each computer. Each is a `pengby ssh
 * --json` of its own, which finds or starts the server there and makes a lost
 * connection again; it ends when this process does, since its input ends then.
 */
export function createSshTunnels(options: {
  /** Starts `pengby` with these arguments and piped streams. */
  start: (args: string[]) => Promise<ChildProcess>;
  /** A tunnel's status changed. */
  changed: (all: SshStatus[]) => void;
  /** A connection that was lost is back, maybe with another token. */
  back: (target: string, endpoint: SshEndpoint) => void;
  againMs?: number;
}) {
  const tunnels = new Map<string, Tunnel>();
  /** What is left to say of the ones that ended. */
  const ended = new Map<string, SshStatus>();
  const starting = new Map<string, Promise<Tunnel>>();

  const states = () => [...ended.values(), ...[...tunnels.values()].map((item) => item.status)];
  const say = () => options.changed(states());

  function take(tunnel: Tunnel, line: SshLine) {
    const { target } = tunnel.status;
    if (tunnels.get(target) !== tunnel) return;
    if (line.state === "connected") {
      const lost = !!tunnel.endpoint;
      tunnel.endpoint = { url: line.url.replace(/\/$/, ""), token: line.token, workspace: line.workspace };
      tunnel.status = { target, state: "connected" };
      for (const item of tunnel.waiting.splice(0)) item.resolve(tunnel.endpoint);
      say();
      if (lost) options.back(target, tunnel.endpoint);
      return;
    }
    if (line.state === "failed") {
      end(tunnel, { target, ...line });
      return;
    }
    tunnel.status = { target, ...line };
    say();
  }
  /** The tunnel is over; `status` is what is left to say of it. */
  function end(tunnel: Tunnel, status: SshStatus) {
    const { target } = tunnel.status;
    if (tunnels.get(target) !== tunnel) return;
    tunnels.delete(target);
    ended.set(target, status);
    for (const item of tunnel.waiting.splice(0)) item.reject(new SshError(status.message ?? "Disconnected"));
    stop(tunnel.child);
    say();
  }
  function stop(child: ChildProcess) {
    if (child.exitCode !== null || child.signalCode !== null) return;
    child.stdin?.end();
    const timer = setTimeout(() => child.kill("SIGTERM"), END_MS);
    timer.unref?.();
    child.once("exit", () => clearTimeout(timer));
  }

  async function begin(target: string, { folder, install }: SshOptions) {
    // An option's value is joined to its name and the computer comes after
    // "--", so neither can be read as an option of its own.
    const child = await options.start([
      ...(folder ? ["--workspace=" + folder] : []),
      "ssh",
      "--json",
      ...(install ? ["--install"] : []),
      "--",
      target,
    ]);
    const tunnel: Tunnel = { child, status: { target, state: "connecting", step: "check" }, waiting: [], errors: "" };
    tunnels.set(target, tunnel);
    ended.delete(target);
    child.stdin?.on("error", () => {});
    child.stderr?.on("data", (chunk) => {
      tunnel.errors = (tunnel.errors + String(chunk)).slice(-2000);
    });
    if (child.stdout)
      createInterface({ input: child.stdout }).on("line", (line) => {
        const known = readSshLine(line);
        if (known) take(tunnel, known);
      });
    const over = (message?: string) =>
      end(tunnel, {
        target,
        state: "failed",
        code: "failed",
        message: message ?? (tunnel.errors.trim().split("\n").at(-1) || "The SSH connection ended"),
      });
    child.once("error", (error) => over(error.message));
    // "close" follows the last line it printed; "exit" may not.
    child.once("close", () => over());
    say();
    return tunnel;
  }

  /** The computer's server, reached through this computer: the tunnel there
   * is, or a new one. */
  async function open(target: string, input: SshOptions = {}): Promise<SshEndpoint> {
    let tunnel = tunnels.get(target);
    if (!tunnel) {
      let pending = starting.get(target);
      if (!pending) {
        pending = begin(target, input).finally(() => starting.delete(target));
        starting.set(target, pending);
      }
      tunnel = await pending;
    }
    if (tunnel.status.state === "connected" && tunnel.endpoint) return tunnel.endpoint;
    const current = tunnel;
    return new Promise((resolve, reject) => {
      const waiter = {
        resolve: (endpoint: SshEndpoint) => (clearTimeout(timer), resolve(endpoint)),
        reject: (error: Error) => (clearTimeout(timer), reject(error)),
      };
      // The first connection takes as long as it takes: Pengby may be
      // installed on the way. One made again may take hours, so say so.
      const timer = current.endpoint
        ? setTimeout(() => {
            current.waiting = current.waiting.filter((item) => item !== waiter);
            reject(new SshError(current.status.message ?? "The connection was lost and is being made again"));
          }, options.againMs ?? AGAIN_MS)
        : undefined;
      // It ended between the start and here.
      if (tunnels.get(target) !== current) waiter.reject(new SshError(ended.get(target)?.message ?? "Disconnected"));
      else current.waiting.push(waiter);
    });
  }
  return {
    open,
    states,
    /** Closes the tunnel, if there is one. */
    close(target: string) {
      const tunnel = tunnels.get(target);
      if (tunnel) end(tunnel, { target, state: "disconnected" });
    },
    /** The computer is no longer in the list. */
    forget(target: string) {
      this.close(target);
      if (ended.delete(target)) say();
    },
    closeAll() {
      for (const tunnel of tunnels.values()) {
        stop(tunnel.child);
        tunnel.child.kill("SIGTERM");
      }
      tunnels.clear();
    },
  };
}

/** What `pengby ssh --hosts --json` printed. */
export function readSshHosts(output: unknown): SshHost[] {
  if (!Array.isArray(output)) return [];
  return output.filter((item): item is SshHost => typeof (item as SshHost | null)?.alias === "string");
}
