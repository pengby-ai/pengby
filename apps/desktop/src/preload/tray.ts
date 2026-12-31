import { contextBridge, ipcRenderer } from "electron";
import type { TrayBridge, TrayEvent } from "../activity";
// The menu bar panel's page reaches the app through these few requests alone.
const ask = (action: string, value?: unknown) =>
  ipcRenderer.invoke("haarness:tray", { action, value }) as Promise<void>;
const bridge: TrayBridge = {
  loaded: () => ask("loaded"),
  resize: (height) => ask("resize", height),
  answer: async (connection, id, allow) => {
    const problem = (await ask("answer", { connection, id, allow })) as unknown;
    if (typeof problem === "string") throw new Error(problem);
  },
  open: ({ connection, thread }) => ask("open", { connection, thread }),
  openMain: () => ask("openMain"),
  dismiss: () => ask("dismiss"),
  onEvent: (callback) => {
    const listener = (_: unknown, event: TrayEvent) => callback(event);
    ipcRenderer.on("haarness:tray-event", listener);
    return () => ipcRenderer.removeListener("haarness:tray-event", listener);
  },
};
contextBridge.exposeInMainWorld("tray", bridge);
