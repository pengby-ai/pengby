import type * as T from "@haarness/sdk";
import { landItems } from "./sync";

/**
 * The histories of the chats this window looked at last, so that going back to
 * one shows it at once.
 *
 * A history kept here is what a read of the server returned with every event
 * since applied to it (`event`), as the open chat's is. What an event only says
 * happened, and not with what result (a compaction, an undo), drops the history
 * instead. Whoever shows one still reads it again (`load`): the copy is what is
 * on screen meanwhile, never the last word.
 */

/** Chats kept at most, and how much text in them (UTF-16 units). */
const CHATS = 24;
const TEXT = 24_000_000;
/** A history read this lately, and followed since, is not read again: the
 * press on a chat reads it, and the click that ends the press opens it. */
const JUST_READ_MS = 1_000;

interface Kept {
  items: T.Item[];
  size: number;
  /** When the server was last asked for it. */
  read: number;
}
interface Read {
  /** The events since the server was asked. */
  journal: T.EventEnvelope[];
  /** An event meanwhile changed the history in a way only a later read shows. */
  outdated: boolean;
  items: Promise<T.Item[] | undefined>;
}

/** How much text a value holds, roughly: each value counts a little, too. */
function textSize(value: unknown): number {
  if (typeof value === "string") return value.length + 8;
  if (!value || typeof value !== "object") return 8;
  let size = 16;
  for (const key in value) size += textSize((value as Record<string, unknown>)[key]);
  return size;
}
const sizes = new WeakMap<T.Item, number>();
function itemSize(item: T.Item) {
  let size = sizes.get(item);
  if (size === undefined) sizes.set(item, (size = textSize(item)));
  return size;
}

function equal(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object" || Array.isArray(a) !== Array.isArray(b)) return false;
  const left = a as Record<string, unknown>,
    right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  return (
    keys.length === Object.keys(right).length &&
    keys.every((key) => Object.hasOwn(right, key) && equal(left[key], right[key]))
  );
}
/** `next` with the objects of `before` wherever an item did not change, and
 * `before` itself when none did: what shows them is not drawn again. */
export function sameItems(before: T.Item[], next: T.Item[]) {
  if (before === next) return before;
  const known = new Map(before.map((item) => [item.id, item]));
  let changed = before.length !== next.length;
  const items = next.map((item, index) => {
    const old = known.get(item.id);
    const kept = old && equal(old, item) ? old : item;
    if (kept !== before[index]) changed = true;
    return kept;
  });
  return changed ? items : before;
}

const undoOf = (thread?: Partial<T.Thread>) => JSON.stringify(thread?.revert ?? null);

