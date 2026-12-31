import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { open, readdir, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, join } from "node:path";
import { createInterface } from "node:readline";
import type { SessionArchive } from "@haarness/sdk";
import type { ClaudeChat } from "../shared";

/**
 * Reads the chats Claude Code keeps on this computer and turns one into an
 * archive a Pengby server can take in. Everything here only reads: its files
 * are opened for reading, one at a time, and nothing is written near them.
 *
 * Claude Code keeps a folder for each project folder it worked in, and in it
 * a file for each chat: one JSON record on each line. A record names the one
 * before it, so a chat that went back to an earlier message has branches;
 * the branch it ended on is the chat.
 */

/** Its settings folder, where Claude Code itself looks for it. */
export const claudeProjects = (env: NodeJS.ProcessEnv = process.env, home = homedir()) =>
  join(env.CLAUDE_CONFIG_DIR || join(home, ".claude"), "projects");

type Json = Record<string, unknown>;
interface Block {
  type?: string;
  text?: unknown;
  thinking?: unknown;
  id?: unknown;
  name?: unknown;
  input?: unknown;
  tool_use_id?: unknown;
  content?: unknown;
  is_error?: unknown;
  source?: { type?: unknown; media_type?: unknown; data?: unknown };
}
interface Entry {
  type: string;
  uuid?: string;
  parent?: string | null;
  time?: string;
  /** Not something the person wrote: Claude Code's own note to the model. */
  meta: boolean;
  summary: boolean;
  boundary: boolean;
  message?: { id?: string; model?: string; blocks: Block[] };
}

const string = (value: unknown) => (typeof value === "string" ? value : undefined);
function parsed(line: string): Json | undefined {
  try {
    const value: unknown = JSON.parse(line);
    return value && typeof value === "object" && !Array.isArray(value) ? (value as Json) : undefined;
  } catch {
    // A chat still being written can end in half a line.
    return undefined;
  }
}
function entryOf(record: Json): Entry | undefined {
  const type = string(record.type);
  if (!type || record.isSidechain === true) return;
  const message = record.message as Json | undefined;
  const content = message?.content;
  const time = string(record.timestamp);
  return {
    type,
    uuid: string(record.uuid),
    parent: string(record.parentUuid) ?? string(record.logicalParentUuid) ?? null,
    time: time && !Number.isNaN(Date.parse(time)) ? new Date(time).toISOString() : undefined,
    meta: record.isMeta === true || record.isApiErrorMessage === true,
    summary: record.isCompactSummary === true,
    boundary: record.subtype === "compact_boundary",
    message:
      message && (type === "user" || type === "assistant")
        ? {
            id: string(message.id),
            model: string(message.model),
            blocks:
              typeof content === "string"
                ? [{ type: "text", text: content }]
                : Array.isArray(content)
                  ? content.filter((block): block is Block => !!block && typeof block === "object")
                  : [],
          }
        : undefined,
  };
}

/** A message of the person's as they wrote it. */
interface Said {
  text: string;
  /** The line typed for a command, whose text is only its name. */
  command?: string;
  /** Kept for the model, not shown: a note no person wrote. */
  hidden?: boolean;
}
const tagged = (text: string, tag: string) =>
  new RegExp(`<${tag}>([\\s\\S]*?)</${tag}>`).exec(text)?.[1].trim();
export function said(raw: string, meta = false): Said | undefined {
  const text = raw.replace(/<system-reminder>[\s\S]*?<\/system-reminder>/g, "").trim();
  if (!text) return;
  const name = tagged(text, "command-name");
  if (name) {
    const line = [name.startsWith("/") ? name : "/" + name, tagged(text, "command-args")].filter(Boolean).join(" ");
    return { text: line, command: line };
  }
  const shell = tagged(text, "bash-input");
  if (shell) return { text: "!" + shell, command: "!" + shell };
  if (meta || /^<(?:task-notification|local-command-[a-z]+|bash-std(?:out|err))>/.test(text)) return { text, hidden: true };
  if (/^\[Request interrupted by user[^\]]*\]$/.test(text)) return;
  return { text };
}

const TITLE = 90;
export function titleOf(text: string) {
  const line = text.replace(/\s+/g, " ").trim();
  if (line.length <= TITLE) return line;
  const cut = line.slice(0, TITLE);
  const space = cut.lastIndexOf(" ");
  return (space > TITLE / 2 ? cut.slice(0, space) : cut).replace(/[\uD800-\uDBFF]$/, "") + "…";
}
/** The name a record gives its chat: one a person chose, or one written for it. */
const givenTitle = (record: Json) =>
  string(record.customTitle) ?? string(record.aiTitle) ?? (record.type === "summary" ? string(record.summary) : undefined);

