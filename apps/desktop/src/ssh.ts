/** Computers reached over SSH: what both the main process and the window need
 * to know of one. The tunnel itself is held by `main/ssh.ts`. */

export type SshStep = "check" | "install" | "start" | "tunnel";
/** Why there is no connection, in `pengby ssh`'s words. */
export type SshFailure =
  | "not-installed"
  | "unreachable"
  | "auth"
  | "host-key"
  | "no-folder"
  | "invalid-target"
  | "no-ssh"
  | "failed";
export interface SshStatus {
  target: string;
  state: "connecting" | "connected" | "reconnecting" | "failed" | "disconnected";
  step?: SshStep;
  code?: SshFailure;
  message?: string;
  /** The line that installs Pengby there, with `not-installed`. */
  install?: string;
}
/** A Host of ~/.ssh/config. */
export interface SshHost {
  alias: string;
  hostname?: string | null;
  user?: string | null;
  port?: number | null;
}

export const sshServerId = (target: string) => "ssh:" + target;
export const sshLocationId = (target: string, workspace?: string) =>
  sshServerId(target) + (workspace ? "/workspaces/" + encodeURIComponent(workspace) : "");

/** What was typed, when it can name a computer: a Host, a host name or an
 * address, with `user@` before it and `:port` after it where needed, or the
 * `ssh` line someone would run. `pengby ssh` reads it more closely; what
 * could be an option or hold two words never gets there. */
export function sshTarget(typed: string) {
  const target = typed.trim().replace(/^ssh\s+(?=[^-\s]\S*$)/, "");
  return target.length <= 255 && /^(?:ssh:\/\/)?[\w.[:][\w.@%:[\]+-]*$/.test(target) ? target : undefined;
}

/** `me@10.0.0.5:2222`, for the line under a host's name; nothing when the
 * name is all there is to say. */
export function sshPlace(host: SshHost) {
  const place = host.hostname || host.alias;
  const whole = (host.user ? host.user + "@" : "") + place + (host.port && host.port !== 22 ? ":" + host.port : "");
  return whole === host.alias ? "" : whole;
}

/** The hosts that go with what is typed so far: those that begin with it
 * first, then those that only hold it somewhere. */
export function matchingHosts(hosts: readonly SshHost[], typed: string, most = 6) {
  const word = typed.trim().toLowerCase();
  const at = (host: SshHost) => {
    if (!word) return 0;
    if (host.alias.toLowerCase().startsWith(word)) return 0;
    return host.alias.toLowerCase().includes(word) || sshPlace(host).toLowerCase().includes(word) ? 1 : -1;
  };
  if (hosts.some((host) => host.alias.toLowerCase() === word)) return [];
  return [0, 1].flatMap((rank) => hosts.filter((host) => at(host) === rank)).slice(0, most);
}

const steps = new Set(["check", "install", "start", "tunnel"]);
const failures = new Set(["not-installed", "unreachable", "auth", "host-key", "no-folder", "invalid-target", "no-ssh", "failed"]);
const text = (value: unknown) => (typeof value === "string" && value ? value : undefined);

export type SshLine =
  | { state: "connecting"; step?: SshStep }
  | { state: "connected"; url: string; token: string; workspace: string; version?: string }
  | { state: "reconnecting"; message?: string }
  | { state: "failed"; code: SshFailure; message: string; install?: string };

/** One line of `pengby ssh --json`; nothing for one this version does not
 * know, which a later one may print. */
export function readSshLine(line: string): SshLine | undefined {
  let value: Record<string, unknown>;
  try {
    value = JSON.parse(line);
  } catch {
    return;
  }
  if (!value || typeof value !== "object") return;
  switch (value.state) {
    case "connecting":
      return { state: "connecting", ...(steps.has(value.step as string) ? { step: value.step as SshStep } : {}) };
    case "connected": {
      const url = text(value.url), token = text(value.token), workspace = text(value.workspace);
      // The far end is only ever reached through this computer's own port.
      if (!url || !token || !workspace || !/^http:\/\/127\.0\.0\.1:\d+\/?$/.test(url)) return;
      return { state: "connected", url, token, workspace, version: text(value.version) };
    }
    case "reconnecting":
      return { state: "reconnecting", message: text(value.message) };
    case "failed":
      return {
        state: "failed",
        code: failures.has(value.code as string) ? (value.code as SshFailure) : "failed",
        message: text(value.message) ?? "The SSH connection failed",
        ...(text(value.install) ? { install: text(value.install) } : {}),
      };
  }
}
