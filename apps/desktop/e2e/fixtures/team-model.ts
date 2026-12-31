import { createServer, type Server } from "node:http";

/** One reply of a team's member. */
export interface Step {
  /** Text its chat holds before it says this; until then it says "Noted." and its turn ends. */
  after?: string;
  call?: { name: string; arguments: unknown };
  say?: string;
  /** Settles before the reply comes, so a test can look at a member at work. */
  until?: Promise<unknown>;
  /** Called as the reply goes out. */
  then?: () => void;
}
type Message = { role: string; content?: unknown };
const words = (message?: Message) =>
  typeof message?.content === "string" ? message.content : JSON.stringify(message?.content ?? "");

/**
 * A model that plays every member of a team, each from its own script and told apart by the
 * instructions its chat works under. The chat that leads is `coordinator`. Answers the port.
 */
export async function teamModel(scripts: Record<string, Step[]>): Promise<{ server: Server; port: number }> {
  const left = new Map(Object.entries(scripts).map(([name, steps]) => [name, [...steps]]));
  let calls = 0;
  const server = createServer(async (request, response) => {
    if (request.method === "GET") {
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify({ data: [{ id: "house-1", supported_parameters: ["tools"] }] }));
      return;
    }
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(Buffer.from(chunk));
    const messages: Message[] = JSON.parse(Buffer.concat(chunks).toString()).messages;
    const all = messages.map(words).join("\n");
    const who = /You are `([a-z0-9-]+)`, one of a team of agents/.exec(all)?.[1] ?? "coordinator";
    const send = (delta: unknown, finish: string | null = null) =>
      response.write("data: " + JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] }) + "\n\n");
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    if (all.includes("Write a title")) {
      send({ content: "Passkey sign-in" });
      send({}, "stop");
    } else {
      const script = left.get(who);
      const step = script?.length && all.includes(script[0].after ?? "") ? script.shift() : undefined;
      if (step?.until) await Promise.race([step.until, new Promise((gone) => response.once("close", gone))]);
      if (response.destroyed) return;
      step?.then?.();
      if (step?.call) {
        send({
          tool_calls: [
            { index: 0, id: `call-${calls++}`, type: "function", function: { name: step.call.name, arguments: JSON.stringify(step.call.arguments) } },
          ],
        });
        send({}, "tool_calls");
      } else {
        send({ content: step?.say ?? "Noted." });
        send({}, "stop");
      }
    }
    response.end("data: [DONE]\n\n");
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("The team's model has no port");
  return { server, port: address.port };
}

/** A gate a test opens. */
export function gate() {
  let open!: () => void;
  const opened = new Promise<void>((done) => (open = done));
  return { opened, open };
}
