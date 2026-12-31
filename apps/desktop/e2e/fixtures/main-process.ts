import { expect } from "@playwright/test";
import type { DesktopApp } from "./desktop-app";

/** Finds an entry in the palette and picks it. macOS opens the palette from the app's menu, out of a page's reach. */
export async function pickEntry({ app, page }: DesktopApp, query: string) {
  await app.evaluate(({ BrowserWindow }) =>
    BrowserWindow.getAllWindows()[0].webContents.send("haarness:event", { kind: "menu", data: "palette" }),
  );
  const search = page.getByRole("combobox", { name: "Search Pengby", exact: true });
  await search.fill(query);
  await page.getByRole("option", { name: new RegExp("^" + query) }).first().click();
  await expect(search).toHaveCount(0);
}

/** What the main process keeps for tests (`haarnessWork`): the chats at work, the menu bar and the Dock's number. */
export type Work = {
  tray: { toggle(): void; dismiss(): void; inspect(): { open: boolean } };
  signals: { ask?: (chats: number) => Promise<boolean> };
  badge(): number;
  awake(): boolean;
};
export const readWork = <V>(desktop: DesktopApp, read: (work: Work) => V) =>
  desktop.app.evaluate((_, source) => (0, eval)(source)((globalThis as unknown as { haarnessWork: unknown }).haarnessWork) as V, `(${read})`);

/** Native menus cannot be clicked, so in tests main keeps them (`haarnessContextMenus`) instead of showing them. */
type Kept = { haarnessContextMenus?: Electron.Menu[] };
export const keepMenus = (desktop: DesktopApp) => desktop.app.evaluate(() => void ((globalThis as Kept).haarnessContextMenus = []));
/** The labels of the last native menu, a separator as "-"; nothing when none was shown since `keepMenus`. */
export const lastMenu = (desktop: DesktopApp) =>
  desktop.app.evaluate(() => (globalThis as Kept).haarnessContextMenus?.at(-1)?.items.map((item) => (item.type === "separator" ? "-" : item.label)) ?? []);
/** Opens a native menu with `open` and picks `label` from it; false while there is no such item. */
export async function pickNative(desktop: DesktopApp, open: () => Promise<void>, label: string) {
  await keepMenus(desktop);
  await open();
  for (let tries = 0; tries < 50; tries++) {
    const found = await desktop.app.evaluate((_, wanted) => {
      const item = (globalThis as Kept).haarnessContextMenus?.at(-1)?.items.find((entry) => entry.label === wanted);
      item?.click();
      return !!item;
    }, label);
    if (found) return;
    await new Promise((done) => setTimeout(done, 100));
  }
  throw new Error(`No native menu offered ${label}: ${(await lastMenu(desktop)).join(", ")}`);
}