/** How much of each end of a file the list reads. A chat's first message and
 * its folder are near the start; a name it was given can be at the end. */
const HEAD = 256 * 1024;
const TAIL = 32 * 1024;
interface Glance {
  title: string;
  folder: string;
  branch?: string;
}
async function glance(path: string, size: number): Promise<Glance | undefined> {
  const file = await open(path, "r");
  try {
    const part = async (from: number, length: number) => {
      const buffer = Buffer.alloc(length);
      const { bytesRead } = await file.read(buffer, 0, length, from);
      return buffer.toString("utf8", 0, bytesRead).split("\n");
    };
    let folder: string | undefined;
    let branch: string | undefined;
    let first: string | undefined;
    let named: string | undefined;
    const look = (record: Json | undefined) => {
      if (!record) return;
      folder ??= string(record.cwd);
      named = givenTitle(record) ?? named;
      const entry = entryOf(record);
      if (entry?.type !== "user" || !entry.message) return;
      branch = string(record.gitBranch) || branch;
      if (first || entry.summary) return;
      const words = entry.message.blocks.flatMap((block) => (block.type === "text" ? [string(block.text) ?? ""] : [])).join("\n");
      const message = said(words, entry.meta);
      if (message && !message.hidden && !message.command) first = message.text;
    };
    for (const line of await part(0, Math.min(size, HEAD))) look(parsed(line));
    // The first line read of the end is most often half of one.
    if (size > HEAD) for (const line of (await part(Math.max(HEAD, size - TAIL), TAIL)).slice(1)) look(parsed(line));
    const title = named || first;
    // A file without a message of the person's holds no chat to bring over.
    return title && folder ? { title: titleOf(title), folder, branch } : undefined;
  } finally {
    await file.close();
  }
}

/** Runs `work` on each item, a few at a time. */
async function spread<A, B>(items: A[], work: (item: A) => Promise<B>, lanes = 16) {
  const out: B[] = Array.from({ length: items.length });
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(lanes, items.length) }, async () => {
      while (next < items.length) {
        const index = next++;
        out[index] = await work(items[index]);
      }
    }),
  );
  return out;
}

/** An id that is always the same for the same thing, so a chat brought over
 * twice is one chat, and only what is new in it is added. */
export function steadyId(...parts: string[]) {
  const bytes = createHash("sha256").update(["claude-code", ...parts].join("\0")).digest().subarray(0, 16);
  bytes[6] = (bytes[6] & 0x0f) | 0x80;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  return bytes.toString("hex").replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/, "$1-$2-$3-$4-$5");
}

export function createClaudeImport(folder = claudeProjects()) {
  const glances = new Map<string, { stamp: string; seen: Glance | undefined }>();
  /** The files of the last list: only these can be asked for. */
  let files = new Map<string, string>();
  return {
    /** The chats on this computer, the latest first. `here` tells this project's folders. */
    async list(here: (folder: string) => boolean): Promise<ClaudeChat[]> {
      const folders = await readdir(folder, { withFileTypes: true }).catch((error: NodeJS.ErrnoException) => {
        if (error.code === "ENOENT") return [];
        throw error;
      });
      const paths = (
        await spread(
          folders.filter((entry) => entry.isDirectory()),
          async (entry) => {
            const inside = await readdir(join(folder, entry.name), { withFileTypes: true }).catch(() => []);
            return inside
              // A subagent's own transcript is part of the chat that started it.
              .filter((file) => file.isFile() && file.name.endsWith(".jsonl") && !file.name.startsWith("agent-"))
              .map((file) => join(folder, entry.name, file.name));
          },
        )
      ).flat();
      const found = new Map<string, string>();
      const chats = await spread(paths, async (path): Promise<ClaudeChat | undefined> => {
        try {
          const { size, mtimeMs, mtime } = await stat(path);
          const stamp = `${size}:${mtimeMs}`;
          let known = glances.get(path);
          if (known?.stamp !== stamp) glances.set(path, (known = { stamp, seen: await glance(path, size) }));
          if (!known.seen) return;
          const session = basename(path, ".jsonl");
          const id = steadyId("file", path);
          found.set(id, path);
          return {
            id,
            thread: steadyId(session, "chat"),
            title: known.seen.title,
            folder: known.seen.folder,
            project: basename(known.seen.folder.replace(/[\\/]+$/, "").replaceAll("\\", "/")) || known.seen.folder,
            branch: known.seen.branch,
            updatedAt: mtime.toISOString(),
            here: here(known.seen.folder),
          };
        } catch {
          // One unreadable file does not hide the others.
          return undefined;
        }
      });
      files = found;
      return chats.filter((chat) => !!chat).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
    },
    /** The chat of a row of the last list, as an archive. */
    async read(id: string, runs: RunsOn) {
      const path = files.get(id);
      if (!path) throw new Error("This Claude Code chat was not found");
      return readClaudeChat(path, runs);
    },
  };
}

