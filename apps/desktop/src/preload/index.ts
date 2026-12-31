import { contextBridge, ipcRenderer, webUtils } from "electron";
import type { Bridge, DesktopEvent } from "../shared";
const invoke = async (channel: string, ...args: unknown[]) => {
  const response = await ipcRenderer.invoke("haarness:" + channel, ...args);
  if (!response.ok) throw new Error(response.error);
  return response.value;
};
const bridge: Bridge = {
  // Never throws: a file the page made itself has no path.
  pathForFile: (file) => {
    try {
      return webUtils.getPathForFile(file);
    } catch {
      return "";
    }
  },
  account: (input) => invoke("account", input),
  globalShortcut: (action) => invoke("globalShortcut", action),
  openLink: (connection, thread, url) => invoke("openLink", connection, thread, url),
  remoteImage: (url) => invoke("remoteImage", url),
  browserData: (connection, input) => invoke("browserData", connection, input),
  browserAttach:(connection,thread)=>invoke("browserAttach",connection,thread),
  browserAdopt:(connection,thread)=>invoke("browserAdopt",connection,thread),
  browserCommand:(connection,thread,action)=>invoke("browserCommand",connection,thread,action),
  browserLayout:(connection,thread,layout)=>invoke("browserLayout",connection,thread,layout),
  browserSnapshot:(connection,thread)=>invoke("browserSnapshot",connection,thread),
  browserPick: (connection, thread, request) => invoke("browserPick", connection, thread, request),
  notificationReady: () => invoke("notificationReady"),
  quickEntryListen: () => invoke("quickEntryListen"),
  quickEntryTaken: (id) => invoke("quickEntryTaken", id),
  notificationHandled: (target) => invoke("notificationHandled", target),
  externalApps: () => invoke("externalApps"),
  openIn: (app, connection, path) => invoke("openIn", app, connection, path),
  openInMenu: (connection, path) => invoke("openInMenu", connection, path),
  chatMenu: (unread, pinned) => invoke("chatMenu", unread, pinned),
  now: () => invoke("now"),
  nowAnswer: (connection, request, allow) => invoke("nowAnswer", connection, request, allow),
  unread: (change) => invoke("unread", change),
  replySelection: () => invoke("replySelection"),
  claudeChats: (connection) => invoke("claudeChats", connection),
  importClaudeChat: (connection, chat) => invoke("importClaudeChat", connection, chat),
  windowAction: (action) => invoke("windowAction", action),
  newWindow: (project) => invoke("newWindow", project),
  boot: () => invoke("boot"),
  program: () => invoke("program"),
  chatHomeRunning: () => invoke("chatHomeRunning"),
  connect: (input) => invoke("connect", input),
  voice: (action, id, locale) => invoke("voice", action, id, locale),
  forget: (id) => invoke("forget", id),
  server: (input) => invoke("server", input),
  sshHosts: () => invoke("sshHosts"),
  sshStates: () => invoke("sshStates"),
  sshDisconnect: (target) => invoke("sshDisconnect", target),
  projects: () => invoke("projects"),
  remoteCatalog: (server) => invoke("remoteCatalog", server),
  remoteProjects: (server, path, options) =>
    invoke("remoteProjects", server, path, options),
  api: (connection, method, args = []) =>
    invoke("api", { connection, method, args }),
  files: (connection, action, input) =>
    invoke("files", connection, action, input),
  subscribe: (connection, cursor) => invoke("subscribe", connection, cursor),
  unsubscribe: (id) => invoke("unsubscribe", id),
  native: (connection, input) => invoke("native", connection, input),
  command: (connection, args, id) => invoke("command", connection, args, id),
  cancel: (id) => invoke("cancel", id),
  btw: (connection, thread, body, id) => invoke("btw", connection, thread, body, id),
  sideChatFocus: (focused) => invoke("sideChatFocus", focused),
  sideChats: (key, value) => invoke("sideChats", key, value),
  sideChatImage: (key, id, data) => invoke("sideChatImage", key, id, data),
  preferences: (input) => invoke("preferences", input),
  review: (input) => invoke("review", input),
  storage: (key, value) => invoke("storage", key, value),
  attachmentDraft: (key, value) => invoke("attachmentDraft", key, value),
  attachments: () => invoke("attachments"),
  screenshotMenu: () => invoke("screenshotMenu"),
  screenshots: (input) => invoke("screenshots", input),
  screenshotAttach: (listing, indexes) => invoke("screenshotAttach", listing, indexes),
  save: (name, content) => invoke("save", name, content),
  saveImage: (name, data) => invoke("saveImage", name, data),
  openArchive: () => invoke("openArchive"),
  pick: (kind) => invoke("pick", kind),
  openExternal: (url) => invoke("external", url),
  chromeSetup: (action) => invoke("chromeSetup", action),
  chromeReveal: () => invoke("chromeReveal"),
  logLevel: (action) => invoke("logLevel", action),
  exportLogs: () => invoke("exportLogs"),
  terminalMenu: (selection, clearable) => invoke("terminalMenu", selection, clearable),
  terminalFocus: (focused) => invoke("terminalFocus", focused),
  reveal: (connection, path) => invoke("reveal", connection, path),
  download: (connection, file) => invoke("download", connection, file),
  terminal: (connection, action, id, input) =>
    invoke("terminal", connection, action, id, input),
  update: (action) => invoke("update", action),
  onEvent: (callback) => {
    const listener = (_: unknown, event: DesktopEvent) => callback(event);
    ipcRenderer.on("haarness:event", listener);
    return () => ipcRenderer.removeListener("haarness:event", listener);
  },
};
// A dozen parts of the window listen, each for as long as it lives; past
// this many, something stopped taking its listener away.
ipcRenderer.setMaxListeners(32);
contextBridge.exposeInMainWorld("haarness", bridge);
