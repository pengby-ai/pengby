/** A Pengby server for tests: the routes the extension uses, and an event stream the test writes to. */

import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";

export interface Request {
  method: string;
  path: string;
  body: Record<string, unknown>;
}

export class FakeServer {
  readonly token = "secret-token";
  readonly requests: Request[] = [];
  /** Answers by `METHOD /path`; a function gets the request. */
  readonly routes = new Map<string, unknown>();
  readonly streams = new Set<ServerResponse>();
  private readonly server = createServer((request, response) => void this.handle(request, response));
  private event = 0;
  instance = "instance-1";
  capabilities: string[] = [];

  constructor(readonly workspace: string) {
    this.routes.set("GET /v1/info", () => ({
      name: "Pengby",
      version: "0.1.30",
      schemaVersion: "1",
      capabilities: this.capabilities,
      serverInstanceId: this.instance,
      eventCursor: this.event,
      workspace,
    }));
    for (const list of ["permissions", "questions", "threads"]) this.routes.set(`GET /v1/${list}`, []);
  }

  async start(): Promise<this> {
    await new Promise<void>((resolve) => this.server.listen(0, "127.0.0.1", resolve));
    return this;
  }

  get url(): string {
    return `http://127.0.0.1:${(this.server.address() as AddressInfo).port}`;
  }

  async stop(): Promise<void> {
    this.server.closeAllConnections();
    await new Promise((resolve) => this.server.close(resolve));
  }

  async [Symbol.asyncDispose](): Promise<void> {
    if (this.server.listening) await this.stop();
  }

  /** The chat `id` with its items, and no turn. */
  chat(id: string, items: unknown[] = [], turn: unknown = null, more: Record<string, unknown> = {}): void {
    this.routes.set(`GET /v1/threads/${id}`, { id, title: `Chat ${id}`, model: "a/model", archived: false, updatedAt: "2026-12-31T00:00:00Z", ...more });
    this.routes.set(`GET /v1/threads/${id}/items`, items);
    this.routes.set(`GET /v1/threads/${id}/active`, turn);
  }

  emit(type: string, threadId: string, payload: unknown, extra: Record<string, unknown> = {}): void {
    this.event += 1;
    const event = {
      eventId: this.event,
      type,
      threadId,
      rootThreadId: threadId,
      serverInstanceId: this.instance,
      schemaVersion: "1",
      createdAt: "2026-12-31T00:00:00Z",
      payload,
      ...extra,
    };
    for (const stream of this.streams) stream.write(`id: ${event.eventId}\nevent: ${type}\ndata: ${JSON.stringify(event)}\n\n`);
  }

  resync(): void {
    for (const stream of this.streams) stream.end(`event: resync_required\ndata: {"schemaVersion":"1","type":"resync_required"}\n\n`);
  }

  sent(method: string, path: string): Request[] {
    return this.requests.filter((request) => request.method === method && request.path === path);
  }

  private async handle(request: IncomingMessage, response: ServerResponse): Promise<void> {
    if (request.headers.authorization !== `Bearer ${this.token}`) {
      response.writeHead(401).end("{}");
      return;
    }
    const path = new URL(request.url!, "http://localhost").pathname;
    let text = "";
    for await (const chunk of request) text += chunk;
    const seen: Request = { method: request.method!, path, body: text ? JSON.parse(text) : {} };
    this.requests.push(seen);
    if (path === "/v1/events") {
      response.writeHead(200, { "Content-Type": "text/event-stream" });
      response.write(": hello\n\n");
      this.streams.add(response);
      response.on("close", () => this.streams.delete(response));
      return;
    }
    const route = this.routes.get(`${seen.method} ${path}`);
    if (route === undefined) {
      response.writeHead(404, { "Content-Type": "application/json" }).end(JSON.stringify({ error: { code: "not_found", message: "not found" } }));
      return;
    }
    const answer = typeof route === "function" ? await (route as (request: Request) => unknown)(seen) : route;
    const [status, body] = Array.isArray(answer) && typeof answer[0] === "number" ? answer : [200, answer];
    response.writeHead(status as number, { "Content-Type": "application/json" }).end(body === undefined ? "" : JSON.stringify(body));
  }
}

export async function until(check: () => unknown, what = "the condition"): Promise<void> {
  const end = Date.now() + 10_000;
  while (!check()) {
    if (Date.now() > end) throw new Error(`Waited too long for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}
