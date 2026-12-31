import { createSignal, onCleanup } from "solid-js";
import { t } from "./i18n";
import { attachable } from "./media";
import { pastedText } from "./prompt-context";

/**
 * Whether a drag brings files, or may: one whose files are not there yet
 * names no types at all, while text, links and the sidebar's own drags always
 * do. On macOS such a drag enters again once they are (native/file-drags.mm).
 */
export const mayHoldFiles = (transfer: Pick<DataTransfer, "types" | "files">) =>
  transfer.types.includes("Files") || transfer.files.length > 0 || transfer.types.length === 0;

/**
 * Capture file drops without interfering with text drops or sidebar sorting.
 * `receive` gets no files from a drag that never said what it held: it says
 * so (`nothingDropped`), as a drop that does nothing looks broken.
 */
export function createFileDrop(
  receive: (files: File[], transfer: DataTransfer) => void,
  enabled: () => boolean = () => true,
) {
  const [dragging, setDragging] = createSignal(false);
  let depth = 0;
  const reset = () => { depth = 0; setDragging(false); };
  const ref = (element: HTMLElement) => {
    const handle = (event: DragEvent) => {
      if (!event.dataTransfer || !mayHoldFiles(event.dataTransfer)) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.type === "dragenter") {
        depth++;
        setDragging(enabled());
      } else if (event.type === "dragleave") {
        if (--depth <= 0) reset();
      } else if (event.type === "dragover") {
        event.dataTransfer.dropEffect = enabled() ? "copy" : "none";
      } else if (event.type === "drop") {
        reset();
        const files = Array.from(event.dataTransfer.files);
        if (enabled()) receive(files, event.dataTransfer);
      }
    };
    const events = ["dragenter", "dragleave", "dragover", "drop"] as const;
    for (const type of events) element.addEventListener(type, handle, true);
    window.addEventListener("dragend", reset);
    onCleanup(() => {
      for (const type of events) element.removeEventListener(type, handle, true);
      window.removeEventListener("dragend", reset);
    });
  };
  return { ref, dragging, reset };
}

/**
 * Where a dropped or pasted file lives on this computer: what Electron
 * reports for it, else the `file:` URL the drop listed under its name.
 */
export function droppedPath(file: File, uris: string, reported = "") {
  if (reported) return reported;
  for (const line of uris.split(/\r?\n/)) {
    if (!line.startsWith("file://")) continue;
    try {
      const url = new URL(line.trim());
      if (url.host) continue;
      const path = decodeURIComponent(url.pathname);
      if (path.split("/").pop() === file.name) return path;
    } catch {}
  }
  return "";
}

/**
 * The text a drop of `paths` puts at the caret, between `before` and
 * `after`: a path inside `workspace` relative to it, one with a space in
 * quotes, and one space between it and any text it would touch.
 */
export function pathText(paths: string[], workspace: string, before: string, after: string) {
  const root = workspace.replace(/\/+$/, "") + "/";
  const text = paths
    .map((path) => (workspace && path.startsWith(root) ? path.slice(root.length) : path))
    .map((path) => (/\s/.test(path) ? JSON.stringify(path) : path))
    .join(" ");
  return (before && !/\s$/.test(before) ? " " : "") + text + (after && !/^\s/.test(after) ? " " : "");
}

/** The largest text file taken without a path of its own. */
export const INLINE_BYTES = 1024 * 1024;

/**
 * The text of a file that has no path here (dragged out of a mail, or into a
 * chat of another computer), to go with the message as a paste does.
 * Undefined for a folder, one that is too large, or one that is not UTF-8
 * text.
 */
export async function inlineText(file: Pick<File, "size" | "arrayBuffer">): Promise<string | undefined> {
  if (!file.size || file.size > INLINE_BYTES) return undefined;
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
    // Control characters no text file holds: a binary that happens to decode.
    return /[\u0000-\u0008\u000e-\u001a\u001c-\u001f]/.test(text) ? undefined : text;
  } catch {
    return undefined;
  }
}

/** What becomes of files dropped or pasted into a message. */
export interface SortedFiles {
  /** Attached as media. */
  media: File[];
  /** On this computer: mentioned, or named by their path. */
  paths: string[];
  /** Without a path here: sent along as their text. */
  texts: { name: string; text: string }[];
  /** The names of those that cannot be taken. */
  refused: string[];
}

/** Sorts files by what a message can hold of each; `pathOf` gives "" for one
 * the server could not read by its path. */
export async function sortFiles(files: File[], pathOf: (file: File) => string): Promise<SortedFiles> {
  const sorted: SortedFiles = { media: [], paths: [], texts: [], refused: [] };
  for (const file of files) {
    if (await attachable(file)) {
      sorted.media.push(file);
      continue;
    }
    const path = pathOf(file);
    if (path) {
      sorted.paths.push(path);
      continue;
    }
    const name = file.name || t("Untitled");
    const text = await inlineText(file);
    if (text) sorted.texts.push({ name, text: pastedText(text) });
    else sorted.refused.push(name);
  }
  return sorted;
}

/** The notice for a drop that brought nothing. */
export const nothingDropped = () => t("Nothing was attached: the drag brought no file.");

/** The notice that names files a message cannot take. */
export const notAttached = (names: readonly string[]) =>
  t("Not attached: {names}. Text up to 1 MB, images, PDFs, audio and video can be.", {
    names: namesFor(names, (count) => "+" + count),
  });

/** The names of files for a notice: the first few, then how many more. */
export function namesFor(names: readonly string[], more: (count: number) => string, most = 3) {
  const shown = names.slice(0, most).map((name) => (name.length > 48 ? name.slice(0, 30) + "…" + name.slice(-14) : name));
  return [...shown, ...(names.length > most ? [more(names.length - most)] : [])].join(", ");
}
