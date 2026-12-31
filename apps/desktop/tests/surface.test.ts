import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { createServer, type IncomingHttpHeaders } from "node:http";
import type { AddressInfo } from "node:net";
import { Pengby } from "@haarness/sdk";
import { surfaceFetch } from "../src/main/surface";

/** Sends one request through the wrapper and gives what it passed on. */
async function passed(input: Parameters<typeof fetch>[0], init?: RequestInit) {
  let seen: RequestInit | undefined;
  const send = surfaceFetch((async (_input: unknown, given?: RequestInit) => {
    seen = given;
    return new Response("{}");
  }) as typeof fetch);
  await send(input, init);
  return { init: seen!, headers: Object.fromEntries(new Headers(seen!.headers)) };
}

test("a request says it comes from Desktop and keeps its own headers", async () => {
  const signal = new AbortController().signal;
  const own = { Authorization: "Bearer secret", "Content-Type": "application/json", "Last-Event-ID": "7" };
  const expected = {
    authorization: "Bearer secret",
    "content-type": "application/json",
    "last-event-id": "7",
    "x-pengby-surface": "desktop",
  };
  const url = "http://127.0.0.1:1/v1/threads/chat/turns";
  for (const headers of [own, new Headers(own), Object.entries(own) as [string, string][]]) {
    const sent = await passed(url, { method: "POST", body: "{}", signal, redirect: "error", headers });
    assert.deepEqual(sent.headers, expected);
    assert.equal(sent.init.method, "POST");
    assert.equal(sent.init.body, "{}");
    assert.equal(sent.init.signal, signal);
    assert.equal(sent.init.redirect, "error");
  }
  assert.deepEqual(own, { Authorization: "Bearer secret", "Content-Type": "application/json", "Last-Event-ID": "7" });
  // A Request's own headers stay, unless `init` replaces them as `fetch` has it.
  const request = new Request(url, { headers: own });
  assert.deepEqual((await passed(request)).headers, expected);
  assert.deepEqual((await passed(request, { headers: { Accept: "text/plain" } })).headers, {
    accept: "text/plain",
    "x-pengby-surface": "desktop",
  });
  assert.deepEqual((await passed(url)).headers, { "x-pengby-surface": "desktop" });
});

test("an SDK client's turns, messages and commands reach the server as Desktop's", async () => {
  const seen: { url: string; headers: IncomingHttpHeaders }[] = [];
  const server = createServer((request, response) => {
    request.resume();
    seen.push({ url: request.url!, headers: request.headers });
    response.setHeader("content-type", "application/json");
    response.end("{}");
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const client = new Pengby({
    baseUrl: `http://127.0.0.1:${(server.address() as AddressInfo).port}`,
    auth: { type: "bearer", token: "secret" },
    fetch: surfaceFetch(),
  });
  try {
    const requestId = "019a7c4e-0000-7000-8000-000000000001";
    await client.startTurn("chat", { requestId, text: "hi" });
    await client.queueInput("chat", { requestId, text: "hi" });
    await client.executeCommand("chat", { requestId, name: "review" });
    assert.equal(seen.length, 3);
    for (const { url, headers } of seen) {
      assert.equal(headers["x-pengby-surface"], "desktop", url);
      assert.equal(headers.authorization, "Bearer secret", url);
      assert.equal(headers["content-type"], "application/json", url);
    }
  } finally {
    client.close();
    server.close();
  }
});

test("every client Desktop makes of a Pengby server sends through the wrapper", () => {
  const folder = new URL("../src/main/", import.meta.url);
  let clients = 0;
  for (const name of readdirSync(folder)) {
    if (!name.endsWith(".ts")) continue;
    const source = readFileSync(new URL(name, folder), "utf8");
    for (const made of source.split("new Pengby(").slice(1)) {
      clients += 1;
      assert.match(made.slice(0, made.indexOf(");")), /fetch: surfaceFetch\(/, name);
    }
  }
  assert.ok(clients >= 5, `${clients} clients found`);
});
