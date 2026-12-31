import type * as T from "@haarness/sdk";
import { plainMessage } from "./prompt-context";
import { presentationMarkdown, presented } from "./presentation";

/** The headings and notes a chat written as Markdown needs, in the reader's language. */
export interface ExportWords {
  you: string;
  agent: string;
  exported: (date: string) => string;
  tool: (name: string) => string;
  failed: (name: string) => string;
  attachments: (count: number) => string;
  plan: string;
  summary: string;
  subagent: (title: string) => string;
}

/** A fence longer than any run of backticks inside it. */
export function fenced(text: string, language = "") {
  const longest = Math.max(2, ...[...text.matchAll(/`+/g)].map((run) => run[0].length));
  const fence = "`".repeat(longest + 1);
  return `${fence}${language}\n${text.replace(/\n+$/, "")}\n${fence}`;
}

const oneLine = (text: string) => text.replace(/\s+/g, " ").trim();

/** One chat's messages in order; what its tools did too when `tools` is set. */
function messages(entry: T.SessionArchiveThread, words: ExportWords, tools: boolean, level: number) {
  const out: string[] = [];
  const heading = "#".repeat(level);
  let speaker = "";
  const say = (who: string) => {
    if (speaker !== who) out.push(`${heading} ${who}`);
    speaker = who;
  };
  // A plan or a report was written for the person, so it is no tool's noise.
  const results = new Map(entry.items.flatMap(({ data }) => (data.type === "tool_result" ? [[data.call_id, data]] : [])));
  const shown = (data: { type: string; name?: string; call_id?: string; arguments?: unknown }) =>
    data.name === "present" ? presented(data.arguments, results.get(data.call_id ?? "")) : undefined;
  const drawn = new Set<string>();
  for (const { data } of [...entry.items].sort((a, b) => a.sequence - b.sequence)) {
    if (data.type === "user_message") {
      // Messages the server wrote itself (a hook's, a background result's) are nobody's words.
      if (data.synthetic) continue;
      say(words.you);
      const text = data.command_line?.trim() || plainMessage(data.text).trim();
      if (text) out.push(text);
      if (data.attachments?.length) out.push(`_${words.attachments(data.attachments.length)}_`);
    } else if (data.type === "assistant_message") {
      if (!data.text.trim()) continue;
      say(words.agent);
      out.push(data.text.trim());
    } else if (data.type === "plan") {
      say(words.agent);
      out.push(`**${words.plan}**`, data.markdown.trim());
    } else if (data.type === "error") {
      out.push(`> ${oneLine(data.message)}`);
    } else if (data.type === "compaction" && tools) {
      out.push(`_${words.summary}_`, data.summary.trim());
    } else if (data.type === "tool_call" && shown(data)) {
      drawn.add(data.call_id);
      say(words.agent);
      out.push(presentationMarkdown(shown(data)!));
    } else if (data.type === "tool_result" && drawn.has(data.call_id)) {
      continue;
    } else if (tools && data.type === "tool_call") {
      say(words.agent);
      out.push(`**${words.tool(data.name)}**`, fenced(JSON.stringify(data.arguments ?? {}, null, 2), "json"));
    } else if (tools && data.type === "tool_result") {
      if (data.is_error) out.push(`**${words.failed(data.name)}**`);
      if (data.output.trim()) out.push(fenced(data.output));
    }
  }
  return out;
}

/** A chat and, with its tools, the agents it started, as one Markdown document. */
export function chatMarkdown(archive: T.SessionArchive, words: ExportWords, options: { tools: boolean; date: string }) {
  const root = archive.threads.find((entry) => entry.thread.id === archive.rootThreadId) ?? archive.threads[0];
  if (!root) return "";
  const parts = [`# ${oneLine(root.thread.title ?? "")}`, `_${words.exported(options.date)}_`, ...messages(root, words, options.tools, 2)];
  if (options.tools)
    for (const entry of archive.threads)
      if (entry !== root)
        parts.push("---", `## ${words.subagent(oneLine(entry.thread.title ?? ""))}`, ...messages(entry, words, true, 3));
  return parts.join("\n\n") + "\n";
}

/** A file name from a chat's title: readable, and fine on every system. */
export function exportName(title: string, extension: string) {
  const name = title
    .normalize("NFC")
    .replace(/[\u0000-\u001f<>:"/\\|?*]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 80)
    .replace(/^\.+|[. ]+$/g, "");
  return `${name || "chat"}.${extension}`;
}

/** "0.8 kB", "48 kB", "2.4 MB". */
export function sizeText(bytes: number, locale: string) {
  const [unit, value] =
    bytes < 1e6 ? (["kilobyte", Math.max(0.1, bytes / 1e3)] as const) : (["megabyte", bytes / 1e6] as const);
  return new Intl.NumberFormat(locale, {
    style: "unit",
    unit,
    unitDisplay: "short",
    maximumFractionDigits: value < 10 ? 1 : 0,
  }).format(value);
}
