import { createHash, randomUUID } from "node:crypto";
import { mkdir, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { MAX_STORED, sideImageIds, sideRecent } from "../renderer/side-chat";

/** The largest image data URL kept. The renderer shrinks images well below
 * it; one it cannot read (HEIC) comes as it is. */
const MAX_IMAGE = 6 * 1024 * 1024;

/** An image as a message attaches it: a base64 data URL, named/pathed or not. */
export const isImageData = (value: string) =>
  /^data:image\/[\w.+-]+(;(?:name|path)=[^;,]*)*;base64,[A-Za-z0-9+/]+={0,2}$/.test(value);

/**
 * Side chats have their own files beside the preferences, one per chat, so a
 * draft saved after each pause in typing writes that chat's file and never
 * the whole preferences JSON. `index.json` lists the chats most recently
 * used first; every save counts as a use, and the chats beyond the most
 * recent 20 are forgotten. Their images are files too, one each, in a folder
 * per chat: a save removes those its side chats no longer show, so the
 * renderer puts an image in its thread before it writes the image here.
 * Operations run one at a time.
 */
export function createSideChatStorage(directory: string) {
  let chain: Promise<unknown> = Promise.resolve();
  const name = (key: string) => join(directory, createHash("sha256").update(key).digest("hex"));
  const file = (key: string) => name(key) + ".json";
  const images = (key: string) => name(key) + ".images";
  const index = join(directory, "index.json");
  async function atomically(path: string, text: string) {
    await mkdir(dirname(path), { recursive: true, mode: 0o700 });
    const temporary = path + "." + randomUUID();
    try {
      await writeFile(temporary, text, { mode: 0o600 });
      await rename(temporary, path);
    } finally {
      await rm(temporary, { force: true });
    }
  }
  async function order(): Promise<string[]> {
    try {
      const value = JSON.parse(await readFile(index, "utf8"));
      return Array.isArray(value) ? value.filter((key): key is string => typeof key === "string") : [];
    } catch {
      return [];
    }
  }
  async function forget(key: string) {
    await rm(file(key), { force: true });
    await rm(images(key), { recursive: true, force: true });
  }
  /** Chat `key` was just used, which may push the least recent out. */
  async function used(key: string) {
    const next = sideRecent(await order(), key);
    await atomically(index, JSON.stringify(next.order));
    for (const dropped of next.dropped) await forget(dropped);
  }
  /** Removes the images chat `key`'s side chats no longer show. */
  async function prune(key: string, value: unknown) {
    const kept = sideImageIds(value);
    for (const id of await readdir(images(key)).catch(() => []))
      if (!kept.has(id)) await rm(join(images(key), id), { force: true });
  }
  const queue = <T>(operation: () => Promise<T>): Promise<T> => {
    const next = chain.catch(() => {}).then(operation);
    chain = next;
    return next;
  };
  const valid = (key: unknown): key is string => typeof key === "string" && !!key && key.length <= 400;
  return {
    /** Chat `key`'s side chats, or null. */
    get: (key: unknown) => {
      if (!valid(key)) return Promise.reject(new Error("Invalid side chat key"));
      return queue(async () => {
        try {
          return JSON.parse(await readFile(file(key), "utf8")) as unknown;
        } catch {
          return null;
        }
      });
    },
    /** Saves chat `key`'s side chats (null removes them), which counts as using it. */
    set: (key: unknown, value: unknown) => {
      if (!valid(key)) return Promise.reject(new Error("Invalid side chat key"));
      const text = value === null ? null : JSON.stringify(value);
      // The renderer trims to MAX_STORED; a little room for the JSON around it.
      if (text !== null && text.length > MAX_STORED + 64 * 1024)
        return Promise.reject(new Error("These side chats are too large to keep"));
      return queue(async () => {
        if (text === null) {
          const current = await order();
          await forget(key);
          if (current.includes(key)) await atomically(index, JSON.stringify(current.filter((item) => item !== key)));
          return;
        }
        await atomically(file(key), text);
        await prune(key, value);
        await used(key);
      });
    },
    /** Image `id` of chat `key`'s side chats as a data URL, or null; with `data`, saves it. */
    image: (key: unknown, id: unknown, data?: unknown): Promise<string | null> => {
      if (!valid(key)) return Promise.reject(new Error("Invalid side chat key"));
      if (typeof id !== "string" || !/^[0-9a-f-]{36}$/.test(id))
        return Promise.reject(new Error("Invalid side chat image"));
      const path = join(images(key), id);
      if (data === undefined) return queue(() => readFile(path, "utf8").catch(() => null));
      if (typeof data !== "string" || !isImageData(data)) return Promise.reject(new Error("Invalid side chat image"));
      if (data.length > MAX_IMAGE) return Promise.reject(new Error("This image is too large to keep"));
      return queue(async () => {
        await atomically(path, data);
        await used(key);
        return data;
      });
    },
    /** Forgets the side chats of every chat whose key starts with `prefix` (a removed project's). */
    drop: (prefix: string) =>
      queue(async () => {
        const current = await order();
        const gone = current.filter((key) => key.startsWith(prefix));
        if (!gone.length) return;
        for (const key of gone) await forget(key);
        await atomically(index, JSON.stringify(current.filter((key) => !key.startsWith(prefix))));
      }),
  };
}