export function createThreadItems(options: {
  read: (connection: string, thread: string) => Promise<T.Item[]>;
  chats?: number;
  text?: number;
  now?: () => number;
}) {
  const { chats = CHATS, text = TEXT, now = Date.now } = options;
  /** The project open now. */
  let open = "";
  /** By project, then chat; the one looked at last is last. */
  const kept = new Map<string, Kept>();
  const reads = new Map<string, Read>();
  /** Where the events of a project were when it was left. */
  const left = new Map<string, { instance: string; cursor: number }>();
  let total = 0;
  const key = (thread: string, connection = open) => connection + "\n" + thread;

  function drop(id: string) {
    const entry = kept.get(id);
    if (!entry) return;
    kept.delete(id);
    total -= entry.size;
  }
  /** Lets go of the chats looked at longest ago while there are too many. */
  function trim() {
    for (const oldest of kept.keys()) {
      if (kept.size <= chats && total <= text) break;
      drop(oldest);
    }
  }
  function keep(id: string, items: T.Item[], read: number) {
    drop(id);
    const size = items.reduce((sum, item) => sum + itemSize(item), 0);
    // One longer than all there is room for would only push out the others.
    if (size > text) return;
    kept.set(id, { items, size, read });
    total += size;
    trim();
  }
  function forget(connection: string) {
    for (const id of [...kept.keys()]) if (id.startsWith(connection + "\n")) drop(id);
  }
  /** Another read has to show what became of this chat. */
  function outdate(id: string) {
    drop(id);
    const read = reads.get(id);
    if (read) read.outdated = true;
  }

  async function ask(connection: string, thread: string, read: Read): Promise<T.Item[] | undefined> {
    const id = key(thread, connection);
    for (;;) {
      read.journal.length = 0;
      read.outdated = false;
      const asked = now();
      const answer = await options.read(connection, thread);
      // The project was left, or its server is another one now.
      if (reads.get(id) !== read) return undefined;
      if (read.outdated) continue;
      const items = sameItems(kept.get(id)?.items ?? [], landItems(answer, read.journal, thread));
      keep(id, items, asked);
      return items;
    }
  }

  return {
    /**
     * Opens a project at the server run and event it reported. What is kept of
     * its chats from before is still exact when nothing happened there since
     * it was left; otherwise there is no telling what did, and it goes.
     * Answers whether nothing happened.
     */
    enter(connection: string, instance: string, cursor: number | undefined) {
      const before = left.get(connection);
      left.delete(connection);
      open = connection;
      const same = !!before && before.instance === instance && before.cursor === cursor;
      if (!same) forget(connection);
      return same;
    },
    /** Leaves the open project, whose events were followed up to `cursor`. */
    leave(instance: string, cursor: number) {
      if (!open) return;
      reads.clear();
      if (instance) left.set(open, { instance, cursor });
      else forget(open);
      open = "";
    },
    /** What is known of a chat of the open project now. */
    peek(thread: string) {
      const entry = kept.get(key(thread));
      if (!entry) return undefined;
      kept.delete(key(thread));
      kept.set(key(thread), entry);
      return entry.items;
    },
    /**
     * Reads a chat of the open project, with what arrives meanwhile. One read
     * of a chat serves all who ask for it. `anew` reads even what was read
     * just now. Answers nothing when the project is left before it is in.
     */
    load(thread: string, anew = false): Promise<T.Item[] | undefined> {
      const id = key(thread);
      const entry = kept.get(id);
      if (!anew && entry && now() - entry.read < JUST_READ_MS) return Promise.resolve(entry.items);
      const running = reads.get(id);
      if (running) return running.items;
      const read: Read = { journal: [], outdated: false, items: Promise.resolve(undefined) };
      reads.set(id, read);
      read.items = ask(open, thread, read).finally(() => {
        if (reads.get(id) === read) reads.delete(id);
      });
      return read.items;
    },
    /** Takes an event of the open project, before the window's own `threads`
     * do: an undo is told by what it changes about its chat. */
    event(event: T.EventEnvelope, threads: readonly T.Thread[]) {
      const thread = event.threadId;
      if (!thread) return;
      const id = key(thread);
      const entry = kept.get(id);
      const read = reads.get(id);
      if (!entry && !read) return;
      if (event.type === "item.created" || event.type === "item.updated") {
        read?.journal.push(event);
        const item = event.payload as T.Item;
        if (!entry || !item?.id || item.threadId !== thread) return;
        const before = entry.items.find((known) => known.id === item.id);
        entry.items = (
          before ? entry.items.map((known) => (known === before ? item : known)) : [...entry.items, item]
        ).sort((a, b) => a.sequence - b.sequence);
        const grown = itemSize(item) - (before ? itemSize(before) : 0);
        entry.size += grown;
        total += grown;
        trim();
        return;
      }
      if (event.type === "item.deleted") {
        read?.journal.push(event);
        const itemId = String((event.payload as { itemId?: unknown })?.itemId ?? "");
        if (!entry || !itemId) return;
        const removed = entry.items.find((known) => known.id === itemId);
        if (!removed) return;
        entry.items = entry.items.filter((known) => known.id !== itemId);
        const shrunk = itemSize(removed);
        entry.size -= shrunk;
        total -= shrunk;
        return;
      }
      if (
        ["thread.compacted", "thread.reverted", "thread.unreverted", "thread.deleted"].includes(event.type) ||
        (event.type === "thread.updated" &&
          undoOf(event.payload as Partial<T.Thread>) !== undoOf(threads.find((item) => item.id === thread)))
      )
        outdate(id);
    },
    /** Keeps only the chats the open project still has. */
    retain(threads: readonly { id: string }[]) {
      const known = new Set(threads.map((thread) => key(thread.id)));
      for (const id of [...kept.keys()]) if (id.startsWith(open + "\n") && !known.has(id)) drop(id);
    },
    /** Events of the open project were missed, or its server is another run:
     * what is kept says nothing any more, and a read under way asks again. */
    clear() {
      forget(open);
      for (const read of reads.values()) read.outdated = true;
    },
    /** What is kept now: for tests. */
    get kept() {
      return { chats: [...kept.keys()].map((id) => id.split("\n")), size: total };
    },
  };
}