/** The records of the branch the chat ended on, in the order they were written. */
export function branch(entries: Entry[]) {
  const at = new Map<string, number>();
  entries.forEach((entry, index) => entry.uuid && at.set(entry.uuid, index));
  let index = entries.findLastIndex((entry) => !!entry.message);
  const kept = new Set<number>();
  while (index >= 0 && !kept.has(index)) {
    kept.add(index);
    const { parent, boundary } = entries[index];
    const before = parent ? at.get(parent) : undefined;
    // Where the chain is cut (a summary took the place of what came before,
    // or the record named is not in the file), it goes on with the line above.
    index = before ?? (parent || boundary ? index - 1 : -1);
  }
  // Tools run side by side hang off the reply each on its own, so the chain
  // passes through only one: the rest of a kept reply, and the results of its
  // tools, belong to the chat as much.
  const replies = new Set<string>();
  for (const item of kept) if (entries[item].type === "assistant" && entries[item].message?.id) replies.add(entries[item].message!.id!);
  const calls = new Set<string>();
  entries.forEach((entry, item) => {
    if (entry.type !== "assistant" || !entry.message) return;
    if (entry.message.id && replies.has(entry.message.id)) kept.add(item);
    if (kept.has(item)) for (const block of entry.message.blocks) if (block.type === "tool_use" && string(block.id)) calls.add(string(block.id)!);
  });
  entries.forEach((entry, item) => {
    if (entry.type === "user" && entry.message?.blocks.some((block) => block.type === "tool_result" && calls.has(string(block.tool_use_id) ?? "")))
      kept.add(item);
  });
  return entries.filter((_, item) => kept.has(item));
}

/** Pengby's own name for a tool both have, so its card looks and reads as usual. */
const TOOLS: Record<string, string> = {
  Bash: "bash",
  Read: "read",
  Write: "write",
  Edit: "edit",
  MultiEdit: "multiedit",
  Glob: "glob",
  Grep: "grep",
  LS: "list",
  WebFetch: "webfetch",
};
/** A tool result longer than this keeps its start and end. */
const LONGEST = 200_000;
const PICTURES = 24 * 1024 * 1024;
const shortened = (text: string) =>
  text.length <= LONGEST ? text : `${text.slice(0, LONGEST / 2)}\n[…]\n${text.slice(-LONGEST / 2)}`;
function output(content: unknown) {
  if (typeof content === "string") return shortened(content);
  if (!Array.isArray(content)) return "";
  return shortened(
    (content as Block[])
      .map((block) => (block?.type === "text" ? (string(block.text) ?? "") : block?.type === "image" ? "[image]" : ""))
      .filter(Boolean)
      .join("\n"),
  );
}

type Archived = SessionArchive["threads"][number];
type ItemData = Archived["items"][number]["data"];
/** What a new chat here would run on: the imported one goes on with it. A
 * server without a model of its own yet keeps the one the chat had. */
export interface RunsOn {
  agent: string;
  provider?: string;
  model?: string;
}

