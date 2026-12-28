import { existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { app } from "electron";
import { setting } from "../environment";

/** What the app is called, and what it was called: its data folder has the
 * name it had when it was made. */
export const APP_NAME = "Pengby";
export const FORMER_APP_NAME = "Haarness";

/** Whether Desktop has run with this data folder: Chromium writes `Local
 * State` there, and Desktop its own `desktop.json`. A folder of the same name
 * alone says nothing (Windows takes the CLI's `pengby` for the same). */
const used = (folder: string) =>
  existsSync(join(folder, "desktop.json")) || existsSync(join(folder, "Local State"));

/**
 * The name Desktop keeps its data under. Both the folder and the key that
 * encrypts saved sign-ins (macOS Keychain, Linux Secret Service) go by it, so
 * an install that began as Haarness keeps that name for them for good.
 */
export function dataName(appData: string, holds = used) {
  if (holds(join(appData, APP_NAME))) return APP_NAME;
  return holds(join(appData, FORMER_APP_NAME)) ? FORMER_APP_NAME : APP_NAME;
}

/**
 * Settles where Desktop keeps its data; run before anything reads it. Electron
 * takes the encryption key's name from the app's name as it starts, so the app
 * goes by its data's name until it is ready, and by its own from then on.
 */
export function settleAppData() {
  const chosen = setting("PENGBY_DESKTOP_DATA");
  const appData = app.getPath("appData");
  // A folder that was named by hand had its key under the former name.
  const name = chosen ? FORMER_APP_NAME : dataName(appData);
  app.setName(name);
  app.setPath("userData", chosen ? resolve(chosen) : join(appData, name));
  void app.whenReady().then(() => app.setName(APP_NAME));
}
