import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import test from "node:test";
import type { ChildProcess } from "node:child_process";
import { createSshTunnels, readSshHosts, SshError } from "../src/main/ssh";
import { matchingHosts, readSshLine, sshLocationId, sshPlace, sshTarget, type SshStatus } from "../src/ssh";

test("only what can name a computer is taken as one", () => {
  for (const [typed, target] of [
    ["build-box", "build-box"],
    ["  me@build-box ", "me@build-box"],
    ["me@10.0.0.5:2222", "me@10.0.0.5:2222"],
    ["ssh me@build-box", "me@build-box"],
    ["ssh://me@build-box:22", "ssh://me@build-box:22"],
    ["me@[fe80::1%en0]:22", "me@[fe80::1%en0]:22"],
  ])
    assert.equal(sshTarget(typed), target, typed);
  // Options, a second word and anything a shell would act on.
  for (const typed of ["", "-oProxyCommand=sh", "ssh -p 22 box", "box; rm x", "box $(id)", "a b", "`id`", "box|sh", "@box", "x".repeat(256)])
    assert.equal(sshTarget(typed), undefined, typed);
});

test("hosts of the config are offered by what is typed", () => {
  const hosts = [{ alias: "studio", hostname: "studio.local" }, { alias: "build-box", hostname: "10.0.0.5", user: "me", port: 2222 }, { alias: "old-build" }];
  const names = (typed: string) => matchingHosts(hosts, typed).map((host) => host.alias);
  assert.deepEqual(names(""), ["studio", "build-box", "old-build"]);
  assert.deepEqual(names("bu"), ["build-box", "old-build"]);
  assert.deepEqual(names("10.0"), ["build-box"]);
  assert.deepEqual(names("Studio"), [], "typed in full, there is nothing left to offer");
  assert.equal(sshPlace(hosts[1]), "me@10.0.0.5:2222");
  assert.equal(sshPlace(hosts[2]), "");
  assert.deepEqual(readSshHosts([{ alias: "a" }, { name: "b" }, null, "c"]), [{ alias: "a" }]);
  assert.deepEqual(readSshHosts({ alias: "a" }), []);
});

test("a folder there has a place of its own", () => {
  assert.equal(sshLocationId("me@box"), "ssh:me@box");
  assert.equal(sshLocationId("me@box", "a/b"), "ssh:me@box/workspaces/a%2Fb");
});

const CONNECTED = { state: "connected", url: "http://127.0.0.1:4100/", token: "t", workspace: "/home/me/app", version: "1.0.0" };

test("a line of the tunnel is read, and one this version does not know is left", () => {
  assert.deepEqual(readSshLine(JSON.stringify(CONNECTED)), CONNECTED);
  assert.deepEqual(readSshLine('{"state":"connecting","step":"later"}'), { state: "connecting" });
  assert.deepEqual(readSshLine('{"state":"failed","code":"new","message":"No"}'), { state: "failed", code: "failed", message: "No" });
  for (const line of ["", "Welcome to box", "null", '{"state":"resting"}', JSON.stringify({ ...CONNECTED, token: "" })])
    assert.equal(readSshLine(line), undefined, line);
  // Reached through this computer's own port, or not at all.
  for (const url of ["http://10.0.0.5:4100", "https://127.0.0.1:4100", "http://127.0.0.1:4100/x", "http://127.0.0.1:41@evil.example"])
    assert.equal(readSshLine(JSON.stringify({ ...CONNECTED, url })), undefined, url);
});

