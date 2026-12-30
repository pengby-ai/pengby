import { constants } from "node:fs";
import { copyFile, realpath, writeFile } from "node:fs/promises";
import { resolve, sep } from "node:path";
import { ApiError } from "@haarness/sdk";
import type { FileContent } from "../shared";

/**
 * Saves a copy of a project's file where the person chooses. The server
 * reads it, so a file of another computer comes the same way as one of this
 * one, byte for byte whatever its text encoding. The server reads files of up
 * to 10 MiB; a larger one of a project on this computer (`local`) is copied
 * from disk instead, never from outside the project. False when no place was
 * chosen, and nothing is read then.
 */
export async function saveDownload(input: {
  name: string;
  read: () => Promise<Pick<FileContent, "content" | "encoding">>;
  local?: { root: string; path: string };
  choose: (name: string) => Promise<string | undefined>;
  tooLarge: () => Error;
}) {
  const target = await input.choose(input.name);
  if (!target) return false;
  let file: Awaited<ReturnType<typeof input.read>>;
  try {
    file = await input.read();
  } catch (error) {
    if (!isTooLarge(error)) throw error;
    if (!input.local) throw input.tooLarge();
    const root = await realpath(input.local.root);
    const source = await realpath(resolve(root, input.local.path));
    if (!source.startsWith(root.endsWith(sep) ? root : root + sep)) throw new Error("Path escapes workspace");
    // Saved over itself, it is already there; copying would empty it first.
    if ((await realpath(target).catch(() => "")) !== source)
      await copyFile(source, target, constants.COPYFILE_FICLONE);
    return true;
  }
  await writeFile(target, Buffer.from(file.content, file.encoding === "base64" ? "base64" : "utf8"));
  return true;
}

const isTooLarge = (error: unknown) =>
  error instanceof ApiError && (error.status === 413 || /exceeds 10 MiB/.test(error.message));
