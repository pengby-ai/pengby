import test from "node:test";
import assert from "node:assert/strict";
import type { SshStatus } from "../src/ssh";
import type { DesktopEvent } from "../src/shared";

/** The main process, as far as SSH goes. */
let say: (event: DesktopEvent) => void = () => {};
const asked: string[] = [];
const states = (data: SshStatus[]) => say({ kind: "ssh", data } as DesktopEvent);
Object.assign(globalThis, {
  window: {
    haarness: {
      onEvent: (listener: typeof say) => ((say = listener), () => {}),
      sshStates: async () => [],
      sshDisconnect: async (target: string) => {
        asked.push(target);
        states([{ target, state: "disconnected" }]);
      },
    },
  },
});
const { disconnectSsh, sshLeft, sshStatus } = await import("../src/renderer/ssh-state");

test("a computer is left from the moment it is being disconnected until it is connected again", async () => {
  // Never opened, it may be connected to in the background.
  assert.equal(sshStatus("build-box").state, "disconnected");
  assert.equal(sshLeft("build-box"), false);
  states([{ target: "build-box", state: "connected" }]);
  assert.equal(sshLeft("build-box"), false);

  let away = (_gone: boolean) => {};
  const done = disconnectSsh("build-box", () => new Promise((resolve) => (away = resolve)));
  assert.equal(sshLeft("build-box"), true, "while its chat is being left");
  assert.equal(sshLeft("studio"), false);
  assert.deepEqual(asked, []);
  away(true);
  await done;
  assert.deepEqual(asked, ["build-box"]);
  assert.equal(sshLeft("build-box"), true);

  states([{ target: "build-box", state: "connecting" }]);
  assert.equal(sshLeft("build-box"), false);
  states([{ target: "build-box", state: "failed" }]);
  assert.equal(sshLeft("build-box"), false);
});

test("a computer whose chat could not be left stays connected", async () => {
  states([{ target: "build-box", state: "connected" }]);
  asked.length = 0;
  await disconnectSsh("build-box", async () => false);
  assert.deepEqual(asked, []);
  assert.equal(sshLeft("build-box"), false);
  await assert.rejects(disconnectSsh("build-box", () => Promise.reject(new Error("busy"))), /busy/);
  assert.equal(sshLeft("build-box"), false);
});
