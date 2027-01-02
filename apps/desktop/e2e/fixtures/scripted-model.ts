import { createServer, type Server } from "node:http";

/** One thing the model does when the latest message says `when`. */
export interface Line {
  when: RegExp;
  /** The tool it calls first, if any. */
  call?: { name: string; arguments: unknown };
  /** Or several tools, one after the other: each once, counted from the first message this answers. */
  calls?: { name: string; arguments: unknown }[];
  /** Or several at once, in one reply. */
  together?: { name: string; arguments: unknown }[];
  /** What it says, after the tool if it calls one. */
  say: string;
  title?: string;
  /** Says it in this many characters at a time, `every` milliseconds apart. */
  pace?: { characters: number; every: number };
  /** Waits for this before it says anything, so a test can look at a chat that is working. */
  until?: () => Promise<unknown>;
}
type Message = { role: string; content?: unknown };
const words = (message?: Message) =>
  typeof message?.content === "string" ? message.content : JSON.stringify(message?.content ?? "");

/**
 * A model that plays a script, for the chats a test means to read like chats:
 * the OpenAI chat protocol on a port of this computer. Answers the port, and
 * in `asked` what each request held, oldest first.
 * `more` are ids it lists beside its own, which play the same script.
 */
export async function scriptedModel(lines: Line[], more: string[] = []): Promise<{ server: Server; port: number; asked: string[] }> {
  const asked: string[] = [];
  const server = createServer(async (request, response) => {
    if (request.method === "GET") {
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify({ data: ["house-1", ...more].map((id) => ({ id, supported_parameters: ["tools"] })) }));
      return;
    }
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(Buffer.from(chunk));
    const messages: Message[] = JSON.parse(Buffer.concat(chunks).toString()).messages;
    asked.push(messages.map(words).join("\n"));
    const latest = messages.findLastIndex((message) => message.role === "user" && lines.some((line) => line.when.test(words(message))));
    const line = lines.find((item) => item.when.test(words(messages[latest])));
    const titling = messages.some((message) => words(message).includes("Write a title"));
    const called = messages.slice(latest + 1).some((message) => message.role === "tool");
    const first = messages.findIndex((message) => message.role === "user" && line?.when.test(words(message)));
    const done = messages.slice(first + 1).filter((message) => message.role === "tool").length;
    const next = line?.calls ? line.calls[done] : called ? undefined : line?.call;
    const calls = next ? [next] : called ? [] : (line?.together ?? []);
    const send = (delta: unknown, finish: string | null = null) =>
      response.write("data: " + JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] }) + "\n\n");
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    if (calls.length && !titling) {
      send({
        tool_calls: calls.map((call, index) => ({
          index, id: "call-" + messages.length + (index ? "-" + index : ""), type: "function",
          function: { name: call.name, arguments: JSON.stringify(call.arguments) },
        })),
      });
      send({}, "tool_calls");
    } else {
      const text = titling ? (line?.title ?? "A chat") : (line?.say ?? "Done.");
      if (!titling) await line?.until?.();
      const step = (!titling && line?.pace?.characters) || text.length;
      for (let at = 0; at < text.length && !response.destroyed; at += step) {
        if (at) await new Promise((done) => setTimeout(done, line!.pace!.every));
        send({ content: text.slice(at, at + step) });
      }
      send({}, "stop");
    }
    response.end("data: [DONE]\n\n");
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("The scripted model has no port");
  return { server, port: address.port, asked };
}
