import { createSignal } from "solid-js";
import { attachmentBytes, imageType, type Attachment } from "../attachments";
import { t } from "./i18n";
import { fileAttachments } from "./media";
import type { SideImage } from "./side-chat";

/*
 * The images of side chats. A thread names its images; their data is held
 * here while the window is open and kept by the main process in a file each.
 */

/** Models read no more than this many pixels a side. */
const SIDE = 2000;
/** Characters of data URL above which an image is made smaller, so that a
 * side chat of several still fits one request. */
const ROOMY = 1.5 * 1024 * 1024;
/** What one image may come to when the window cannot make it smaller itself
 * (it cannot read HEIC or TIFF; the server can). */
const MOST = 5 * 1024 * 1024;

const held = new Map<string, string>();
const reads = new Map<string, Promise<string | undefined>>();
/** Bumped as an image's data arrives. */
const [arrived, setArrived] = createSignal(0);

/** Image `id`'s data, once it is here; read it with {@link loadSideImage}. */
export function sideImage(id: string) {
  arrived();
  return held.get(id);
}

/** Reads image `id` of chat `key`'s side chats, once; undefined when it is gone. */
export function loadSideImage(key: string, id: string) {
  const here = held.get(id);
  if (here) return Promise.resolve<string | undefined>(here);
  let read = reads.get(id);
  if (!read) {
    read = window.haarness
      .sideChatImage(key, id)
      .catch(() => null)
      .then((data) => {
        if (data) hold(id, data);
        else reads.delete(id);
        return data ?? undefined;
      });
    reads.set(id, read);
  }
  return read;
}

function hold(id: string, data: string) {
  held.set(id, data);
  setArrived((value) => value + 1);
}

/** Names `items` for a thread and holds their data. Write them with
 * {@link keepSideImages} once the thread names them. */
export function holdSideImages(items: Attachment[]): SideImage[] {
  return items.map((item) => {
    const id = crypto.randomUUID();
    hold(id, item.data);
    return { id, name: item.name };
  });
}
export function keepSideImages(key: string, images: SideImage[]) {
  for (const { id } of images) void window.haarness.sideChatImage(key, id, held.get(id)!).catch(() => {});
}

/** Whether a file is an image by its bytes, whatever its name or type says. */
export async function isImageFile(file: File) {
  try {
    return !!imageType(new Uint8Array(await file.slice(0, 16).arrayBuffer()));
  } catch {
    return false; // A folder cannot be read.
  }
}

/** Image files as a side question carries them. */
export async function sideImageFiles(files: File[]) {
  return fitSideImages(await fileAttachments(files));
}

/** `items` no larger than a side question needs them. */
export async function fitSideImages(items: Attachment[]) {
  const fitted: Attachment[] = [];
  for (const item of items) fitted.push(await fit(item));
  return fitted;
}

async function fit(item: Attachment): Promise<Attachment> {
  const image = new Image();
  image.src = item.data;
  const readable = await image.decode().then(
    () => true,
    () => false,
  );
  const { naturalWidth: width, naturalHeight: height } = image;
  if (readable && Math.max(width, height) <= SIDE && item.data.length <= ROOMY) return item;
  if (readable)
    for (let scale = Math.min(1, SIDE / Math.max(width, height)); scale > 0.1; scale *= 0.75) {
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(width * scale));
      canvas.height = Math.max(1, Math.round(height * scale));
      const context = canvas.getContext("2d");
      if (!context) break;
      context.imageSmoothingQuality = "high";
      context.drawImage(image, 0, 0, canvas.width, canvas.height);
      // WebP keeps transparency and small text, at a fraction of a PNG.
      const data = canvas.toDataURL("image/webp", 0.9);
      if (data.length <= ROOMY)
        return { name: item.name, data: data.replace(";base64,", `;name=${encodeURIComponent(item.name)};base64,`) };
    }
  if (attachmentBytes([item]) <= MOST * 0.75) return item;
  throw new Error(t("{name} is too large for a side chat. Attach a smaller copy.", { name: item.name }));
}