function setup(againMs = 20) {
  const started: { args: string[]; child: ChildProcess; say: (line: object) => Promise<void>; asked: () => boolean; exit: () => void }[] = [];
  const said: SshStatus[][] = [];
  const back: string[] = [];
  const tunnels = createSshTunnels({
    againMs,
    start: async (args) => {
      const child = Object.assign(new EventEmitter(), {
        stdin: new PassThrough(), stdout: new PassThrough(), stderr: new PassThrough(), exitCode: null as number | null, signalCode: null, killed: "",
        kill(signal: string) { child.killed = signal; return true; },
      });
      started.push({
        args,
        child: child as unknown as ChildProcess,
        say: async (line) => {
          child.stdout.write(JSON.stringify(line) + "\n");
          await new Promise((resolve) => setImmediate(resolve));
        },
        asked: () => child.stdin.writableEnded,
        exit: () => { child.exitCode = 1; child.emit("exit"); child.emit("close"); },
      });
      return child as unknown as ChildProcess;
    },
    changed: (all) => said.push(all),
    back: (target, endpoint) => back.push(`${target} ${endpoint.url} ${endpoint.token}`),
  });
  const begun = async (count: number) => {
    while (started.length < count) await new Promise((resolve) => setImmediate(resolve));
    return started[count - 1];
  };
  return { tunnels, started, said, back, begun };
}

test("one tunnel serves everyone who asks for the computer, and nothing typed is an option", async () => {
  const { tunnels, started, begun } = setup();
  const both = Promise.all([tunnels.open("me@box", { folder: "-x y" }), tunnels.open("me@box")]);
  const first = await begun(1);
  assert.deepEqual(first.args, ["--workspace=-x y", "ssh", "--json", "--", "me@box"]);
  await first.say({ state: "connecting", step: "start" });
  assert.deepEqual(tunnels.states(), [{ target: "me@box", state: "connecting", step: "start" }]);
  await first.say(CONNECTED);
  const endpoint = { url: "http://127.0.0.1:4100", token: "t", workspace: "/home/me/app" };
  assert.deepEqual(await both, [endpoint, endpoint]);
  assert.deepEqual(await tunnels.open("me@box"), endpoint);
  assert.equal(started.length, 1);
  tunnels.close("me@box");
  assert.ok(first.asked(), "its input ends, which ends it");
  assert.equal(tunnels.states()[0].state, "disconnected");
  tunnels.forget("me@box");
  assert.deepEqual(tunnels.states(), []);
});

test("a computer without Pengby says how to install it, and is tried anew", async () => {
  const { tunnels, begun } = setup();
  const opening = tunnels.open("box");
  const failure = assert.rejects(opening, (error) => error instanceof SshError && error.message === "Not there");
  await (await begun(1)).say({ state: "failed", code: "not-installed", message: "Not there", install: "curl … | sh" });
  await failure;
  assert.deepEqual(tunnels.states(), [{ target: "box", state: "failed", code: "not-installed", message: "Not there", install: "curl … | sh" }]);
  const again = tunnels.open("box", { install: true });
  const second = await begun(2);
  assert.deepEqual(second.args, ["ssh", "--json", "--install", "--", "box"]);
  await second.say(CONNECTED);
  assert.equal((await again).token, "t");
});

test("a lost connection is told of when it is back, and is waited for only so long", async () => {
  const { tunnels, back, begun } = setup();
  const opening = tunnels.open("box");
  const child = await begun(1);
  await child.say(CONNECTED);
  await opening;
  assert.deepEqual(back, [], "the first connection is nobody's return");
  await child.say({ state: "reconnecting", message: "No route to host" });
  await assert.rejects(tunnels.open("box"), /No route to host/);
  await child.say({ ...CONNECTED, url: "http://127.0.0.1:4200", token: "new" });
  assert.deepEqual(back, ["box http://127.0.0.1:4200 new"]);
  assert.equal((await tunnels.open("box")).token, "new");
  // The program itself ends, with only its last words to go by.
  child.child.stderr!.emit("data", "warning\nout of memory\n");
  child.exit();
  assert.deepEqual(tunnels.states(), [{ target: "box", state: "failed", code: "failed", message: "out of memory" }]);
});

test("every tunnel ends with Desktop", async () => {
  const { tunnels, begun } = setup();
  const opening = tunnels.open("box");
  const child = await begun(1);
  await child.say(CONNECTED);
  await opening;
  tunnels.closeAll();
  assert.ok(child.asked());
  assert.equal((child.child as unknown as { killed: string }).killed, "SIGTERM");
});
