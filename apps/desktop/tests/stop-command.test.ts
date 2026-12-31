import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { EventEmitter, once } from "node:events";
import { stopCommand, type StopSystem } from "../src/main/stop-command";

/** A running program with this pid, and how often it was stopped by itself. */
function program() {
  const child = {
    pid: 4321 as number | undefined,
    exitCode: null as number | null,
    signalCode: null,
    alone: 0,
    kill() {
      child.alone += 1;
      return true;
    },
  };
  return child;
}

/** A system that notes what it is asked and lets the test answer. */
function system(platform: NodeJS.Platform, kill: StopSystem["kill"] = () => {}) {
  const spawned: unknown[][] = [];
  const signals: unknown[][] = [];
  const stopping = new EventEmitter();
  const calls: StopSystem = {
    platform,
    kill: (...call) => {
      signals.push(call);
      kill(...call);
    },
    spawn: (...call) => {
      spawned.push(call);
      return stopping;
    },
  };
  return { calls, spawned, signals, stopping };
}

test("on Windows a program is stopped with its whole tree and no window", () => {
  const child = program();
  const { calls, spawned, signals, stopping } = system("win32");
  stopCommand(child, calls);
  assert.deepEqual(spawned, [["taskkill", ["/T", "/F", "/PID", "4321"], { windowsHide: true, stdio: "ignore" }]]);
  stopping.emit("exit", 0);
  assert.equal(child.alone, 0);
  assert.deepEqual(signals, []);
});

test("on Windows the program alone is stopped when its tree can't be", () => {
  for (const [event, value] of [
    ["error", new Error("ENOENT")],
    ["exit", 1],
  ] as const) {
    const child = program();
    const { calls, stopping } = system("win32");
    stopCommand(child, calls);
    stopping.emit(event, value);
    assert.equal(child.alone, 1, event);
  }
  // It ended meanwhile: nothing is left to stop.
  const child = program();
  const { calls, stopping } = system("win32");
  stopCommand(child, calls);
  child.exitCode = 1;
  stopping.emit("exit", 128);
  assert.equal(child.alone, 0);
});

test("elsewhere a program's group is stopped, or it alone when there is none", () => {
  const child = program();
  const { calls, spawned, signals } = system("darwin");
  stopCommand(child, calls);
  assert.deepEqual(signals, [[-4321, "SIGTERM"]]);
  assert.equal(child.alone, 0);
  const lone = program();
  stopCommand(
    lone,
    system("linux", () => {
      throw new Error("ESRCH");
    }).calls,
  );
  assert.equal(lone.alone, 1);
  assert.deepEqual(spawned, []);
});

test("a program that never started or has ended is left alone", () => {
  for (const platform of ["win32", "darwin"] as const) {
    const ended = { ...program(), exitCode: 0 };
    const { calls, spawned, signals } = system(platform);
    stopCommand(ended, calls);
    const unstarted = program();
    unstarted.pid = undefined;
    stopCommand(unstarted, calls);
    assert.deepEqual([spawned, signals, ended.alone, unstarted.alone], [[], [], 0, 1], platform);
  }
});

test("a running program and what it started both end", async () => {
  // The program starts another, prints its pid and waits.
  const script =
    "const { spawn } = require('node:child_process'); const inner = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' }); console.log(inner.pid); setInterval(() => {}, 1000);";
  const child = spawn(process.execPath, ["-e", script], {
    stdio: ["ignore", "pipe", "inherit"],
    windowsHide: true,
    detached: process.platform !== "win32",
  });
  const [printed] = await once(child.stdout, "data");
  const inner = Number(String(printed));
  assert.ok(inner > 0);
  stopCommand(child);
  await once(child, "exit");
  const gone = () => {
    try {
      process.kill(inner, 0);
      return false;
    } catch {
      return true;
    }
  };
  for (let tries = 0; tries < 100 && !gone(); tries += 1) await new Promise((resolve) => setTimeout(resolve, 50));
  assert.ok(gone(), "what the program started still runs");
});
