import { createRequire } from "node:module";

/**
 * Has the app's windows take files that a drag only lists after it arrived
 * (native/file-drags.mm). macOS alone needs it. Without it every other drag
 * works as before, so a failure is a line in the log and no more.
 */
export function takeLateFiles(
  path: string,
  { platform = process.platform, load = createRequire(import.meta.url) as (path: string) => unknown } = {},
): boolean {
  if (platform !== "darwin") return false;
  try {
    if (load(path) === true) return true;
    console.warn("Pengby: this build of Chromium has no drag view to watch for late files");
  } catch (error) {
    console.warn("Pengby: late files in drags are not taken: " + String(error));
  }
  return false;
}
