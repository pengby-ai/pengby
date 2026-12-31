import { randomUUID } from "node:crypto";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { WebSocketServer, type WebSocket } from "ws";

const account = "00000000-0000-4000-8000-00000000d001";

/** A Pengby Cloud for tests: accounts, registrations and the relay, as far as
 * a connector needs them. It knows a computer is reachable only while its
 * connector holds the relay. */
export async function playCloud() {
  const links = new Map<string, WebSocket>();
  const chats = new Map<string, { host: string; title: string }>();
  let opened = 0;
  const json = (response: ServerResponse, status: number, body?: unknown) => {
    response.writeHead(status, { "Content-Type": "application/json" });
    response.end(body === undefined ? undefined : JSON.stringify(body));
  };
  const server = createServer(async (request: IncomingMessage, response: ServerResponse) => {
    const path = new URL(request.url!, "http://cloud").pathname;
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(Buffer.from(chunk));
    const body = chunks.length && request.headers["content-type"]?.includes("json") ? JSON.parse(Buffer.concat(chunks).toString()) : {};
    if (path === "/oauth/token") return json(response, 200, { access_token: "renewed", refresh_token: "again", expires_in: 3600 });
    if (path === "/api/v1/me")
      return json(response, 200, {
        user: { id: "u1", displayName: "Sharing test", email: "sharing@fixture.invalid" },
        accounts: [{ id: account, name: "Sharing test", role: "owner", kind: "personal" }],
        defaultAccountId: account,
      });
    if (path === "/api/v1/remote-hosts" && request.method === "POST") return json(response, 200, { id: body.id });
    const publish = /^\/api\/v1\/remote-hosts\/([^/]+)\/sessions$/.exec(path);
    if (publish) {
      const known = [...chats].find(([, chat]) => chat.host === publish[1]);
      const id = known?.[0] ?? randomUUID();
      chats.set(id, { host: publish[1], title: body.title });
      return json(response, 200, { id, title: body.title });
    }
    const item = /^\/api\/v1\/remote-(hosts|sessions)\/([^/]+)$/.exec(path);
    if (item && request.method === "DELETE") {
      if (item[1] === "sessions") chats.delete(item[2]);
      return json(response, 204);
    }
    if (item?.[1] === "hosts") return json(response, 200, { id: item[2], connected: links.has(item[2]) });
    if (item) {
      const chat = chats.get(item[2]);
      return chat ? json(response, 200, { id: item[2], connected: links.has(chat.host) }) : json(response, 404, {});
    }
    json(response, 404, { error: { code: "not_found", message: "Not found" } });
  });
  const sockets = new WebSocketServer({ noServer: true });
  server.on("upgrade", (request, socket, head) => {
    const host = /^\/api\/v1\/remote-hosts\/([^/]+)\/connect$/.exec(request.url ?? "")?.[1];
    if (!host) return socket.destroy();
    sockets.handleUpgrade(request, socket, head, (link) => {
      opened++;
      links.set(host, link);
      link.on("close", () => links.get(host) === link && links.delete(host));
      link.on("error", () => {});
      link.send(JSON.stringify({ type: "ready", version: 1 }));
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return {
    url: `http://127.0.0.1:${(server.address() as { port: number }).port}`,
    /** How many connectors hold the relay now, and how many ever did. */
    links: () => links.size,
    opened: () => opened,
    close: () => {
      for (const link of links.values()) link.terminate();
      server.closeAllConnections();
      server.close();
    },
  };
}
