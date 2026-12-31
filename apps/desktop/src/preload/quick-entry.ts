import { contextBridge, ipcRenderer, webUtils } from "electron";
import type { QuickEntryBridge, QuickEntryEvent } from "../quick-entry";
// Quick Entry's page reaches the app through these few requests alone.
const ask = (action: string, value?: unknown) =>
  ipcRenderer.invoke("haarness:quick-entry", { action, value }) as Promise<void>;
const bridge: QuickEntryBridge = {
  loaded: () => ask("loaded"),
  ready: (height) => ask("ready", height),
  resize: (height) => ask("resize", height),
  submit: (message) => ask("submit", message),
  dismiss: () => ask("dismiss"),
  openMain: () => ask("openMain"),
  // Never throws: a file the page made itself has no path.
  pathForFile: (file) => {
    try {
      return webUtils.getPathForFile(file);
    } catch {
      return "";
    }
  },
  onEvent: (callback) => {
    const listener = (_: unknown, event: QuickEntryEvent) => callback(event);
    ipcRenderer.on("haarness:quick-entry-event", listener);
    return () => ipcRenderer.removeListener("haarness:quick-entry-event", listener);
  },
};
contextBridge.exposeInMainWorld("quickEntry", bridge);
