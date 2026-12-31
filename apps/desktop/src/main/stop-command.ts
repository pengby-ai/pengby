import { spawn, type ChildProcess } from "node:child_process";
import type { EventEmitter } from "node:events";

/** What stopping a program needs of the system, so tests can stand in for it. */
export interface StopSystem {
  platform: NodeJS.Platform;
  kill: (pid: number, signal: NodeJS.Signals) => void;
  spawn: (program: string, args: string[], options: { windowsHide: boolean; stdio: "ignore" }) => Pick<EventEmitter, "once">;
}

const system: StopSystem = {
  platform: process.platform,
  kill: (pid, signal) => process.kill(pid, signal),
  spawn: (program, args, options) => spawn(program, args, options),
};

/** Stops a program with everything it started: its process group, or on
 * Windows, which has none, its process tree. Where that can't be done the
 * program alone is stopped. */
export function stopCommand(child: Pick<ChildProcess, "pid" | "exitCode" | "signalCode" | "kill">, { platform, kill, spawn } = system) {
  const running = () => child.exitCode === null && child.signalCode === null;
  if (!running()) return;
  const alone = () => {
    if (running()) child.kill();
  };
  if (!child.pid) return alone();
  try {
    if (platform === "win32") {
      const stopping = spawn("taskkill", ["/T", "/F", "/PID", String(child.pid)], { windowsHide: true, stdio: "ignore" });
      stopping.once("error", alone);
      stopping.once("exit", (code: number | null) => {
        if (code !== 0) alone();
      });
    } else kill(-child.pid, "SIGTERM");
  } catch {
    alone();
  }
}
