import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import type { ElectronApplication, Locator } from "@playwright/test";

/** What a drag holds: a file by its path or as a file reference, or words and a link. */
export type DragItem = { file: string } | { reference: string } | { text?: string; url?: string };
type Step = (handle: Buffer, input: string) => number;
type Held = { nativeDragStep: Step };

/** Lets a test drag as macOS does: see tests/native/drag-source.mm. */
export async function loadNativeDrags(app: ElectronApplication) {
  const folder = mkdtempSync(join(tmpdir(), "pengby-drag-"));
  try {
    const module = join(folder, "drag-source.node");
    execFileSync("xcrun", [
      "clang++", "-std=c++17", "-fobjc-arc", "-fvisibility=hidden", "-bundle", "-undefined", "dynamic_lookup",
      "-framework", "AppKit", "-framework", "ApplicationServices", resolve("tests/native/drag-source.mm"), "-o", module,
    ]);
    await app.evaluate((_, path) => {
      const module = { exports: {} as unknown };
      process.dlopen(module, path);
      (globalThis as unknown as Held).nativeDragStep = module.exports as Step;
    }, module);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

/**
 * Drags `items` onto the middle of `target`, over it, and drops them. With
 * `late`, the drag arrives with `items` and holds `late` only once it is
 * over the target. `window` is the id of a window other than the first.
 */
export async function nativeDrag(
  app: ElectronApplication,
  target: Locator,
  items: DragItem[],
  options: { late?: DragItem[]; window?: number; hover?: () => Promise<void> } = {},
) {
  const box = (await target.boundingBox())!;
  const at = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  const step = async (name: string, held?: DragItem[]) => {
    const answer = await app.evaluate(
      ({ BrowserWindow }, [id, input]) => {
        const window = id ? BrowserWindow.fromId(id) : BrowserWindow.getAllWindows().find((item) => item.isResizable());
        return (globalThis as unknown as Held).nativeDragStep(window!.getNativeWindowHandle(), input);
      },
      [options.window ?? 0, JSON.stringify({ step: name, ...at, ...(held ? { items: held } : {}) })] as const,
    );
    if (answer < 0 && name !== "exit") throw new Error("No page took the drag");
    // The page answers a step on its own time; AppKit's next one comes later too.
    await new Promise((resolve) => setTimeout(resolve, 60));
  };
  await step("enter", items);
  await step("over");
  if (options.late) {
    await step("over", options.late);
    await step("over");
    await step("over");
  }
  await step("over");
  await options.hover?.();
  await step("drop");
}
