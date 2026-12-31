import assert from "node:assert/strict";
import { connect, createServer } from "node:net";
import { EventEmitter } from "node:events";
import test from "node:test";
import { loopbackMessage, probeLoopback, type LoopbackNet } from "../src/main/loopback";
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