/** A chat's records as an archive with one chat. */
export function claudeArchive(session: string, records: Json[], on: RunsOn, now = new Date()): SessionArchive {
  let named: string | undefined;
  const entries: Entry[] = [];
  for (const record of records) {
    named = givenTitle(record) ?? named;
    const entry = entryOf(record);
    if (entry) entries.push(entry);
  }
  const had = entries.findLast((entry) => entry.message?.model && entry.message.model !== "<synthetic>")?.message?.model;
  const runs = on.provider && on.model ? on : { agent: on.agent, provider: "anthropic", model: had ?? "" };
  const thread = steadyId(session, "chat");
  const turns: Archived["turns"] = [];
  const items: Archived["items"] = [];
  let time = entries.find((entry) => entry.time)?.time ?? now.toISOString();
  const started = time;
  let first: string | undefined;
  let turn: Archived["turns"][number] | undefined;
  /** Tools of the turn whose results are still to come: id and name. */
  const waiting = new Map<string, string>();
  const names = new Map<string, string>();
  let room = PICTURES;
  const add = (key: string, data: Json) => {
    if (!turn) begin(key);
    turn!.updatedAt = time;
    items.push({
      id: steadyId(session, "item", key),
      threadId: thread,
      turnId: turn!.id,
      sequence: items.length + 1,
      data: data as unknown as ItemData,
      createdAt: time,
    } as Archived["items"][number]);
  };
  const begin = (key: string) => {
    end();
    turn = {
      id: steadyId(session, "turn", key),
      threadId: thread,
      requestId: steadyId(session, "request", key),
      status: "completed",
      ...runs,
      createdAt: time,
      updatedAt: time,
    } as Archived["turns"][number];
    turns.push(turn);
  };
  /** A model is never sent a call without its result, so one that was cut off gets one. */
  const end = () => {
    for (const [id, name] of waiting)
      add("result:" + id, { type: "tool_result", call_id: id, name, output: "No result was recorded.", is_error: true });
    waiting.clear();
  };
  const kept = branch(entries);
  kept.forEach((entry, place) => {
    if (!entry.message) return;
    time = entry.time ?? time;
    const key = entry.uuid ?? "line:" + place;
    const { blocks } = entry.message;
    if (entry.type === "assistant") {
      if (entry.meta || entry.message.model === "<synthetic>") return;
      blocks.forEach((block, index) => {
        const own = `${key}:${index}`;
        const text = (string(block.text) ?? string(block.thinking) ?? "").trim();
        if (block.type === "text" && text) add(own, { type: "assistant_message", text });
        else if (block.type === "thinking" && text) add(own, { type: "reasoning", text });
        else if (block.type === "tool_use" && string(block.id) && string(block.name) && !names.has(string(block.id)!)) {
          const id = string(block.id)!;
          const name = TOOLS[string(block.name)!] ?? string(block.name)!;
          add(own, { type: "tool_call", call_id: id, name, arguments: block.input ?? {} });
          names.set(id, name);
          waiting.set(id, name);
        }
      });
      return;
    }
    for (const block of blocks) {
      const id = block.type === "tool_result" ? string(block.tool_use_id) : undefined;
      if (!id || !waiting.has(id)) continue;
      add("result:" + id, {
        type: "tool_result",
        call_id: id,
        name: waiting.get(id),
        output: output(block.content),
        is_error: block.is_error === true,
      });
      waiting.delete(id);
    }
    const words = blocks
      .flatMap((block) => (block.type === "text" ? [string(block.text) ?? ""] : []))
      .join("\n\n")
      .trim();
    if (entry.summary) {
      if (words) add(key, { type: "compaction", summary: words, files_touched: [], outstanding: [] });
      return;
    }
    const attachments = blocks.flatMap((block) => {
      const { media_type: kind, data } = block.type === "image" ? (block.source ?? {}) : {};
      if (typeof data !== "string" || typeof kind !== "string" || !/^image\/(?:png|jpeg|gif|webp)$/.test(kind)) return [];
      if (data.length > room) return [];
      room -= data.length;
      return [`data:${kind};base64,${data}`];
    });
    const message = said(words, entry.meta) ?? (attachments.length ? { text: "" } : undefined);
    if (!message) return;
    if (!message.hidden) {
      begin(key);
      if (!message.command) first ??= message.text;
    }
    add(key, {
      type: "user_message",
      text: message.text,
      attachments,
      ...(message.hidden ? { synthetic: true } : {}),
      ...(message.command ? { command_line: message.command } : {}),
    });
  });
  end();
  if (!items.some((item) => ["user_message", "assistant_message"].includes(item.data.type)))
    throw new Error("This Claude Code chat has no messages");
  return {
    format: "haarness.session-archive",
    schemaVersion: 1,
    sourceVersion: "claude-code",
    exportedAt: now.toISOString(),
    rootThreadId: thread,
    threads: [
      {
        thread: {
          id: thread,
          title: titleOf(named || first || "Claude Code"),
          archived: false,
          ...runs,
          createdAt: started,
          updatedAt: time,
        } as Archived["thread"],
        turns,
        items,
      },
    ],
  } as SessionArchive;
}

/** As large as an archive a server takes in. */
export const LARGEST = 64 * 1024 * 1024;
/** A chat's file as an archive. Read a line at a time: these files can be large. */
export async function readClaudeChat(path: string, runs: RunsOn) {
  const records: Json[] = [];
  const lines = createInterface({ input: createReadStream(path, { encoding: "utf8", flags: "r" }), crlfDelay: Infinity });
  for await (const line of lines) {
    const record = parsed(line);
    if (record) records.push(record);
  }
  const archive = claudeArchive(basename(path, ".jsonl"), records, runs);
  if (Buffer.byteLength(JSON.stringify(archive)) > LARGEST) throw new Error("This Claude Code chat is too large to import");
  return archive;
}
