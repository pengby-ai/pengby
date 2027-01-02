import assert from "node:assert/strict";
import { connect, createServer } from "node:net";
import { EventEmitter } from "node:events";
import test from "node:test";
import { createLoopbackCheck, loopbackMessage, probeLoopback, type LoopbackNet, type LoopbackProblem } from "../src/main/loopback";
import { errorText } from "../src/renderer/error-text";

/** The real thing with its connection replaced by one that ends as told. */
const net = (outcome: string | undefined): LoopbackNet => ({
  createServer,
  connect: (() => {
    const socket = Object.assign(new EventEmitter(), { destroy() {} });
    if (outcome) queueMicrotask(() => socket.emit("error", Object.assign(new Error(outcome), { code: outcome })));
    return socket;
  }) as unknown as typeof connect,
});

test("a computer that reaches itself passes at once", async () => {
  const started = Date.now();
  assert.equal(await probeLoopback(), undefined);
  assert.ok(Date.now() - started < 1900);
});

test("running out of local ports is told from a blocked loopback", async () => {
  assert.equal(await probeLoopback(500, net("EADDRNOTAVAIL")), "ports");
  assert.equal(await probeLoopback(500, net("EHOSTUNREACH")), "blocked");
  assert.equal(await probeLoopback(500, net("ECONNREFUSED")), "blocked");
});

test("no port to listen on is found before any connection", async () => {
  const listening = {
    createServer: (() =>
      Object.assign(new EventEmitter(), {
        listen(this: EventEmitter) {
          queueMicrotask(() => this.emit("error", Object.assign(new Error("none"), { code: "EADDRNOTAVAIL" })));
        },
        close() {},
        address: () => null,
      })) as unknown as typeof createServer,
    connect,
  };
  assert.equal(await probeLoopback(500, listening), "ports");
});

test("silence is a blocked loopback, unless the computer was too busy to tell", async () => {
  assert.equal(await probeLoopback(40, net(undefined), () => 0), "blocked");
  let now = 0;
  assert.equal(await probeLoopback(40, net(undefined), () => (now += 5000)), undefined);
});

test("an error that says nothing about loopback lets the start go on", async () => {
  assert.equal(await probeLoopback(500, net("EMFILE")), undefined);
});

test("each problem reads as a title and what to do", () => {
  for (const message of Object.values(loopbackMessage)) {
    const read = errorText(new Error(message));
    assert.ok(read.known && read.title, message);
    assert.equal(`${read.title}. ${read.message}`, message);
  }
});

test("a computer that reached itself is looked at again only when in doubt", async () => {
  let looks = 0;
  let problem: LoopbackProblem | undefined;
  const check = createLoopbackCheck(async () => (looks++, problem));
  await check.ensure();
  await check.ensure();
  assert.equal(looks, 1);
  // A failure is looked into at once, and named after its cause if it has one.
  const failure = new Error("no server");
  await assert.rejects(check.explain(failure), failure);
  assert.equal(looks, 2);
  problem = "blocked";
  await assert.rejects(check.explain(failure), { message: loopbackMessage.blocked });
  // A problem is never remembered: turning the VPN off is enough.
  await assert.rejects(check.ensure(), { message: loopbackMessage.blocked });
  problem = undefined;
  await check.ensure();
  assert.equal(looks, 5);
  check.doubt();
  await check.ensure();
  assert.equal(looks, 6);
});
