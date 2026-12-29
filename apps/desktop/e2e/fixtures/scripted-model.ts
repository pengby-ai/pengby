import { createServer, type Server } from "node:http";

/** One thing the model does when the latest message says `when`. */
export interface Line {
  when: RegExp;
  /** The tool it calls first, if any. */
  call?: { name: string; arguments: unknown };
  /** What it says, after the tool if it calls one. */
  say: string;
  title?: string;
}
type Message = { role: string; content?: unknown };
const words = (message?: Message) =>
  typeof message?.content === "string" ? message.content : JSON.stringify(message?.content ?? "");

/**
 * A model that plays a script, for the chats a test means to read like chats:
 * the OpenAI chat protocol on a port of this computer. Answers the port.
 */
export async function scriptedModel(lines: Line[]): Promise<{ server: Server; port: number }> {
  const server = createServer(async (request, response) => {
    if (request.method === "GET") {
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify({ data: [{ id: "house-1", supported_parameters: ["tools"] }] }));
      return;
    }
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(Buffer.from(chunk));
    const messages: Message[] = JSON.parse(Buffer.concat(chunks).toString()).messages;
    const latest = messages.findLastIndex((message) => message.role === "user" && lines.some((line) => line.when.test(words(message))));
    const line = lines.find((item) => item.when.test(words(messages[latest])));
    const titling = messages.some((message) => words(message).includes("Write a title"));
    const called = messages.slice(latest + 1).some((message) => message.role === "tool");
    const send = (delta: unknown, finish: string | null = null) =>
      response.write("data: " + JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] }) + "\n\n");
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    if (line?.call && !titling && !called) {
      send({
        tool_calls: [{ index: 0, id: "call-" + messages.length, type: "function", function: { name: line.call.name, arguments: JSON.stringify(line.call.arguments) } }],
      });
      send({}, "tool_calls");
    } else {
      send({ content: titling ? (line?.title ?? "A chat") : (line?.say ?? "Done.") });
      send({}, "stop");
    }
    response.end("data: [DONE]\n\n");
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("The scripted model has no port");
  return { server, port: address.port };
}
