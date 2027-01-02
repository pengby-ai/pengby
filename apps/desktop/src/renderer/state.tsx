import { previewToOpen } from "./preview-actions";
import {
  RECONNECT_BASE_MS,
  createReconnectWait,
  isWake,
  onReconnectHint,
  serverRestarted,
} from "./reconnect-wait";
import { shareOrder, type RemoteAction, type RemoteShare } from "./remote-control";
import { createAttachmentDrafts } from "./attachment-drafts";
import { createChatWork } from "./chat-work";
import { createSwarm } from "./swarm-state";
import { wakeClock } from "./clock";
import { applyLanguage, t, errorLine } from "./i18n";
import { reloadFailure } from "./config-errors";
import { cancelled, programError } from "./error-text";
import {
  alreadySettled,
  autoApproval,
  localApprovalMode,
  newChatMode,
  approveAndEnable,
  canAutoApprove,
  createAutoApprover,
  readApprovalModes,
  readMode,
  savedApprovalModes,
  YOLO_CAPABILITY,
  type ApprovalModes,
  type Mode,
} from "./approval-mode";
import { conversationRoot } from "../thread-kinds";
import {
  addContext,
  contextKey,
  promptWithContext,
  RESOURCE_MENTIONS,
  resourceMentions,
  keptContext,
  readContext,
  type PromptContext,
} from "./prompt-context";
import { readModelRecents, type ModelKey } from "./model-selection";
import { RUNNER, RUNNER_PROVIDER } from "./local-models";
import {
  createContext,
  batch,
  useContext,
  onCleanup,
  createEffect,
  createMemo,
  createRoot,
  createSignal,
  on,
  untrack,
  type ParentProps,
} from "solid-js";
import { computers } from "./computers";
import { sshLeft } from "./ssh-state";
import { createStore, reconcile, unwrap } from "solid-js/store";
import type * as T from "@haarness/sdk";
import {
  defaults,
  type Computer,
  type Connection,
  type Preferences,
  type Recent,
  type SavedServer,
  type DesktopEvent,
  type NotificationTarget,
} from "../shared";
import {
  cloudServers,
  localServer,
  serverAfterRemoval,
  serverKey,
  serverProjects,
} from "../servers";
import { createDeltaBatch, freshChat, reduceEvent, replacedUndo, withoutUndone, type Live } from "./sync";
import { createThreadItems, sameItems } from "./thread-items";
import {
  archivedByReader,
  keptTabs,
  newlyArchived,
  openTab,
  sameTabs,
  savedTabs,
  tabOrderScope,
  tabsKey,
  takeSlot,
  unarchivedChats,
  type TabOpen,
} from "./chat-tabs";
import { applyAppearance } from "./appearance";
import type { QuickEntryMessage } from "../quick-entry";
import type { UnreadChat } from "../activity";
import { emptyTrail, stepped, visited, type Stop } from "./chat-trail";
import type { UpdateState } from "../updates";
import {
  cleanProjectMeta,
  groupProjects,
  migrateProjectPresentation,
  primaryLocation,
  projectKey,
  projectLocations,
  readProjectMeta,
  sessionKey,
  waitBriefly,
  type ProjectMeta,
  type ProjectMetaMap,
} from "../projects";
import { chatFolderPath, newChatFolder } from "./chat-folder";
import { createProjectOverview } from "./project-overview";
import { createModelShare } from "./selected-model";
import { carryDraft } from "./draft-carry";
import { commandBody, messageBody } from "./send-request";
import { BACKGROUND_COMMANDS, goneKey, laterCommand, liveCommand } from "./shell-commands";
import { keepElicitations, MCP_ELICITATION } from "./elicitation";
import { keepPlans, PLAN_REVIEWS } from "./presentation";
import { attachmentBytes, checkAttachments, fileAttachments, relayRefusal, type Attachment } from "./media";
import type { SearchEntry } from "./search";
import { requestedReasoning } from "./reasoning";
import {
  commandNote,
  followRun,
  latestRun,
  type CommandNote,
} from "./command-result";
import {
  readOrdering,
  orderedIds,
  moveInOrder,
  type Ordering,
} from "./ordering";
import { codeLinksConnection } from "./code-links";
import { createEngineDiscovery } from "./engine-discovery";
import { createStops } from "./stopping";
import {
  delegateEngines,
  directEngines,
  engineCapabilities,
  engineId,
  ENGINES,
  keepAnswers,
  threadCapabilities,
  threadEngine,
  wasAsked,
} from "./engines";
/** Which surface the main column is showing. */
export type Pane = "chat" | "files" | "diff" | "now";

interface State extends Live {
  shellCommands: Record<string, T.ShellCommandInfo>;
  commandOutput: Record<string, number>;
  /** Chats whose commands the server has listed since the project opened:
   * a command of theirs it did not list is no longer running. */
  commandsListed: Record<string, boolean>;
  /** Commands the server answered it no longer has, by `goneKey` (the chat
   * asked about them, then the command). */
  commandsGone: Record<string, boolean>;
  modelRecents: ModelKey[];
  /** This device's mode for new chats per project, and per-chat choices
   * for servers that predate shared approval modes. */
  approvalModes: ApprovalModes;
  /** Each chat's approval mode as its server reports it. */
  approvalShared: Record<string, Record<string, T.ApprovalModeInfo>>;
  ordering: Ordering;
  expandedProjects: Record<string, boolean>;
  worktreeViews: Record<string, boolean>;
  expandedLocations: Record<string, boolean>;
  /** Pins, custom names and sections, by project ID. */
  projectMeta: ProjectMetaMap;
  /** Whether the sidebar groups chats under projects or lists them flat. The
   * flat list shows every project's chats, so all indexes stay live for it. */
  sidebarLayout: "project" | "flat";
  connection: Connection | null;
  recent: Recent[];
  servers: SavedServer[];
  activeServer: string;
  remoteProjectRequest: { server: SavedServer; newChat: boolean } | null;
  preferences: Preferences;
  version: string;
  platform: string;
  /** The longest a double click may take on this computer, in milliseconds. */
  doubleClick: number;
  /** The window fills its screen (macOS then hides its window buttons). */
  fullScreen: boolean;
  /** What Desktop knows about a newer version (see updates.ts). */
  update: UpdateState;
  selected: string;
  tabs: string[];
  /** The tab a plain click opened, which the next one replaces ("" when
   * every tab is kept); see `openTab`. */
  preview: string;
  items: T.Item[];
  providers: T.ProviderInfo[];
  agents: T.AgentProfile[];
  commands: T.CommandInfo[];
  /** The external engines the server lists; none where it has no such
   * thing, so nothing about them shows. */
  engines: T.EngineInfo[];
  /** By engine: the model and mode set for every chat on it, "" for none, as
   * far as this window has seen the settings themselves (see
   * `configuredMode`). */
  engineDefaults: Record<string, { mode: string }>;
  /** The engines have been read once, or the server has none to read: until
   * then a chat with nothing to answer it may still get an engine. */
  enginesRead: boolean;
  /** The engine chosen for the new chat on screen; "" for Pengby itself. */
  draftEngine: string;
  /** The dialog that moves a chat to another engine, when open: the engine
   * ("" for Pengby itself) and the model picked on it. */
  handoff: { thread: string; engine: string; model?: string; provider?: string; agent?: string } | null;
  /** A model chosen outside the message box (`provider/model`), for the chat
   * on screen to take. */
  modelPick: string;
  panel: Pane;
  settings: string | null;
  /** The connect-a-provider dialog, when open. */
  connect: { provider?: string; onboarding?: boolean } | null;
  /** The `/remote-control` dialog, when open, and what it was asked to do. */
  remoteControl: { action: RemoteAction } | null;
  /** Whether each chat is shared through Pengby Cloud, by session key. */
  remoteShares: Record<string, RemoteShare>;
  memoryOpen: boolean;
  settingsTarget: string | null;
  settingsRevision: number;
  searchOpen: boolean;
  fileRequest: {
    connection: string;
    path: string;
    sequence: number;
    mode?: "preview" | "code";
    version?: string;
    thread?: string;
    preview?: boolean;
    action?: "file" | "folder";
    /** Opened from a link in a reply or a Markdown file; `line` is where to put the cursor. */
    link?: boolean;
    /** The agent's preview tool opened it, not the person: it does not come
     * in front of a side chat that shares its place. */
    automatic?: boolean;
    /** `path` is named from the chat home, as previews name it, rather
     * than from the chat's own folder. */
    fromHome?: boolean;
    line?: number;
  } | null;
  terminal: boolean;
  ready: boolean;
  /** The project's model choices are still on their way: the server may
   * wait up to 10 s for a signed-in provider's list. */
  catalogLoading: boolean;
  openingProject: string;
  /** What `openingProject` opens on is a new chat. */
  openingNewChat: boolean;
  /** Where the chat home is, made or not, and its location ID (see
   * `chatHomeLocation`); empty until the window has booted. */
  chatHomeAt: { id: string; workspace: string };
  /** A switch to another project or checkout is under way, from the click
   * on, before `openingProject` names it. */
  switching: boolean;
  openingChat: number;
  loadingChat: number;
  projectFailure: {
    input: Parameters<typeof window.haarness.connect>[0];
    message: string;
  } | null;
  error: string;
  permissionErrors: Record<string, Record<string, string>>;
  notice: string;
  /** "blocked" when the notice says something was not done, such as a link that did not open. */
  noticeTone: "done" | "blocked";
  /** The latest answer of a text or workflow command, and the goal's latest
   * message, by session key, until the chat sends again or it is dismissed. */
  commandNotes: Record<string, CommandNote | undefined>;
  /** The workflow window: on a run, on a workflow to start, or on its list. */
  workflows: { run?: string; start?: string } | null;
  /** The chat being exported. */
  exporting: { id: string; title: string } | null;
  /** The chats of Claude Code are listed, to bring one over. */
  importing: boolean;
  connectionStatus: string;
  drafts: Record<string, string>;
  catalogVersion: number;
}
/** `saved` is the settings index.tsx read before the first render. */
/** Whether a chat of This computer was running or waiting at last look. */
const HOME_BUSY = "chat-home-busy:v1";
function createApp(saved?: Preferences) {
  const [state, set] = createStore<State>({
    modelRecents: [],
    approvalModes: {},
    approvalShared: {},
    ordering: {},
    expandedProjects: {},
    worktreeViews: {},
    expandedLocations: {},
    projectMeta: {},
    sidebarLayout: "project",
    connection: null,
    recent: [],
    servers: [],
    activeServer: "local",
    remoteProjectRequest: null,
    // The window opens in its saved theme, palette, text size and language,
    // never the defaults first.
    preferences: { ...defaults, ...saved },
    version: "",
    platform: "",
    doubleClick: 500,
    fullScreen: false,
    update: { method: "off", status: "idle", checking: false },
    selected: "",
    tabs: [],
    preview: "",
    items: [],
    threads: [],
    turns: [],
    permissions: [],
    questions: [],
    elicitations: [],
    planReviews: [],
    streams: {},
    tasks: {},
    reviews: {},
    shellCommands: {},
    commandOutput: {},
    commandsListed: {},
    commandsGone: {},
    providers: [],
    agents: [],
    commands: [],
    engines: [],
    engineDefaults: {},
    limits: {},
    handoff: null,
    modelPick: "",
    enginesRead: false,
    draftEngine: "",
    panel: "chat",
    settings: null,
    connect: null,
    remoteControl: null,
    remoteShares: {},
    memoryOpen: false,
    settingsTarget: null,
    settingsRevision: 0,
    searchOpen: false,
    fileRequest: null,
    terminal: false,
    ready: false,
    catalogLoading: false,
    openingProject: "",
    openingNewChat: false,
    chatHomeAt: { id: "", workspace: "" },
    switching: false,
    openingChat: 0,
    loadingChat: 0,
    projectFailure: null,
    error: "",
    permissionErrors: {},
    notice: "",
    noticeTone: "done",
    commandNotes: {},
    workflows: null,
    exporting: null,
    importing: false,
    connectionStatus: "",
    drafts: {},
    catalogVersion: 0,
  });
  let generation = 0,
    selection = 0,
    subscription = "",
    reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let navigation = 0;
  let hydration = 0,
    connectAttempt = 0,
    stopped = false;
  const reconnectWait = createReconnectWait();
  /** A reconnect waits for its timer, due at `retryDue`. */
  let retryPending = false,
    retryDue = 0;
  /** The open project lost its connection and is connecting again (not the
   * first connection of a project being opened). */
  let recovering = false;
  /** A quiet subscription is being asked for (`resubscribe`). */
  let renewing = false;
  /** A stream main said opened before its subscription was known here. */
  let openedEarly = "";
  const journals = new Set<T.EventEnvelope[]>();
  /** Replies' streamed words, drawn once a frame. */
  const deltas = createDeltaBatch((events) =>
    batch(() => {
      for (const event of events) reduceEvent(state, set, event);
    }),
  );
  onCleanup(() => deltas.drop());
  /** Previews that came up by themselves, or were in the chat before: none does twice. */
  const openedPreviews = new Set<string>();
  /** The chats looked at last, which show at once when they are opened again. */
  const history = createThreadItems({
    read: (connection, thread) => window.haarness.api<T.Item[]>(connection, "listItems", [thread]),
  });
  /** Shows what a read of the open chat brought. What did not change stays
   * the same object, so a chat already on screen is not drawn again. */
  function showItems(items: T.Item[]) {
    const shown = unwrap(state.items);
    const next = sameItems(shown, items);
    if (next !== shown) set("items", next);
  }
  /** What the projects left last offered, for the way back to them. */
  const offers = new Map<string, Pick<State, "providers" | "agents" | "commands">>();
  /** Whose models, agents and commands the lists are: a project being opened
   * has those of the one before until its own are in. */
  let offersOf = "";
  let tabHistory: string[] = [];
  let lastCursor = 0,
    lastInstance = "",
    forceSnapshot = true;
  /** Recent workflow runs as last updated, for a command answer that
   * arrives after its run moved on. */
  const workflowRuns = new Map<string, T.WorkflowRun>();
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;
  const shareRevisions = shareOrder();
  let leaveSettings: () => Promise<boolean> = async () => true;
  let leaveWorkspace: () => Promise<boolean> = async () => true;
  let menuHandler: (data: unknown) => void = () => {};
  const [registrations, setRegistrations] = createSignal<
    Record<string, () => SearchEntry[]>
  >({});
  function registerSearch(id: string, entries: () => SearchEntry[]) {
    setRegistrations((value) => ({ ...value, [id]: entries }));
    onCleanup(() =>
      setRegistrations((value) => {
        if (value[id] !== entries) return value;
        const next = { ...value };
        delete next[id];
        return next;
      }),
    );
  }
  const api = <V,>(method: string, ...args: unknown[]) => {
    if (!state.connection) throw new Error("Open project first");
    return window.haarness.api<V>(state.connection.id, method, args);
  };
  const native = <V,>(input: Record<string, unknown>) => {
    if (!state.connection) throw new Error("Open project first");
    return window.haarness.native<V>(state.connection.id, input);
  };
  const work = createChatWork({
    connection: () => state.connection?.info && { id: state.connection.id, capabilities: state.connection.info.capabilities },
    connected: () => state.connectionStatus === "Connected",
    selected: () => state.selected,
    call: (connection, method, args) => window.haarness.api(connection, method, args),
    storage: (key, value) => window.haarness.storage(key, value),
  });
  const swarm = createSwarm({
    connection: () => state.connection?.info && { id: state.connection.id, capabilities: state.connection.info.capabilities },
    connected: () => state.connectionStatus === "Connected",
    selected: () => state.selected,
    call: (connection, method, args) => window.haarness.api(connection, method, args),
  });
  function notify(text: string, tone: State["noticeTone"] = "done") {
    batch(() => {
      set("notice", text);
      set("noticeTone", tone);
    });
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => set("notice", ""), 5000);
  }
  /** Shows a failure in the error banner, which says it in plain words
   * (`errorText`); a cancelled request leaves the banner as it was. */
  function showError(error: unknown) {
    if (programError(error)) console.error("Unexpected error", error);
    if (!cancelled(error)) set("error", error instanceof Error ? error.message : String(error));
  }
  async function run<V>(operation: () => Promise<V>): Promise<V | undefined> {
    set("error", "");
    try {
      return await operation();
    } catch (error) {
      showError(error);
      return undefined;
    }
  }
  let approvalRevision = 0;
  function permissionError(id: string) {
    return state.permissionErrors[state.connection?.id ?? ""]?.[id];
  }
  function recordPermissionError(
    connection: string,
    id: string,
    error: unknown,
  ) {
    if (cancelled(error)) return;
    set("permissionErrors", connection, {
      ...state.permissionErrors[connection],
      [id]: errorLine(error),
    });
  }
  function retainPermissionErrors(
    connection: string,
    pending: T.PendingPermissionInfo[],
  ) {
    const ids = new Set(pending.map((request) => request.permissionId));
    set(
      "permissionErrors",
      connection,
      reconcile(
        Object.fromEntries(
          Object.entries(state.permissionErrors[connection] ?? {}).filter(
            ([id]) => ids.has(id),
          ),
        ),
      ),
    );
  }
  let modelSave = Promise.resolve<unknown>(undefined);
  const modelShare = createModelShare((connection, method, args) => window.haarness.api(connection, method, args));
  /** `connection` is where the person picked it: another project may be on
   * screen by now, and its server is not told. */
  async function rememberModel(value: ModelKey, connection = state.connection?.id) {
    if (state.connection?.id === connection) void modelShare.picked(state.connection, value);
    const recent = readModelRecents([
      value,
      ...state.modelRecents.filter(
        (item) =>
          item.provider !== value.provider || item.model !== value.model,
      ),
    ]);
    set("modelRecents", recent);
    modelSave = modelSave
      .catch(() => {})
      .then(() => window.haarness.storage("model-recents:v1", recent));
    await modelSave;
  }
  let approvalSave = Promise.resolve<unknown>(undefined);
  /** The server answers for chats in Auto, so every window and the phone
   * agree; this client only shows and changes the setting. */
  function sharedApprovals(connection = state.connection?.id ?? "") {
    return (
      !!connection &&
      connection === state.connection?.id &&
      !!state.connection?.info.capabilities.includes("approval-mode.v1")
    );
  }
  function rememberApprovalMode(connection: string, info: T.ApprovalModeInfo) {
    set("approvalShared", connection, (current) => ({
      ...current,
      [info.threadId]: info,
    }));
  }
  async function loadApprovalMode(connection: string, thread: string) {
    try {
      const info = await window.haarness.api<T.ApprovalModeInfo>(
        connection,
        "getApprovalMode",
        [thread],
      );
      rememberApprovalMode(connection, info);
      return info;
    } catch {
      return undefined;
    }
  }
  async function saveApprovalModes() {
    const value = savedApprovalModes(unwrap(state.approvalModes));
    approvalSave = approvalSave
      .catch(() => {})
      .then(() => window.haarness.storage("approval-modes:v1", value));
    await approvalSave;
  }
  /** Whether the server shown offers Yolo (`approval-mode.yolo.v1`). */
  function yoloOffered(connection = state.connection?.id ?? "") {
    return (
      sharedApprovals(connection) &&
      !!state.connection?.info.capabilities.includes(YOLO_CAPABILITY)
    );
  }
  /** The approval mode of `thread`, or of a new chat when there is none. */
  function approvalMode(
    connection = state.connection?.id ?? "",
    thread = state.selected,
  ): Mode {
    if (sharedApprovals(connection))
      return thread
        ? readMode(state.approvalShared[connection]?.[thread]?.mode)
        : newChatMode(
            state.approvalModes,
            connection,
            state.connection?.info.defaultApprovalMode,
            yoloOffered(connection),
          );
    // A server that does not keep modes has Auto and Review only, answered
    // by this window.
    return localApprovalMode(
      state.approvalModes,
      connection,
      thread,
      connection === state.connection?.id
        ? state.threads
        : (indexes()[connection]?.threads ?? []),
    ) === "review"
      ? "review"
      : "auto";
  }
  async function setApprovalMode(
    mode: Mode,
    connection = state.connection?.id ?? "",
    thread = state.selected,
  ) {
    if (!connection) return;
    // A server without Yolo is never asked for it.
    if (mode === "yolo" && !yoloOffered(connection)) return;
    approvalRevision++;
    if (thread && sharedApprovals(connection)) {
      const revision = state.approvalShared[connection]?.[thread]?.revision;
      try {
        rememberApprovalMode(
          connection,
          await window.haarness.api<T.ApprovalModeInfo>(
            connection,
            "setApprovalMode",
            [thread, { mode, ...(revision ? { revision } : {}) }],
          ),
        );
      } catch (error) {
        await loadApprovalMode(connection, thread);
        // Changed elsewhere; any other refusal (one the server could not
        // tell the sender of, say) is said in the server's own words.
        if (/another window/i.test(String(error)))
          notify(t("Approvals changed in another window. Try again."));
        else throw error;
      }
      return;
    }
    set("approvalModes", connection, {
      ...state.approvalModes[connection],
      [thread || "*"]: mode,
    });
    await saveApprovalModes();
  }
  /** Allow `request` once and turn Auto on; true when the request had been
   * answered already (Auto turns on all the same). */
  async function allowOnceAndAuto(request: T.PendingPermissionInfo) {
    const connection = state.connection?.id;
    if (!connection || !canAutoApprove(request)) return false;
    const revision = approvalRevision;
    const selected = state.selected;
    return await approveAndEnable({
      settled: alreadySettled,
      reply: () =>
        window.haarness.api(connection, "replyPermission", [
          request.permissionId,
          { decision: "once" },
        ]),
      acknowledge: () =>
        autoRespond.acknowledge(connection, request.permissionId),
      current: () =>
        revision === approvalRevision &&
        connection === state.connection?.id &&
        selected === state.selected,
      enable: () =>
        setApprovalMode(
          "auto",
          connection,
          selected || request.rootThreadId || request.threadId,
        ),
    });
  }
  const autoRespond = createAutoApprover({
    enabled: (connection, request, threads) =>
      autoApproval(
        state.approvalModes,
        connection,
        request.threadId,
        threads,
        request.rootThreadId,
      ),
    reply: (connection, id) =>
      window.haarness.api(connection, "replyPermission", [
        id,
        { decision: "once" },
      ]),
    failed: async (connection, request, error) => {
      // Another window/client may win the reply race. Only a request that
      // still needs an answer is a failure the user must review.
      try {
        const pending = await window.haarness.api<T.PendingPermissionInfo[]>(
          connection,
          "listPermissions",
          [],
        );
        if (!pending.some((item) => item.permissionId === request.permissionId))
          return;
      } catch {
        /* An unreachable server still needs attention. */
      }
      recordPermissionError(
        connection,
        request.permissionId,
        `Auto approval failed. Review the request manually. ${errorLine(error)}`,
      );
    },
  });
  /** What `thread` can do. A chat that says nothing of it, as on a server
   * without engines, can do everything Pengby's own chats can. */
  const capabilitiesForThread = (thread: T.Thread | null | undefined) =>
    threadCapabilities(thread, state.engines);
  let catalogRequest = 0;
  /** The newest catalog read, settled or not. */
  let latestCatalog: Promise<void> = Promise.resolve();
  /** The catalog an opening project is still loading. */
  let catalogLoad: Promise<void> | undefined;
  function catalogs(force = false, knownInfo?: T.ServerInfo) {
    const read = readCatalogs(force, knownInfo);
    latestCatalog = read.catch(() => {});
    return read;
  }
  /** Settles once the newest catalog read has: a read overtaken by a later
   * one (an `assets.updated` meanwhile) sets nothing itself. */
  async function catalogsIn() {
    for (let seen; seen !== latestCatalog; ) {
      seen = latestCatalog;
      await seen;
    }
  }
  /** A chat in This computer has its own folder, whose workflows join the
   * commands (`/workflow`), so they are listed for that chat. */
  const commandQuery = (): { threadId?: string } =>
    state.connection?.chatHome && state.selected ? { threadId: state.selected } : {};
  /** The commands for `query`. A chat whose folder cannot be read now (it
   * was replaced by a link) has no workflows of its own to offer: the
   * commands without them, and nothing to say about it. */
  const readCommands = (query: { threadId?: string }) =>
    api<T.CommandInfo[]>("commands", query).catch((error) => {
      if (!query.threadId) throw error;
      return api<T.CommandInfo[]>("commands", {});
    });
  // Another chat there has other workflows: its commands are read again.
  let commandRead = 0;
  createEffect(
    on(
      () => (state.connection?.chatHome ? state.connection.id + "\n" + state.selected : ""),
      (key) => {
        if (!key) return;
        const read = ++commandRead;
        const connection = state.connection?.id;
        const query = commandQuery();
        void readCommands(query)
          .then((commands) => {
            if (
              read === commandRead &&
              state.connection?.id === connection &&
              (state.selected || undefined) === query.threadId
            )
              set("commands", commands);
          })
          .catch(() => {});
      },
      { defer: true },
    ),
  );
  /** The settings files the server cannot read now, set whole: the info
   * leaves the list out when every file reads, and a merge would keep the
   * old one. */
  let settingsFailures = 0;
  const setConfigErrors = (errors: T.ServerInfo["configErrors"]) => {
    if (state.connection) set("connection", "info", "configErrors", errors ?? []);
  };
  async function readCatalogs(force: boolean, knownInfo?: T.ServerInfo) {
    const failures = settingsFailures;
    const request = ++catalogRequest;
    const current = generation;
    const values = await Promise.all([
      api<T.ProviderInfo[]>(
        force &&
          state.connection?.info.capabilities.includes("providers.refresh.v1")
          ? "refreshProviders"
          : "providers",
      ),
      api<T.AgentProfile[]>("agents"),
      readCommands(commandQuery()),
      knownInfo ?? api<T.ServerInfo>("info"),
    ]);
    if (current !== generation || request !== catalogRequest) return;
    // One change: nothing sees new models with the old configured level.
    batch(() => {
      offersOf = state.connection?.id ?? "";
      set("providers", values[0]);
      set("agents", values[1]);
      set("commands", values[2]);
      if (state.connection) set("connection", "info", values[3]);
      // Unless a file broke after the server gave this answer.
      if (failures === settingsFailures) setConfigErrors(values[3].configErrors);
      set("catalogVersion", (n) => n + 1);
    });
  }
  /** What the chat on screen can do, or the new one its message box starts. */
  const composerCapabilities = () => {
    const thread = state.threads.find((item) => item.id === state.selected);
    if (state.selected || !state.draftEngine) return capabilitiesForThread(thread);
    return engineCapabilities(state.engines.find((engine) => engine.id === state.draftEngine));
  };
  const localModelsOffered = () => !!state.connection?.info.capabilities.includes(RUNNER);
  /** Has the chat on screen, or the next one, answer with Pengby Model
   * Runner's `model`, and shows it. */
  async function useLocalModel(model: string) {
    const listed = () =>
      state.providers.some((item) => item.id === RUNNER_PROVIDER && item.models.some((entry) => entry.id === model));
    const current = generation;
    // The runner or the model may be newer than the lists.
    if (!listed()) {
      await catalogs(true);
      await catalogsIn();
    }
    // The server finds a runner a few seconds after it starts, and says so.
    for (const end = Date.now() + 10_000; !listed() && Date.now() < end; ) {
      await new Promise((resolve) => setTimeout(resolve, 100));
      // Closing the page meanwhile takes the choice back.
      if (current !== generation || !state.settings) return;
    }
    if (!listed()) throw new Error(t("Pengby is still adding {model}. Try again in a moment.", { model }));
    batch(() => {
      set("modelPick", RUNNER_PROVIDER + "/" + model);
      set("settings", null);
      set("settingsTarget", null);
    });
  }
  const enginesOffered = () => !!state.connection?.info.capabilities.includes(ENGINES);
  let engineRequest = 0;
  let versionReads = 0;
  /** Reads the server's engines. A failed read leaves the list as it was: an
   * engine is never the reason a project does not open. The server only looks
   * at files for it, unless `versions` has it run the programs it finds to
   * learn theirs, which is for a person looking at their engines. */
  async function readEngines({ versions = false, info = state.connection?.info } = {}) {
    const request = ++engineRequest;
    const current = generation;
    if (!info?.capabilities.includes(ENGINES)) {
      set({ engines: [], enginesRead: !!info });
      return;
    }
    if (versions) versionReads++;
    // One that overtakes a read of the versions brings them as well.
    const listed = await api<T.EngineInfo[]>("listEngines", versionReads ? { versions: true } : {}).catch(() => undefined);
    if (versions) versionReads--;
    if (current !== generation) return;
    if (listed && request === engineRequest) landEngines(listed);
    set("enginesRead", true);
  }
  function landEngines(listed: T.EngineInfo[]) {
    const before = new Map(unwrap(state.engines).map((engine) => [engine.id, engine]));
    batch(() => {
      // Nothing asked the engine yet: a mode it has now is a setting.
      for (const engine of listed)
        if (!wasAsked(engine))
          set("engineDefaults", engine.id, { mode: engine.defaultMode ?? "" });
      set("engines", listed.map((engine) => keepAnswers(before.get(engine.id), engine)));
    });
  }
  function landEngine(engine: T.EngineInfo) {
    // A list on its way was read before this.
    engineRequest++;
    const known = state.engines.some((item) => item.id === engine.id);
    landEngines(
      known
        ? unwrap(state.engines).map((item) => (item.id === engine.id ? engine : item))
        : [...unwrap(state.engines), engine],
    );
  }
  async function engineCall<R>(call: () => Promise<R>, land: (value: R) => void) {
    const current = generation;
    const value = await call();
    if (current === generation) land(value);
    return value;
  }
  /** Asks an engine about itself: its models, account and allowances. */
  const probeEngine = (id: string, refresh = false) =>
    engineCall(() => api<T.EngineInfo>("probeEngine", id, { refresh }), landEngine);
  const updateEngine = (id: string, change: T.UpdateEngineRequest) =>
    engineCall(() => api<T.EngineInfo>("updateEngine", id, change), landEngine);
  const addEngine = (request: T.CreateEngineRequest) =>
    engineCall(() => api<T.EngineInfo>("addEngine", request), landEngine);
  const removeEngine = (id: string) =>
    engineCall(
      () => api<void>("removeEngine", id),
      () => {
        engineRequest++;
        set("engines", (engines) => engines.filter((engine) => engine.id !== id));
      },
    );
  /** The engines that came on by themselves and were not seen yet. */
  const engineDiscovery = createEngineDiscovery({
    server: () => (enginesOffered() ? state.activeServer : ""),
    engines: () => state.engines,
    storage: (key, value) => window.haarness.storage(key, value),
    turn: (id, enabled) => updateEngine(id, { enabled }),
  });
  /** Stops on their way, so one chat's never holds up another. */
  const stops = createStops();
  const stopKey = (thread: string) => sessionKey(state.connection?.id ?? "", thread);
  /** The engines a chat may start on. One just turned off is out at once,
   * and one turned on is in when the server has it. */
  const enabledDirectEngines = () =>
    directEngines(state.engines).filter((engine) => engineDiscovery.isOn(engine));
  /** Engines asked on their own in this window, so one that cannot answer is
   * not started again each time a list opens. */
  const asked = new Set<string>();
  /** The engines asked now, by id: their models are on the way. */
  const [asking, setAsking] = createSignal<readonly string[]>([]);
  /** Asks, quietly and once, every engine a chat could run on that has not
   * said yet which models it has. */
  function askEngines() {
    for (const engine of directEngines(state.engines)) {
      const key = [state.connection?.id, engine.id, engine.binary, engine.configDir].join("\n");
      if (wasAsked(engine) || asked.has(key)) continue;
      asked.add(key);
      setAsking((ids) => [...ids, engine.id]);
      void probeEngine(engine.id)
        .catch(() => {})
        .finally(() => setAsking((ids) => ids.filter((id) => id !== engine.id)));
    }
  }
  /** The agents' shell commands: those running in any chat, for the
   * sidebar, and every one of `thread`'s tree the server still lists, for its
   * rows and its Still running panel. None from an older server. */
  async function readShellCommands(thread: string) {
    if (!state.connection?.info.capabilities.includes(BACKGROUND_COMMANDS)) return [];
    const [running, listed] = await Promise.all([
      api<T.ShellCommandInfo[]>("activeShellCommands"),
      thread ? api<T.ShellCommandInfo[]>("listShellCommands", thread) : [],
    ]);
    return [...running, ...listed];
  }
  /** What MCP servers ask the person for. None from an older server. */
  async function readElicitations() {
    if (!state.connection?.info.capabilities.includes(MCP_ELICITATION)) return [];
    return api<T.PendingElicitationInfo[]>("listElicitations");
  }
  /** The plans agents wait for a decision on. None from an older server, or
   * from one that lets this window only read them. */
  async function readPlanReviews() {
    if (!state.connection?.info.capabilities.includes(PLAN_REVIEWS)) return [];
    return api<T.PendingPlanReview[]>("listPlanReviews");
  }
  async function refresh() {
    const connection = state.connection?.id;
    if (!connection) throw new Error("Open project first");
    const current = generation;
    const journal: T.EventEnvelope[] = [];
    journals.add(journal);
    const listed = state.selected;
    try {
      const values = await Promise.all([
        api<T.Thread[]>("listThreads", { archived: true }),
        api<T.Turn[]>("activeTurns"),
        api<T.PendingPermissionInfo[]>("listPermissions"),
        api<T.PendingQuestionInfo[]>("listQuestions"),
        // A failed read leaves the commands as they were: rows still show
        // what their chat's checkpoints say.
        readShellCommands(listed).catch(() => undefined),
        readElicitations(),
        readPlanReviews(),
      ]);
      if (current !== generation) return;
      history.retain(values[0]);
      batch(() => {
        set("threads", reconcile(values[0], { key: "id" }));
        set("turns", reconcile(values[1], { key: "id" }));
        set("permissions", values[2]);
        set("questions", values[3]);
        // By id, so the card a person is filling in is not built again.
        set("elicitations", reconcile(values[5], { key: "id" }));
        keepElicitations(connection, values[5]);
        set("planReviews", reconcile(values[6], { key: "id" }));
        keepPlans(connection, values[6]);
        if (values[4]) {
          set(
            "shellCommands",
            reconcile(Object.fromEntries(values[4].map((command) => [command.id, command]))),
          );
          if (listed && state.connection?.info.capabilities.includes(BACKGROUND_COMMANDS))
            set("commandsListed", listed, true);
        }
        // Replay before painting so an old snapshot cannot briefly hide a live
        // activity or approval, then recreate it from the newer events.
        for (const event of journal)
          if (!event.type.endsWith("_delta") && event.type !== "item.created")
            reduceEvent(state, set, event);
        retainPermissionErrors(connection, state.permissions);
      });
    } finally {
      journals.delete(journal);
    }
  }
  async function choose(
    id: string,
    panel: State["panel"] = "chat",
    options: { fresh?: boolean; tab?: TabOpen } = {},
  ) {
    if (state.selected === id) {
      set("panel", panel);
      if (options.tab === "keep") keepTab(id);
      return;
    }
    // The project it is in was left meanwhile: there is nowhere to open it.
    const connection = state.connection?.id;
    if (!connection) return;
    const current = ++selection;
    const next = openTab(state.tabs, state.preview, id, options.tab);
    // Double-clicked while it opened: the preview it takes is kept. Only this
    // chat consumes the mark; a project opening first chooses its own.
    if (keepNext === id) {
      if (next.preview === id) next.preview = "";
      keepNext = "";
    }
    // The preview this chat replaces leaves the tab strip; its slot in a
    // saved tab order goes to this chat.
    const replaced = next.preview === id && state.preview !== id && !next.tabs.includes(state.preview)
      ? state.preview
      : "";
    const slot = replaced
      ? takeSlot(state.ordering[tabOrderScope(connection)], replaced, id)
      : undefined;
    const kept = keptTabs(state.tabs, state.preview);
    tabHistory = [...tabHistory.filter((tab) => tab !== id && tab !== replaced), id];
    const known = options.fresh ? undefined : history.peek(id);
    batch(() => {
      // A chat created just now (see `freshChat`) has no history to load, so
      // its composer stays in view while the first message goes out.
      set("loadingChat", options.fresh ? 0 : current);
      set("selected", id);
      set("items", []);
      set("panel", panel);
      if (!sameTabs(state.tabs, next.tabs)) set("tabs", next.tabs);
      set("preview", next.preview);
      if (slot) set("ordering", tabOrderScope(connection), slot);
    });
    // A chat looked at before shows at once, in the same frame, and is read
    // again behind it. Its rows follow an empty list: none is the other chat's
    // row with new words in it, which would keep what was open or measured there.
    if (known)
      batch(() => {
        set("loadingChat", 0);
        set("items", known);
      });
    if (!sameTabs(kept, keptTabs(state.tabs, state.preview))) rememberTabs(connection);
    if (slot) void saveOrdering();
    // Remembered as soon as it is chosen, not once its history has loaded: a
    // reload or quit in between brought back the chat shown before.
    void window.haarness.storage("session:" + connection, id);
    // The chat's commands, the ones that ended lately too, for its rows.
    if (state.connection?.info.capabilities.includes(BACKGROUND_COMMANDS))
      void api<T.ShellCommandInfo[]>("listShellCommands", id)
        .then((commands) => {
          if (current !== selection || state.connection?.id !== connection) return;
          batch(() => {
            for (const command of commands) {
              const known = state.shellCommands[command.id];
              const next = laterCommand(known, command);
              if (next !== known) set("shellCommands", command.id, reconcile(next));
            }
            set("commandsListed", id, true);
          });
        })
        .catch(() => {});
    if (options.fresh) return;
    const read = history.load(id).then((items) => {
      if (items && current === selection) showItems(items);
    });
    // On screen already, it is there for whoever waits for it.
    if (known) {
      void read.catch((error) => {
        if (current === selection) showError(error);
      });
      return;
    }
    try {
      await read;
    } finally {
      if (state.loadingChat === current) set("loadingChat", 0);
    }
  }

  /** A chat of the open project is being pressed: its history is read while
   * the button is still down, and the click that opens it finds it there. */
  function prepareChat(connection: string, id: string) {
    if (id === state.selected || !projectOpen(connection)) return;
    void history.load(id).catch(() => {
      /* Opening it asks again, and says what is wrong. */
    });
  }
  /** Open chat tabs outlast a reload or relaunch, as the selected chat does.
   * The preview is not among them: it comes back only as the selected chat. */
  function rememberTabs(connection: string) {
    void window.haarness.storage(tabsKey(connection), keptTabs(state.tabs, state.preview));
  }
  /** A double-click on a chat can land before the chat it opens is chosen
   * (another project's opens first); the next navigation elsewhere drops it. */
  let keepNext = "";
  /** Turns the preview `id` into a tab that stays, or the chat being opened
   * now when it becomes the preview. */
  function keepTab(id: string) {
    if (!id || state.preview !== id) {
      if (id && state.selected !== id) keepNext = id;
      return;
    }
    set("preview", "");
    if (state.connection) rememberTabs(state.connection.id);
  }
  // A preview becomes a tab of its own once it is used: a draft there (text,
  // attachments or context chips such as a folded paste), work running
  // there, or an approval or a question waiting for an answer.
  createEffect(() => {
    const id = state.preview;
    const connection = state.connection?.id;
    if (!id || !connection) return;
    const key = sessionKey(connection, id);
    const root = (thread: string) => conversationRoot(state.threads, thread);
    if (
      !!state.drafts[key] ||
      !!attachmentDraft(key)?.length ||
      !!contexts()[key]?.length ||
      state.turns.some((turn) => turn.threadId === id || root(turn.threadId) === id) ||
      [...state.permissions, ...state.questions, ...state.elicitations, ...state.planReviews].some(
        (item) => (item.rootThreadId ?? item.threadId) === id,
      )
    )
      untrack(() => keepTab(id));
  });
  // A chat archived while its tab waits behind another (from the sidebar,
  // Archive chats or another window) leaves the tab strip with its sidebar
  // row. The chat on screen stays open, with its archived notice and Restore.
  let unarchived = new Set<string>();
  createEffect(() => {
    const archived = newlyArchived(unarchived, state.threads);
    unarchived = unarchivedChats(state.threads);
    untrack(() => {
      const closing = archived.filter(
        (id) => id !== state.selected && state.tabs.includes(id),
      );
      if (!closing.length || !state.connection) return;
      batch(() => {
        set("tabs", (tabs) => tabs.filter((tab) => !closing.includes(tab)));
        if (closing.includes(state.preview)) set("preview", "");
      });
      tabHistory = tabHistory.filter((tab) => !closing.includes(tab));
      rememberTabs(state.connection.id);
    });
  });
  async function closeTab(id: string) {
    stopOpening();
    batch(() => {
      set("tabs", (tabs) => tabs.filter((tab) => tab !== id));
      if (state.preview === id) set("preview", "");
    });
    if (state.connection) rememberTabs(state.connection.id);
    tabHistory = tabHistory.filter((tab) => state.tabs.includes(tab));
    if (state.selected !== id) return;
    const next = tabHistory.at(-1) ?? state.tabs.at(-1);
    if (next) {
      await choose(next);
    } else {
      selection++;
      batch(() => {
        set("loadingChat", 0);
        set("selected", "");
        set("items", []);
      });
      if (state.connection)
        await window.haarness.storage("session:" + state.connection.id, "");
    }
  }
  /** Connects the open project again after `reconnectWait`'s wait. One wait
   * at a time: the end of a stream and the server's resync ask for the same
   * reconnect. `restart` begins a new wait, after a wake or a reset. */
  function reconnect(restart = false) {
    if (stopped || !state.connection) return;
    recovering = true;
    set("connectionStatus", "Reconnecting…");
    if (retryPending && !restart) return;
    clearTimeout(reconnectTimer);
    retryPending = true;
    const delay = reconnectWait.next();
    retryDue = Date.now() + delay;
    reconnectTimer = setTimeout(() => {
      retryPending = false;
      const attempt = hydrate();
      // A later attempt (a signal's, or another project's) replaced this one:
      // its late failure says nothing about the connection now.
      const operation = hydration;
      void attempt.catch((error) => {
        if (stopped || operation !== hydration) return;
        showError(error);
        reconnect();
      });
    }, delay);
  }
  /** A wake (`wake`), the network coming back or the window showing again.
   * A project connecting again tries again within half a second, superseding
   * an attempt still in flight (the network may only now be back); a retry
   * already due sooner is kept. A connected project is left alone, except
   * that a wake subscribes it again quietly (`resubscribe`): its stream may
   * have died while the computer slept. */
  function hint(wake: boolean) {
    if (stopped || !state.connection) return;
    if (recovering) {
      if (retryPending && retryDue - Date.now() <= RECONNECT_BASE_MS) return;
      reconnectWait.reset();
      reconnect(true);
      return;
    }
    if (wake && state.connectionStatus === "Connected" && subscription)
      void resubscribe();
  }
  onCleanup(onReconnectHint(() => hint(false)));
  /** Subscribes the connected open project again from its last event, and
   * keeps everything it shows: it stays Connected and nothing is read again.
   * Another server instance, or a server out of reach, reconnects as a
   * dropped stream does. */
  async function resubscribe() {
    const connection = state.connection?.id;
    if (renewing || !connection) return;
    renewing = true;
    const current = generation,
      operation = ++hydration;
    // A drop meanwhile has a full reconnect of its own waiting.
    const valid = () =>
      current === generation &&
      operation === hydration &&
      !stopped &&
      !retryPending;
    try {
      const info = await api<T.ServerInfo>("info");
      if (!valid()) return;
      if (info.serverInstanceId !== lastInstance) {
        forceSnapshot = true;
        reconnectWait.ended();
        reconnect();
        return;
      }
      const previous = subscription;
      // Events of both streams meanwhile are taken once, by event ID.
      const id = await window.haarness.subscribe(connection, lastCursor);
      if (!valid()) {
        await window.haarness.unsubscribe(id);
        return;
      }
      subscription = id;
      if (openedEarly === id) reconnectWait.opened();
      openedEarly = "";
      if (previous) await window.haarness.unsubscribe(previous);
    } catch {
      if (!valid()) return;
      reconnectWait.ended();
      reconnect();
    } finally {
      renewing = false;
    }
  }
  /** Leaves an open project that was removed from the sidebar (in another
   * window, or with its server) while it reconnected: the project home of its
   * server, or of this computer when the server is gone too. Unsaved file
   * edits are asked about once; kept, they stay on screen with the project,
   * which no longer reconnects, and the next project chosen leaves it. */
  async function leaveRemovedProject() {
    recovering = false;
    clearTimeout(reconnectTimer);
    retryPending = false;
    const generationNow = generation;
    if (!(await leaveSettings()) || !(await leaveWorkspace())) return;
    if (generationNow !== generation) return;
    const server = serverAfterRemoval(servers(), state.activeServer);
    await clearWorkspace(server);
    // On this computer a chat needs no project.
    if (server === localServer.id && generationNow + 1 === generation)
      await openChatHome();
  }
  async function hydrate(knownInfo?: T.ServerInfo) {
    const current = generation,
      operation = ++hydration;
    const valid = () =>
      current === generation && operation === hydration && !stopped;
    clearTimeout(reconnectTimer);
    retryPending = false;
    set("connectionStatus", "Connecting…");
    const previous = subscription;
    subscription = "";
    if (previous) await window.haarness.unsubscribe(previous);
    // Which run of the server the window read before, by value: a reconnect
    // below updates the connection's info in place.
    const known = state.connection?.info.serverInstanceId;
    let info: T.ServerInfo;
    try {
      info = knownInfo ?? (await api<T.ServerInfo>("info"));
    } catch (error) {
      if (!valid()) return;
      if (!state.connection) throw error;
      // Removed from the sidebar meanwhile (here or in another window), the
      // project is left as a removal leaves it, not reconnected forever.
      const gone = () => void leaveRemovedProject();
      const id = state.connection.id;
      if (!state.recent.some((item) => item.id === id)) return gone();
      const view = await window.haarness.connect({ recent: id });
      if (!valid()) return;
      if (!view) return gone();
      set("connection", reconcile(view));
      info = view.info;
    }
    if (!valid()) return;
    setConfigErrors(info.configErrors);
    // The window's models, commands and the server's configured reasoning
    // level came from the run that answered when the project opened.
    if (serverRestarted(known, info.serverInstanceId))
      void catalogs(false, info).catch((error) => {
        // An attempt a newer one replaced says nothing.
        if (valid()) showError(error);
      });
    // Engines can change while no event could say so.
    void readEngines({ info });
    const resumes = () => !forceSnapshot && lastInstance === info.serverInstanceId;
    // Every read below is of a time after the event the stream goes on from.
    // What was read before is too while the same run goes on from the last
    // event seen here; a project being opened was judged by `enter`.
    const followed = !!knownInfo || resumes();
    if (!followed) history.clear();
    const selected = state.selected;
    const [items] = await Promise.all([selected ? history.load(selected, true) : undefined, refresh()]);
    if (!valid()) return;
    if (items && selected === state.selected) showItems(items);
    const resume = resumes();
    if (!resume) {
      if (followed && !knownInfo) history.clear();
      deltas.drop();
      set("streams", {});
      set("tasks", {});
    }
    // A restarted server has no pause. A first connection learns of one from
    // the words it hands over (App), which may already have answered.
    if (lastInstance && lastInstance !== info.serverInstanceId)
      set("computerPaused", undefined);
    const cursor = resume ? lastCursor : (info.eventCursor ?? 0);
    lastInstance = info.serverInstanceId;
    lastCursor = cursor;
    forceSnapshot = false;
    const connection = state.connection?.id;
    if (!connection) return;
    const id = await window.haarness.subscribe(connection, cursor);
    if (!valid()) {
      await window.haarness.unsubscribe(id);
      return;
    }
    subscription = id;
    if (openedEarly === id) reconnectWait.opened();
    openedEarly = "";
    // Connected: a retry a signal asked for meanwhile is not needed.
    clearTimeout(reconnectTimer);
    retryPending = false;
    recovering = false;
    set("connectionStatus", "Connected");
  }
  // Replies' code links list a project's folders only while its connection
  // is up, and look again once it is back (code-links.ts).
  let linksConnection: string | undefined;
  createEffect(() => {
    const id = state.connection?.id;
    const connected = state.connectionStatus === "Connected";
    if (linksConnection && linksConnection !== id) codeLinksConnection(linksConnection, false);
    linksConnection = id;
    if (id) codeLinksConnection(id, connected);
  });
  createEffect(() => applyLanguage(state.preferences.language));
  createEffect(() => {
    if (
      state.connection &&
      state.connectionStatus === "Connected" &&
      !sharedApprovals(state.connection.id)
    )
      autoRespond(state.connection.id, state.permissions, state.threads);
  });
  createEffect(() => {
    const connection = state.connection?.id;
    const thread = state.selected;
    if (
      connection &&
      thread &&
      state.connectionStatus === "Connected" &&
      sharedApprovals(connection)
    )
      void loadApprovalMode(connection, thread);
  });
  // A server of this computer that keeps no model yet gets the last one
  // picked here, once its providers' lists are in.
  createEffect(() => {
    if (state.connection && state.connectionStatus === "Connected" && !state.catalogLoading)
      void modelShare.offer(state.connection, state.providers, state.modelRecents);
  });
  // Per-chat Auto chosen before the server kept the mode moves to the
  // server once; this device keeps only its choice for new chats.
  const movedApprovals = new Set<string>();
  createEffect(() => {
    const connection = state.connection?.id;
    if (
      !connection ||
      state.connectionStatus !== "Connected" ||
      !sharedApprovals(connection) ||
      movedApprovals.has(connection)
    )
      return;
    movedApprovals.add(connection);
    void (async () => {
      const rules = { ...(state.approvalModes[connection] ?? {}) };
      const chats = Object.keys(rules).filter((id) => id !== "*");
      if (!chats.length) return;
      for (const thread of chats) {
        if (rules[thread] === "review") continue;
        try {
          const current = await window.haarness.api<T.ApprovalModeInfo>(
            connection,
            "getApprovalMode",
            [thread],
          );
          if (!current.explicit)
            rememberApprovalMode(
              connection,
              await window.haarness.api<T.ApprovalModeInfo>(
                connection,
                "setApprovalMode",
                [
                  thread,
                  {
                    mode: rules[thread] === "yolo" && yoloOffered(connection) ? "yolo" : "auto",
                    revision: current.revision,
                  },
                ],
              ),
            );
        } catch {
          /* A deleted chat has nothing to move. */
        }
      }
      set(
        "approvalModes",
        connection,
        rules["*"] === undefined ? {} : { "*": rules["*"] },
      );
      await saveApprovalModes();
    })();
  });
  const projectConnections = new Map<string, Promise<Connection | null>>();
  function projectConnection(id: string) {
    let pending = projectConnections.get(id);
    if (!pending) {
      pending = window.haarness
        .connect({ recent: id })
        .finally(() => projectConnections.delete(id));
      projectConnections.set(id, pending);
    }
    return pending;
  }
  // Each time the account lists your computers: one renamed in Cloud takes
  // its new name, and one it no longer lists (removed from the account, or
  // of another account) is forgotten here with its saved projects; its chats
  // stay on that computer.
  createEffect(
    on(
      () => computers.revision,
      () => {
        // Signed out says nothing about which computers are still shared.
        if (computers.status !== "ready") return;
        for (const saved of state.servers) {
          if (!saved.host) continue;
          const computer = computers.items.find((item) => item.id === saved.host);
          if (!computer) void run(() => removeServer(saved.id));
          else if (saved.label !== computer.name)
            void window.haarness
              .server({ id: computer.id, action: "host", label: computer.name })
              .then((value) => set("servers", value))
              .catch(() => {});
        }
      },
      { defer: true },
    ),
  );
  // Main reaches another computer only while a window shows it.
  createEffect(
    on(
      () => state.activeServer,
      (id) => void window.haarness.server({ id, action: "shown" }).catch(() => {}),
    ),
  );
  const servers = createMemo(() => [
    localServer,
    ...state.servers,
    ...cloudServers(state.recent),
  ]);
  const currentServer = () =>
    servers().find((item) => item.id === state.activeServer) ?? localServer;
  const visibleLocations = createMemo(() =>
    serverProjects(state.recent, state.activeServer),
  );
  // A custom name replaces the catalog's label everywhere a project is shown.
  const projects = createMemo(() =>
    groupProjects(projectLocations(visibleLocations())).map((project) => {
      const name = state.projectMeta[project.id]?.name;
      return name ? { ...project, label: name } : project;
    }),
  );

  /** The chat home ("This computer") when the server shown is this
   * computer and it has been opened before: the chats started without a
   * project, each working in a folder of its own. It is never a project. */
  const chatHome = createMemo(() =>
    visibleLocations().find((location) => location.chatHome),
  );
  /** The chat home's location: as saved, or before its first opening as it
   * will be saved, so its new chat can show while its daemon starts. */
  const chatHomeLocation = (): Recent =>
    state.recent.find((item) => item.chatHome && !item.remote) ?? {
      ...state.chatHomeAt,
      label: t("This computer"),
      remote: false,
      trust: false,
      chatHome: true,
    };
  /**
   * This computer's new chat is opening (its daemon may be starting): its
   * message box is ready meanwhile, and a message sent waits for it rather
   * than for a loading screen.
   */
  const homeOpening = () =>
    state.openingNewChat &&
    !!state.chatHomeAt.id &&
    state.openingProject === chatHomeLocation().id;
  /** This computer's chats are followed live, so work running there keeps
   * its marks and its notifications: from launch when work may be going on
   * there (see `followHomeAtLaunch`), else once it has been open (or
   * opening) in this window. */
  const [homeUsed, setHomeUsed] = createSignal(false);
  createEffect(() => {
    if (state.connection?.chatHome || homeOpening()) setHomeUsed(true);
  });
  /** The busy mark last written from live state (see HOME_BUSY). */
  let homeBusy: boolean | undefined;
  /**
   * This computer is followed from launch when work may be going on there:
   * its daemon runs (read from its own record, so nothing starts for the
   * answer), or one of its chats was running or waiting for an answer when
   * Pengby last quit. Otherwise its daemon waits until it is used.
   */
  async function followHomeAtLaunch() {
    const [running, busy] = await Promise.all([
      window.haarness.chatHomeRunning().catch(() => false),
      window.haarness.storage(HOME_BUSY).catch(() => false),
    ]);
    // Read once: what was busy is followed this time, and the mark is set
    // again only by what is busy now. A chat home that cannot open is not
    // tried again at every launch after.
    if (busy === true && homeBusy === undefined)
      void window.haarness.storage(HOME_BUSY, false).catch(() => {});
    if (running || busy === true) setHomeUsed(true);
  }
  /**
   * Moves the new chat elsewhere (`move`, the folder chip's choice) with its
   * draft: typed first and a folder chosen after, the text, attachments and
   * context chips go along, unless the new chat there has a draft of its own
   * (any of the three), which then stays as it was, and so does this one.
   */
  async function moveNewChat(move: () => Promise<unknown>) {
    const fromKey = draftKey();
    const fromStored = "draft:" + newDraftScope() + ":";
    const fresh = !state.selected;
    const text = fresh ? (state.drafts[fromKey] ?? "") : "";
    const files = fresh ? attachmentDrafts.get(fromKey) : [];
    const chips = fresh ? (contexts()[fromKey] ?? []) : [];
    const result = await move();
    const toKey = draftKey();
    if ((!text.trim() && !files.length && !chips.length) || state.selected || toKey === fromKey)
      return result;
    const toStored = "draft:" + newDraftScope() + ":";
    const [own] = await Promise.all([
      state.drafts[toKey] ?? window.haarness.storage(toStored),
      loadAttachmentDraft(toKey),
      loadPromptContext(toKey),
    ]);
    if (
      (typeof own === "string" && own.trim()) ||
      attachmentDrafts.get(toKey).length ||
      contexts()[toKey]?.length ||
      draftKey() !== toKey
    )
      return result;
    await carryDraft([
      ...(text.trim()
        ? [
            {
              write: () => {
                set("drafts", toKey, text);
                return window.haarness.storage(toStored, text);
              },
              clear: () => {
                set("drafts", fromKey, "");
                return window.haarness.storage(fromStored, "");
              },
            },
          ]
        : []),
      ...(files.length
        ? [{ write: () => setAttachmentDraft(toKey, files), clear: () => setAttachmentDraft(fromKey, []) }]
        : []),
      ...(chips.length
        ? [{ write: () => setPromptContext(toKey, chips), clear: () => setPromptContext(fromKey, []) }]
        : []),
    ]);
    return result;
  }
  /**
   * What the new-chat page `from` holds besides the message just sent from
   * it (attachments and context chips added while that message's chat was
   * being made) goes to that chat, `to`, with the message box, as its text
   * does. Written there before it leaves the page, so a write that fails
   * leaves it where it was.
   */
  async function carryNewChatParts(
    from: string,
    to: string,
    sent: { files: Attachment[]; chips: PromptContext[] },
  ) {
    await Promise.all([loadAttachmentDraft(from), loadPromptContext(from), loadPromptContext(to)]);
    const files = attachmentDrafts.get(from).filter((item) => !sent.files.includes(item));
    const chips = (contexts()[from] ?? []).filter((item) => !sent.chips.includes(item));
    // The chat also holds what the sent message took, until it has gone:
    // the limits are those of the next message, without it.
    const next = <V,>(items: V[], parked: V[]) => items.filter((item) => !parked.includes(item));
    await carryDraft([
      ...(files.length
        ? [{
            write: () =>
              setAttachmentDraft(to, (items) => [...items, ...files], (items) => checkAttachments(next(items, sent.files))),
            clear: () => setAttachmentDraft(from, (items) => items.filter((item) => !files.includes(item))),
          }]
        : []),
      ...(chips.length
        ? [{
            write: () => {
              const held = contexts()[to] ?? [];
              const going = chips.reduce(addContext, next(held, sent.chips));
              const parked = held.filter(
                (item) => sent.chips.includes(item) && !going.some((value) => contextKey(value) === contextKey(item)),
              );
              return setPromptContext(to, [...parked, ...going]);
            },
            clear: () => setPromptContext(from, (contexts()[from] ?? []).filter((item) => !chips.includes(item))),
          }]
        : []),
    ]);
  }
  /** The message box shows: a project or This computer is open, or This
   * computer's new chat is opening. */
  const composerShown = () => !!state.connection || homeOpening();
  /** Settles once the opening under way (if any) has. */
  const homeOpened = () => activation?.promise.then(() => {}) ?? Promise.resolve();
  /** The chat home as the sidebar lists it: a group of one location. */
  const chatHomeGroup = createMemo(() => {
    const home = chatHome();
    return home ? { ...groupProjects([home])[0], label: t("This computer") } : undefined;
  });
  /** The folder the open chat works in when it is a chat without a
   * project, as the server names it (absolute): where its terminals open.
   * Undefined in a project, and on the new-chat screen. A delegated chat
   * works in its parent's. */
  const chatFolder = () => {
    if (!state.connection?.chatHome || !state.selected) return undefined;
    const own = state.threads.find((thread) => thread.id === state.selected);
    const root = state.threads.find(
      (thread) => thread.id === conversationRoot(state.threads, state.selected),
    );
    return own?.directory ?? root?.directory ?? undefined;
  };
  /** The same folder relative to the chat home: what the Files panel shows. */
  const chatDirectory = () =>
    state.connection?.chatHome
      ? chatFolderPath(state.connection.workspace, chatFolder())
      : undefined;
  /** How the open chat's files are asked for: a chat of This computer asks
   * for its own folder's (the server then names them from that folder, and
   * keeps every read and write inside it), any other chat for its project's. */
  const fileScope = (): { threadId?: string } =>
    state.connection?.chatHome && chatFolder() ? { threadId: state.selected } : {};
  /** A chat of This computer whose folder is not known yet (its new chat,
   * before the first message): it has no files to show or open. */
  const unfoldered = () => !!state.connection?.chatHome && !chatFolder();
  /** A path the server names from the chat home (a preview, say) as the
   * open chat names it: from its own folder; undefined outside it. */
  const fromChatHome = (path: string) => {
    if (!state.connection?.chatHome) return path;
    const folder = chatDirectory();
    if (!folder) return undefined;
    return path.startsWith(folder + "/") ? path.slice(folder.length + 1) : undefined;
  };

  /** The open project is left: what this window knows of it is kept for the
   * way back, as of the last event followed. */
  function leaveHistory() {
    const connection = state.connection?.id;
    if (connection) {
      offers.delete(connection);
      if (offersOf === connection)
        offers.set(connection, {
          providers: unwrap(state.providers),
          agents: unwrap(state.agents),
          commands: unwrap(state.commands),
        });
      if (offers.size > 8) offers.delete(offers.keys().next().value!);
    }
    history.leave(lastInstance, lastCursor);
  }
  async function clearWorkspace(server: string) {
    ++connectAttempt;
    ++generation;
    ++selection;
    ++hydration;
    activation = undefined;
    clearTimeout(reconnectTimer);
    retryPending = false;
    recovering = false;
    leaveHistory();
    const previous = subscription;
    subscription = "";
    tabHistory = [];
    batch(() => {
      set("activeServer", server);
      set("connection", null);
      set("openingProject", "");
      set("openingNewChat", false);
      set("loadingChat", 0);
      set("projectFailure", null);
      set("selected", "");
      set("items", []);
      set("tabs", []);
      set("preview", "");
      set("threads", []);
      set("turns", []);
      set("permissions", []);
      set("questions", []);
      set("elicitations", []);
      set("planReviews", []);
      deltas.drop();
      set("streams", {});
      set("tasks", {});
      set("limits", reconcile({}));
      set("computerPaused", undefined);
      set("shellCommands", {});
      set("commandOutput", {});
      set("commandsListed", {});
      set("commandsGone", {});
      offersOf = "";
      set("providers", []);
      set("agents", []);
      set("commands", []);
      set("enginesRead", false);
      set("engines", []);
      set("engineDefaults", reconcile({}));
      set("handoff", null);
      set("panel", "chat");
      set("terminal", false);
      set("fileRequest", null);
      set("connectionStatus", "");
      set("ready", true);
    });
    await window.haarness.storage("active-server", server);
    if (previous) await window.haarness.unsubscribe(previous);
  }
  async function switchServer(id: string) {
    if (!servers().some((item) => item.id === id)) return false;
    stopOpening();
    const attempt = connectAttempt;
    const remembered = await window.haarness.storage("server-project:" + id);
    if (attempt !== connectAttempt) return false;
    const locations = serverProjects(state.recent, id);
    const target = locations.find((item) => item.id === remembered);
    if (target && id === state.activeServer)
      return connect({ recent: target.id });
    if (!(await leaveSettings()) || !(await leaveWorkspace())) return false;
    if (attempt !== connectAttempt) return false;
    const request = connectAttempt + 1;
    await clearWorkspace(id);
    if (request !== connectAttempt) return false;
    if (target) return connect({ recent: target.id });
    // This computer without a project remembered: a chat without one.
    if (id === localServer.id) return openChatHome();
    return true;
  }
  /** The failed opening on screen was This computer's. */
  const homeFailed = () => {
    const input = state.projectFailure?.input;
    return (
      !!input &&
      (!!input.chatHome ||
        state.recent.some((item) => item.id === input.recent && item.chatHome))
    );
  };
  /** Tries the failed opening again, This computer's on its new chat. */
  function retryOpening() {
    const failure = state.projectFailure;
    if (!failure) return Promise.resolve(false);
    if (homeFailed()) return openChatHome();
    // A plain copy: the store's own object cannot cross to the main process.
    return connect({ ...unwrap(failure.input) });
  }
  /** Opens the chat home on a new chat, making it the first time. */
  function openChatHome() {
    const home = state.recent.find((item) => item.chatHome && !item.remote);
    return connect(home ? { recent: home.id } : { chatHome: true }, true);
  }
  async function openProject(newChat = false) {
    stopOpening();
    const server = currentServer();
    if (server.url || server.host || server.ssh) {
      set("remoteProjectRequest", { server, newChat });
      return false;
    }
    // Cloud workspaces are started and opened from the account dialog.
    if (server.cloud) {
      window.dispatchEvent(new CustomEvent("haarness:account"));
      return false;
    }
    return connect({}, newChat);
  }
  async function forgetProject(id: string) {
    const active = currentProject()?.id === id;
    if (active && (!(await leaveSettings()) || !(await leaveWorkspace())))
      return false;
    const attempt = connectAttempt;
    const shown = state.connection?.id;
    await window.haarness.forget(id);
    applyRecent((await window.haarness.boot()).recent);
    if (!active) return true;
    // Forgetting takes a while, and what was opened meanwhile stays. A folder
    // picker closed again opened nothing: the project is still the removed one.
    while (activation) await activation.promise.catch(() => false);
    if (attempt === connectAttempt || (shown && state.connection?.id === shown)) await switchServer(state.activeServer);
    return true;
  }
  /** Switches to another of your computers, as to any server: its last
   * project reopens, or its project home lists what it offers. */
  async function openComputer(computer: Pick<Computer, "id" | "name">) {
    const id = "host:" + computer.id;
    const saved = state.servers.find((item) => item.id === id);
    if (!saved || saved.label !== computer.name)
      set(
        "servers",
        await window.haarness.server({ id: computer.id, action: "host", label: computer.name }),
      );
    return switchServer(id);
  }
  async function removeServer(id: string) {
    if (state.activeServer === id && !(await switchServer("local")))
      return false;
    set("servers", await window.haarness.server({ id, action: "remove" }));
    applyRecent((await window.haarness.boot()).recent);
    return true;
  }
  function applyRecent(recent: Recent[]) {
    const presentation = migrateProjectPresentation(
      recent,
      unwrap(state.ordering),
      unwrap(state.expandedProjects),
      unwrap(state.recent),
      unwrap(state.projectMeta),
    );
    const changed =
      JSON.stringify(presentation.ordering) !==
        JSON.stringify(state.ordering) ||
      JSON.stringify(presentation.expanded) !==
        JSON.stringify(state.expandedProjects);
    const metaChanged =
      JSON.stringify(presentation.meta) !== JSON.stringify(state.projectMeta);
    batch(() => {
      set("ordering", presentation.ordering);
      set("expandedProjects", presentation.expanded);
      set("projectMeta", reconcile(presentation.meta));
      set("recent", reconcile(recent, { key: "id" }));
      const current = recent.find((item) => item.id === state.connection?.id);
      if (current && state.connection)
        set("connection", {
          ...state.connection,
          project: current.project,
          checkout: current.checkout,
        });
    });
    if (changed) {
      void window.haarness.storage("ordering:v1", {
        version: 1,
        lists: presentation.ordering,
      });
      void window.haarness.storage("project-expansion:v1", {
        version: 1,
        projects: presentation.expanded,
      });
    }
    if (metaChanged) void persistProjectMeta();
  }
  function persistProjectMeta() {
    return window.haarness.storage("project-presentation:v1", {
      version: 1,
      projects: unwrap(state.projectMeta),
    });
  }
  async function setProjectMeta(map: ProjectMetaMap) {
    set("projectMeta", reconcile(map));
    await persistProjectMeta();
  }
  /** Merges a pin, name or section change; empty values clear the field. */
  async function updateProjectMeta(id: string, patch: ProjectMeta) {
    const map = { ...unwrap(state.projectMeta) };
    const next = cleanProjectMeta({ ...map[id], ...patch });
    if (next) map[id] = next;
    else delete map[id];
    await setProjectMeta(map);
  }
  async function renameSection(from: string, to: string) {
    const name = to.trim();
    if (!name || name === from) return;
    await setProjectMeta(
      Object.fromEntries(
        Object.entries(unwrap(state.projectMeta)).map(([id, meta]) => [
          id,
          meta.section === from ? { ...meta, section: name } : meta,
        ]),
      ),
    );
  }
  /** Files the section's projects under no section; the projects stay. */
  async function removeSection(name: string) {
    const map: ProjectMetaMap = {};
    for (const [id, meta] of Object.entries(unwrap(state.projectMeta))) {
      const next = cleanProjectMeta(
        meta.section === name ? { ...meta, section: "" } : meta,
      );
      if (next) map[id] = next;
    }
    await setProjectMeta(map);
  }
  /** Drops a project beside another one: it joins that project's section and
   * takes the slot before or after it in the shared order. */
  async function fileProjectBeside(
    source: string,
    target: string,
    position: "before" | "after",
  ) {
    const ids = projects().map((item) => item.id);
    if (source === target || !ids.includes(source) || !ids.includes(target)) return;
    const section = state.projectMeta[target]?.section ?? "";
    if ((state.projectMeta[source]?.section ?? "") !== section)
      await updateProjectMeta(source, { section });
    const visible = ordered(
      "list:projects",
      projects().map((item) => item.id),
    );
    const index = visible.filter((id) => id !== source).indexOf(target);
    if (index < 0) return;
    await reorder(
      "list:projects",
      visible,
      source,
      index + (position === "after" ? 1 : 0),
    );
  }
  /** A section drop moves only between sections, appending to the matching lane.
   * Dropping within the current section leaves the project's position alone. */
  async function fileProjectInSection(source: string, section: string) {
    if ((state.projectMeta[source]?.section ?? "") === section) return;
    const visible = ordered("list:projects", projects().map((item) => item.id));
    if (!visible.includes(source)) return;
    const pinned = !!state.projectMeta[source]?.pinned;
    const last = visible.filter((id) =>
      id !== source &&
      (state.projectMeta[id]?.section ?? "") === section &&
      !!state.projectMeta[id]?.pinned === pinned,
    ).at(-1);
    if (last) await fileProjectBeside(source, last, "after");
    else await updateProjectMeta(source, { section });
  }
  /** Archives every independent conversation in a project's available
   * checkouts. The current chat stays open even when it is one of them. */
  async function archiveProjectChats(id: string) {
    const group = projects().find((item) => item.id === id);
    if (!group) return 0;
    let count = 0;
    for (const location of group.locations) {
      if (location.checkout?.exists === false) continue;
      if (!(await projectConnection(location.id))) continue;
      const threads = await window.haarness.api<T.Thread[]>(
        location.id,
        "listThreads",
        [{}],
      );
      for (const thread of threads) {
        if (thread.archived || thread.isSubagent) continue;
        await window.haarness.api(location.id, "updateThread", [
          thread.id,
          { archived: true },
        ]);
        count++;
      }
    }
    if (group.locations.some((item) => item.id === state.connection?.id))
      await refresh();
    return count;
  }
  /** Shows the project folder in the system file manager. */
  async function revealProject(id: string) {
    const group = projects().find((item) => item.id === id);
    if (!group || group.remote) return;
    await window.haarness.reveal(primaryLocation(group).id);
  }
  const [indexes, setIndexes] = createSignal<
    Record<string, ReturnType<typeof createProjectOverview>>
  >({});
  const indexDisposers = new Map<string, () => void>();
  createEffect(() => {
    for (const [id, overview] of Object.entries(indexes())) {
      if (
        id !== state.connection?.id &&
        overview.loaded &&
        !overview.loading &&
        !overview.error &&
        !overview.shared
      )
        autoRespond(id, overview.permissions, overview.threads);
    }
  });
  createEffect(() => {
    const locations = state.recent;
    const next = { ...indexes() };
    let changed = false;
    for (const location of locations) {
      if (next[location.id]) continue;
      next[location.id] = createRoot((dispose) => {
        indexDisposers.set(location.id, dispose);
        return createProjectOverview({
          id: () => location.id,
          expanded: () => {
            const current = state.recent.find(
              (item) => item.id === location.id,
            );
            return (
              !!current &&
              current.checkout?.exists !== false &&
              // Another computer is reached through Pengby Cloud: only
              // while it is the server shown, never in the background.
              (!current.remoteHost || serverKey(current) === state.activeServer) &&
              // One the person disconnected stays so.
              !(current.ssh && sshLeft(current.ssh)) &&
              // This computer's chats show from its cache until it is used:
              // its daemon starts only for people who chat there.
              (current.chatHome
                ? homeUsed() || state.searchOpen
                : !!state.expandedProjects[projectKey(current)] ||
                state.sidebarLayout === "flat" ||
                state.searchOpen ||
                Object.values(state.approvalModes[location.id] ?? {}).some(
                  (mode) => mode !== "review",
                ))
            );
          },
          active: () => state.connection?.id === location.id,
          snapshot: () =>
            state.connectionStatus === "Connected"
              ? {
                  threads: state.threads,
                  turns: state.turns,
                  permissions: state.permissions,
                  questions: state.questions,
                  elicitations: state.elicitations,
                  planReviews: state.planReviews,
                  commands: Object.values(state.shellCommands).filter((command) => liveCommand(command.state)),
                }
              : undefined,
          bridge: window.haarness,
          // Behind the project being opened, which is waited for: reading the
          // one just left again took its turn from it. Not for long, should
          // that project's server be slow to start.
          async turn() {
            if (activation && activation.id !== location.id) await waitBriefly(activation.promise, 1_000);
          },
          connect: projectConnection,
        });
      });
      changed = true;
    }
    for (const id of Object.keys(next)) {
      if (locations.some((item) => item.id === id)) continue;
      indexDisposers.get(id)?.();
      indexDisposers.delete(id);
      delete next[id];
      changed = true;
    }
    if (changed) setIndexes(next);
  });
  onCleanup(() => indexDisposers.forEach((dispose) => dispose()));
  // Whether a chat of This computer is running or waiting for an answer,
  // kept as it changes while its chats are followed live: what the next
  // launch reads (followHomeAtLaunch).
  createEffect(() => {
    const id = state.chatHomeAt.id;
    if (!id) return;
    const overview = indexes()[id];
    const live =
      state.connection?.id === id && state.connectionStatus === "Connected"
        ? state
        : overview?.live
          ? overview
          : undefined;
    if (!live) return;
    const busy = !!(
      live.turns.length ||
      live.permissions.length ||
      live.questions.length ||
      live.elicitations.length ||
      live.planReviews.length
    );
    if (busy === homeBusy) return;
    homeBusy = busy;
    void window.haarness.storage(HOME_BUSY, busy).catch(() => {});
  });
  const conversations = (id?: string) =>
    visibleLocations()
      .filter((location) => !id || projectKey(location) === id)
      .flatMap((location) => {
        const live =
          location.id === state.connection?.id &&
          state.connectionStatus === "Connected"
            ? state
            : indexes()[location.id];
        const running = new Set(
          live?.turns.flatMap((turn) => [
            turn.threadId,
            conversationRoot(live.threads, turn.threadId),
          ]),
        );
        // Chats whose agent left a command running in the background: they
        // are done, and still have work going (a dev server, a watcher).
        const commands =
          live === state ? Object.values(state.shellCommands) : (indexes()[location.id]?.commands ?? []);
        const background = new Set(
          commands
            .filter(
              (command) =>
                command.background &&
                liveCommand(command.state) &&
                !state.commandsGone[goneKey(command.threadId, command.id)],
            )
            .map((command) => command.rootThreadId),
        );
        return (live?.threads ?? []).map((thread) => ({
          key: sessionKey(location.id, thread.id),
          location,
          thread,
          running: running.has(thread.id),
          background: background.has(thread.id),
          waiting: live?.permissions.some(
            (item) => (item.rootThreadId ?? item.threadId) === thread.id,
          )
            ? "Needs approval"
            : live &&
                [...live.questions, ...live.elicitations, ...live.planReviews].some(
                  (item) => (item.rootThreadId ?? item.threadId) === thread.id,
                )
              ? "Needs an answer"
              : "",
        }));
      });
  async function expandProject(id: string, expanded: boolean) {
    if (state.expandedProjects[id] === expanded) return;
    set("expandedProjects", id, expanded);
    await window.haarness.storage("project-expansion:v1", {
      version: 1,
      projects: unwrap(state.expandedProjects),
    });
  }
  async function setWorktreeView(id: string, enabled: boolean) {
    set("worktreeViews", id, enabled);
    await window.haarness.storage(
      "worktree-views:v1",
      unwrap(state.worktreeViews),
    );
    if (enabled) {
      await expandProject(id, true);
      await refreshProjects();
    }
  }
  async function expandLocation(id: string, expanded: boolean) {
    set("expandedLocations", id, expanded);
    await window.haarness.storage(
      "worktree-expansion:v1",
      unwrap(state.expandedLocations),
    );
  }
  let activation: { id?: string; promise: Promise<boolean> } | undefined;
  let newChatAttempt = -1;
  const project = () =>
    state.recent.find((item) => item.id === state.openingProject) ??
    (homeOpening() ? chatHomeLocation() : undefined) ??
    state.recent.find((item) => item.id === state.connection?.id) ??
    state.connection ??
    undefined;
  const currentProject = () => {
    const open = project();
    return open && projects().find((item) => item.id === projectKey(open));
  };
  const newDraftScope = () =>
    state.worktreeViews[currentProject()?.id ?? ""]
      ? (project()?.id ?? "")
      : (currentProject()?.id ?? project()?.id ?? "");
  const draftKey = () =>
    state.selected
      ? sessionKey(state.connection?.id ?? "", state.selected)
      : "new:" + newDraftScope();
  const [attachmentVersion, setAttachmentVersion] = createSignal(0);
  const attachmentDrafts = createAttachmentDrafts(
    (key, value) => window.haarness.attachmentDraft(key, value),
    () => setAttachmentVersion((value) => value + 1),
  );
  const attachmentDraft = (key: string) => { attachmentVersion(); return attachmentDrafts.get(key); };
  const loadAttachmentDraft = (key: string) => attachmentDrafts.load(key);
  function setAttachmentDraft(
    key: string,
    value: Attachment[] | ((items: Attachment[]) => Attachment[]),
    limit?: (items: Attachment[]) => unknown,
  ) {
    const pending = attachmentDrafts.update(key, value, limit);
    void pending.catch((error) => {
      if (!cancelled(error)) set("error", "Could not save attachment draft: " + errorLine(error));
    });
    return pending;
  }
  /** Whether the message of draft `key` goes to another of your computers,
   * through Pengby Cloud's relay, which carries less than a server here
   * takes. */
  function relayedDraft(key: string) {
    if (key.startsWith("new:")) return !!project()?.remoteHost;
    let connection: unknown;
    try {
      [connection] = JSON.parse(key) as unknown[];
    } catch {
      return false;
    }
    const location =
      state.recent.find((item) => item.id === connection) ??
      (state.connection?.id === connection ? state.connection : undefined);
    return !!location?.remoteHost;
  }
  /** Adds files to a draft. Files a message to another computer could not
   * carry are refused as they are attached, with a quiet notice, and the
   * draft keeps what it held. */
  async function addAttachments(key: string, values: Attachment[]) {
    let refused: string | undefined;
    await setAttachmentDraft(key, (items) => {
      const next = [...items, ...values];
      refused = relayedDraft(key) ? relayRefusal(attachmentBytes(next)) : undefined;
      return refused ? items : checkAttachments(next);
    });
    if (refused) notify(refused, "blocked");
  }
  async function attachFiles(key: string, files: File[]) {
    // Their sizes alone can say so, before they are read.
    const refused = relayedDraft(key)
      ? relayRefusal(attachmentBytes(attachmentDrafts.get(key)) + files.reduce((total, file) => total + file.size, 0))
      : undefined;
    if (refused) return notify(refused, "blocked");
    await addAttachments(key, await fileAttachments(files));
  }
  createEffect(() => {
    const key = draftKey();
    if (state.ready) void run(() => loadAttachmentDraft(key));
  });
  const [contexts, setContexts] = createSignal<Record<string, PromptContext[]>>(
    {},
  );
  const contextLoads = new Map<string, Promise<void>>();
  const promptContext = (key = draftKey()) => contexts()[key] ?? [];
  async function loadPromptContext(key = draftKey()) {
    if (contexts()[key] !== undefined) return;
    if (contextLoads.has(key)) return contextLoads.get(key);
    const pending = window.haarness
      .storage("prompt-context:v1:" + key)
      .then((value) => {
        setContexts((items) =>
          items[key] !== undefined
            ? items
            : { ...items, [key]: readContext(value) },
        );
      })
      .finally(() => contextLoads.delete(key));
    contextLoads.set(key, pending);
    await pending;
  }
  createEffect(() => {
    const key = draftKey();
    if (state.ready) void run(() => loadPromptContext(key));
  });
  /** Pastes already said to be too large to keep, so it is said once. */
  const unkept = new Set<string>();
  async function setPromptContext(key: string, items: PromptContext[]) {
    setContexts((values) => ({ ...values, [key]: items }));
    const { kept, dropped } = keptContext(items);
    if (dropped.some((id) => !unkept.has(id)))
      notify(t("This paste is sent with your message, but it is too large to keep if Pengby reloads."));
    for (const id of dropped) unkept.add(id);
    await window.haarness.storage("prompt-context:v1:" + key, kept);
  }
  async function addPromptContext(item: PromptContext, key = draftKey()) {
    await loadPromptContext(key);
    await setPromptContext(key, addContext(contexts()[key] ?? [], item));
  }
  async function removePromptContext(item: PromptContext) {
    const key = draftKey();
    await setPromptContext(
      key,
      (contexts()[key] ?? []).filter(
        (value) => contextKey(value) !== contextKey(item),
      ),
    );
  }
  async function clearPromptContext(key: string, expected: PromptContext[]) {
    const items = contexts()[key];
    if (items?.some((item) => expected.includes(item)))
      await setPromptContext(
        key,
        items.filter((item) => !expected.includes(item)),
      );
  }
  async function selectProject(id: string, newChat = false) {
    stopOpening();
    const group = projects().find((item) => item.id === id);
    if (!group) return false;
    const location = primaryLocation(group);
    if (newChat) return connect({ recent: location.id }, true);
    return switching(
      (async () => {
        const remembered = await window.haarness.storage("project-location:" + id);
        return activateProject(
          group.locations.find((item) => item.id === remembered)?.id ?? location.id,
        );
      })(),
    );
  }
  async function refreshProjects() {
    applyRecent(await window.haarness.projects());
  }
  /**
   * Marks a switch to another project or checkout from its first step: the
   * message box waits until it is done. Text typed meanwhile would land in
   * the draft of the chat being left, and the box would then show the new
   * chat's saved draft, which Enter sends. Only the latest switch counts: a
   * project still starting slowly in the background does not hold the box
   * of the one chosen after it.
   */
  let switchRequest = 0;
  function switching<T>(work: Promise<T>) {
    const request = ++switchRequest;
    set("switching", true);
    return work.finally(() => {
      if (request === switchRequest) set("switching", false);
    });
  }
  async function startChat(location?: string): Promise<boolean | void> {
    batch(() => {
      stopOpening();
      set("loadingChat", 0);
    });
    if (location) {
      const target = state.recent.find((item) => item.id === location);
      if (!target || target.checkout?.exists === false) return false;
      return switching(
        (async () => {
          if (!target.chatHome) {
            await expandProject(projectKey(target), true);
            await expandLocation(location, true);
          }
          if (activation?.id === location) newChatAttempt = connectAttempt;
          return connect({ recent: location }, true);
        })(),
      );
    }
    // Nothing open: on this computer a chat needs no project.
    if (!project() && !state.openingProject) {
      if (currentServer().id === localServer.id) return startFolderlessChat();
      await openProject(true);
      return;
    }
    newChatAttempt = connectAttempt;
    selection++;
    batch(() => {
      set("selected", "");
      set("items", []);
      set("panel", "chat");
    });
    const id = project()?.id;
    if (id) void window.haarness.storage("session:" + id, "");
    const group = currentProject();
    if (
      group &&
      !state.worktreeViews[group.id] &&
      primaryLocation(group).id !== id &&
      !activation
    )
      await connect({ recent: primaryLocation(group).id }, true);
  }
  /**
   * A new chat without a project (This computer's +, No folder in the
   * composer): in place when the chat home is open, else it opens on a new
   * chat, made the first time.
   */
  async function startFolderlessChat(): Promise<boolean | void> {
    const home = state.recent.find((item) => item.chatHome && !item.remote);
    if (home && project()?.id === home.id && !state.openingProject)
      return startChat();
    if (home) return startChat(home.id);
    stopOpening();
    return openChatHome();
  }
  function connect(
    input: Parameters<typeof window.haarness.connect>[0],
    newChat = false,
    inlineError = false,
  ) {
    if (input.recent && activation?.id === input.recent)
      return activation.promise;
    const promise = switching(loadWorkspace(input, newChat, inlineError)).finally(() => {
      if (activation?.promise === promise) activation = undefined;
    });
    activation = { id: input.recent, promise };
    return promise;
  }
  async function loadWorkspace(
    input: Parameters<typeof window.haarness.connect>[0],
    newChat = false,
    inlineError = false,
  ) {
    if (!(await leaveSettings()) || !(await leaveWorkspace())) return false;
    const attempt = ++connectAttempt;
    const connected = state.connection;
    const previous = {
      selected: state.selected,
      items: [...state.items],
      panel: state.panel,
    };
    batch(() => {
      set(
        "openingProject",
        input.recent ??
          input.workspace ??
          (input.chatHome ? chatHomeLocation().id : "picker"),
      );
      set("openingNewChat", newChat);
    });
    // Another location (This computer's, the first time, named by its flag)
    // shows nothing of the chat on screen while it opens.
    const target = input.recent ?? (input.chatHome ? chatHomeLocation().id : undefined);
    if (target && target !== state.connection?.id) {
      selection++;
      batch(() => {
        set("loadingChat", 0);
        set("selected", "");
        set("items", []);
        set("panel", "chat");
      });
    }
    try {
      const view =
        input.recent && Object.keys(input).length === 1
          ? await projectConnection(input.recent)
          : await window.haarness.connect(input);
      if (!view || attempt !== connectAttempt) return false;
      set("projectFailure", null);
      const current = ++generation;
      const valid = () => current === generation && attempt === connectAttempt;
      leaveHistory();
      // Nothing happened there since this window left it: its models, agents
      // and commands are what they were, as its chats are.
      const unchanged = history.enter(view.id, view.info.serverInstanceId, view.info.eventCursor);
      const offered = unchanged ? offers.get(view.id) : undefined;
      forceSnapshot = true;
      lastCursor = 0;
      lastInstance = "";
      reconnectWait.reset();
      // The project before had a reconnect of its own waiting.
      recovering = false;
      clearTimeout(reconnectTimer);
      retryPending = false;
      selection++;
      batch(() => {
        set("ready", false);
        set("loadingChat", 0);
        set("connectionStatus", "Connecting…");
        set("threads", []);
        set("turns", []);
        set("selected", "");
        set("items", []);
        set("tabs", []);
        set("preview", "");
        tabHistory = [];
        deltas.drop();
        set("streams", {});
        set("tasks", {});
        set("limits", reconcile({}));
        // Projects of one server share its engines; another server's go at once.
        if (serverKey(view) !== state.activeServer || !view.info.capabilities.includes(ENGINES)) {
          set("enginesRead", false);
          set("engines", []);
          set("engineDefaults", reconcile({}));
        }
        set("handoff", null);
        set("computerPaused", undefined);
        set("shellCommands", {});
        set("commandOutput", {});
        set("commandsListed", {});
        set("commandsGone", {});
        set("connection", reconcile(view));
        set("activeServer", serverKey(view));
        if (offered) {
          offersOf = view.id;
          set(offered);
        }
        set("permissions", []);
        set("questions", []);
        set("elicitations", []);
        set("planReviews", []);
      });
      // Read the project's tabs before its chats are listed: opening one
      // rewrites the record, and the chats can be chosen while catalogs load.
      const rememberedTabs = window.haarness
        .storage(tabsKey(view.id))
        .catch(() => null);
      // The chat it will most likely show is read along with everything else.
      if (!newChat && newChatAttempt !== attempt && !view.askedFolder)
        void window.haarness
          .storage("session:" + view.id)
          .then((saved) => {
            const thread = chatAsked(view.id)?.thread ?? saved;
            if (valid() && !state.selected && typeof thread === "string" && thread) return history.load(thread);
          })
          .catch(() => {
            /* Choosing the chat reads it again, if it is still there. */
          });
      const noted = Promise.all([
        window.haarness.storage("active-project", view.id),
        window.haarness.storage("active-server", serverKey(view)),
        window.haarness.storage("server-project:" + serverKey(view), view.id),
        window.haarness.storage("project-location:" + projectKey(view), view.id),
      ]);
      // Waited for below: until then a failed one is no one's yet.
      noted.catch(() => {});
      const boot = await window.haarness.boot();
      if (!valid()) return false;
      set("servers", boot.servers);
      applyRecent(boot.recent);
      if (!view.chatHome && state.expandedProjects[projectKey(view)] === undefined)
        await expandProject(projectKey(view), true);
      if (!valid()) return false;
      // establish() has just verified this connection. Reuse that snapshot.
      // The model choices come when they come: the project opens without
      // them, and the composer says it is loading models meanwhile. Choices
      // known from before are read again all the same, but not waited for.
      set("catalogLoading", !offered);
      const loading: Promise<void> = (catalogLoad = catalogs(false, view.info)
        .then(catalogsIn)
        .catch((error) => {
          if (valid()) showError(error);
        })
        .finally(() => {
          if (catalogLoad === loading) set("catalogLoading", false);
        }));
      // On a quick network the choices are in by now: the composer shows the
      // model at once, as before, instead of a "Loading models…" flash.
      const choices =
        offered ?? Promise.race([loading, new Promise((resolve) => setTimeout(resolve, 300))]);
      await hydrate(view.info);
      await choices;
      await noted;
      if (!valid()) return false;
      const remembered = await rememberedTabs;
      if (!valid()) return false;
      const reopened = savedTabs(remembered, state.threads);
      if (reopened.length) {
        set("tabs", (tabs) => [...new Set([...reopened, ...tabs])]);
        tabHistory = [...new Set([...reopened, ...tabHistory])];
      }
      // Keep the record to what is open now: without the chats archived or
      // gone meanwhile, and with any chat chosen while the project loaded.
      if (!sameTabs(remembered, keptTabs(state.tabs, state.preview))) rememberTabs(view.id);
      // A chat's own folder chosen as a folder opens that chat.
      const folder = view.askedFolder;
      const asked = folder
        ? state.threads.find(
            (thread) =>
              !!thread.directory &&
              (folder === thread.directory ||
                (folder.startsWith(thread.directory) &&
                  /[\\/]/.test(folder[thread.directory.length]))),
          )
        : undefined;
      if (asked) {
        await choose(asked.id, "chat", { tab: "preview" });
        if (!valid()) return false;
        set("ready", true);
        return true;
      }
      if (newChat || newChatAttempt === attempt || view.askedFolder)
        await window.haarness.storage("session:" + view.id, "");
      const saved = await window.haarness.storage("session:" + view.id);
      if (!valid()) return false;
      if (
        !newChat &&
        newChatAttempt !== attempt &&
        typeof saved === "string" &&
        state.threads.some(
          (item) => item.id === saved && !archivedByReader(item),
        )
      ) {
        // A chat the project does not keep a tab for was its preview.
        const asked = chatAsked(view.id);
        if (asked && asked.thread !== saved && state.threads.some((item) => item.id === asked.thread)) {
          // It gets its tab, and the chat the project was opened for shows.
          const next = openTab(state.tabs, state.preview, saved, "preview");
          batch(() => {
            set("tabs", next.tabs);
            set("preview", next.preview);
          });
          tabHistory = [...tabHistory.filter((tab) => tab !== saved), saved];
          await choose(asked.thread, "chat", { tab: asked.tab });
        } else await choose(saved, "chat", { tab: "preview" });
      } else if (!newChat && newChatAttempt !== attempt && saved == null) {
        const waiting =
          state.permissions[0]?.rootThreadId ??
          state.permissions[0]?.threadId ??
          state.questions[0]?.rootThreadId ??
          state.questions[0]?.threadId ??
          state.elicitations[0]?.rootThreadId ??
          state.elicitations[0]?.threadId ??
          state.planReviews[0]?.rootThreadId ??
          state.planReviews[0]?.threadId;
        if (waiting) await choose(waiting);
      }
      if (!valid()) return false;
      set("ready", true);
      return true;
    } catch (error) {
      if (attempt !== connectAttempt) return false;
      if (!connected || state.connection?.id !== connected.id || !state.ready) {
        const request = connectAttempt + 1;
        await clearWorkspace(state.activeServer);
        if (request !== connectAttempt) return false;
        if (inlineError) throw error;
        // A cancelled opening leaves the project home as it is.
        if (!cancelled(error))
          set("projectFailure", {
            input,
            message: error instanceof Error ? error.message : String(error),
          });
        return false;
      }
      if (state.connection?.id !== input.recent) set(previous);
      throw error;
    } finally {
      if (attempt === connectAttempt)
        batch(() => {
          set("openingProject", "");
          set("openingNewChat", false);
        });
    }
  }
  /** The location `id` is open and settled, so nothing needs connecting. */
  const projectOpen = (id: string) =>
    state.connection?.id === id &&
    state.ready &&
    state.connectionStatus === "Connected" &&
    !activation;
  async function activateProject(id: string) {
    if (state.recent.find((item) => item.id === id)?.checkout?.exists === false)
      throw new Error(
        "This checkout is missing. Restore its folder or choose another location in this project.",
      );
    if (projectOpen(id)) return true;
    return connect({ recent: id });
  }
  /** The chat another project is being opened for. */
  let openedFor: { request: number; project: string; thread: string; tab?: TabOpen } | undefined;
  /** The chat `project` is being opened for, unless another was chosen since. */
  const chatAsked = (project: string) =>
    openedFor?.project === project && openedFor.request === navigation ? openedFor : undefined;
  async function chooseProjectSession(project: string, thread: string, tab?: TabOpen) {
    const request = ++navigation;
    if (keepNext !== thread) keepNext = "";
    // A chat of the project already open is chosen at once, in place: its
    // tabs stay on screen, and the message box waits for it as for a tab
    // chosen. Another project shows the loading mark while it opens.
    if (projectOpen(project)) {
      await Promise.all([expandLocation(project, true), choose(thread, "chat", { tab })]);
      return;
    }
    set("openingChat", request);
    openedFor = { request, project, thread, tab };
    try {
      if (!(await activateProject(project)) || navigation !== request) return;
      await Promise.all([expandLocation(project, true), choose(thread, "chat", { tab })]);
    } finally {
      if (state.openingChat === request) set("openingChat", 0);
    }
  }
  /** Ends a chat opening still under way (a project, server or New chat
   * chosen meanwhile, or its tab closed). */
  function stopOpening() {
    navigation++;
    set("openingChat", 0);
  }
  // The chats this window has shown, for Back and Forward. One is on screen
  // once nothing is opening: a project opening first shows the chat it had.
  const [trail, setTrail] = createSignal(emptyTrail);
  const shownChat = (): Stop | undefined =>
    state.ready && state.connection && state.selected && !state.openingChat && !state.openingProject
      ? { connection: state.connection.id, thread: state.selected }
      : undefined;
  createEffect(() => {
    const stop = shownChat();
    if (stop) setTrail((value) => visited(value, stop));
  });
  /** A saved project's chat, as far as this window knows of it. */
  const stillThere = (stop: Stop) => {
    if (stop.connection === state.connection?.id) return state.threads.some((thread) => thread.id === stop.thread);
    if (stop.connection !== state.chatHomeAt.id && !state.recent.some((item) => item.id === stop.connection)) return false;
    const known = indexes()[stop.connection];
    return !known?.loaded || known.threads.some((thread) => thread.id === stop.thread);
  };
  const trailStep = (step: -1 | 1) => stepped(trail(), step, shownChat(), stillThere);
  const canGo = (step: -1 | 1) => !!trailStep(step);
  /** Back (-1) or forward (1) among the chats this window has shown. */
  async function go(step: -1 | 1) {
    const next = trailStep(step);
    if (!next || !(await leaveSettings())) return;
    leaveForChat();
    setTrail(next.trail);
    await chooseProjectSession(next.stop.connection, next.stop.thread);
  }
  // Chats with something unread, kept by the main process for every window.
  const [unread, setUnread] = createSignal<ReadonlyMap<string, UnreadChat["by"]>>(new Map());
  const takeUnread = (marks: UnreadChat[]) => setUnread(new Map(marks.map((mark) => [mark.key, mark.by])));
  createEffect(() => {
    // A subagent's chat is read as the chat it works for.
    const stop = state.panel === "chat" ? shownChat() : undefined;
    const key = stop ? sessionKey(stop.connection, conversationRoot(state.threads, stop.thread)) : null;
    void window.haarness.unread({ action: "show", key }).then(takeUnread).catch(() => {});
  });
  /** Whether a chat's row says it is unread. The open chat's says so only
   * when the person marked it. */
  const unreadChat = (key: string, open: boolean) => {
    const by = unread().get(key);
    return !!by && (!open || by === "person");
  };
  const markUnread = async (key: string) => takeUnread(await window.haarness.unread({ action: "mark", key }));
  const markRead = async (key: string) => takeUnread(await window.haarness.unread({ action: "read", key }));
  /** Messages from Quick Entry that the message box has not taken up yet. */
  const [quickEntries, setQuickEntries] = createSignal<QuickEntryMessage[]>([]);
  /** Opens a new chat in a saved location (`""`: without a folder) from
   * wherever this window is; false when it stayed there or could not open. */
  async function openNewChat(location: string) {
    if (!(await leaveSettings())) return false;
    leaveForChat();
    const opened = await (location ? startChat(location) : startFolderlessChat());
    return opened !== false && state.ready && !state.selected;
  }
  /** Closes what lies over the chat. */
  function leaveForChat() {
    batch(() => {
      set("settings", null);
      set("settingsTarget", null);
      set("searchOpen", false);
      set("memoryOpen", false);
      set("remoteProjectRequest", null);
      set("workflows", null);
      set("exporting", null);
      set("importing", false);
    });
  }
  /** What a new chat's draft in a saved location is kept under. */
  const draftScopeOf = (location: string) => {
    const home = chatHomeLocation();
    const item = state.recent.find((value) => value.id === (location || home.id));
    const key = item ? projectKey(item) : home.id;
    return item && state.worktreeViews[key] ? item.id : key;
  };
  let notificationNavigation = 0;
  async function openNotification(target: NotificationTarget) {
    try {
      await navigateNotification(target);
    } finally {
      await window.haarness.notificationHandled(target);
    }
  }
  async function navigateNotification(target: NotificationTarget) {
    const request = ++notificationNavigation;
    // Resolve against the captured location, never the currently selected server.
    // Validate before switching so a stale notification cannot open an empty chat.
    if (!state.recent.some((item) => item.id === target.connection))
      throw new Error(
        "This notification's project is no longer saved. Open the project to find the chat.",
      );
    const view =
      state.connection?.id === target.connection &&
      state.connectionStatus === "Connected"
        ? state.connection
        : await projectConnection(target.connection);
    if (!view || request !== notificationNavigation) return;
    await window.haarness.api<T.Thread>(view.id, "getThread", [target.thread]);
    if (request !== notificationNavigation) return;
    if (!(await leaveSettings()) || request !== notificationNavigation) return;
    leaveForChat();
    await expandProject(projectKey(view), true);
    if (request !== notificationNavigation) return;
    await chooseProjectSession(view.id, target.thread);
  }
  /** The chat a first message has just made, while the view moves to it. */
  let openingCreated = "";
  const openingCreatedChat = () => openingCreated;
  async function create(
    options: {
      provider?: string;
      model?: string;
      agent?: string;
      /** The external engine the chat runs on, for good. */
      engine?: T.EngineRef;
      /** A chat without a project: its folder, relative to the chat home. */
      directory?: string;
    } = {},
    onCreated?: (id: string) => void,
    panel: State["panel"] = "chat",
  ) {
    const connection = state.connection?.id;
    if (!connection) throw new Error("Open project first");
    const draftScope = newDraftScope();
    const current = generation;
    const currentSelection = selection;
    const inheritBrowser = !state.selected;
    const thread = await window.haarness.api<T.Thread>(
      connection,
      "createThread",
      [options],
    );
    const created = { at: Date.now(), stream: hydration };
    // A new chat starts in the mode chosen for new chats here, if one was;
    // otherwise in the server's default (Auto unless configured to Review
    // or Yolo).
    // The server keeps it, so other windows and the phone see the same mode.
    // A Yolo chosen here counts only where the server offers it.
    const picked = state.approvalModes[connection]?.["*"];
    const chosen = picked === "yolo" && !yoloOffered(connection) ? undefined : picked;
    if (sharedApprovals(connection) && chosen !== undefined) {
      try {
        rememberApprovalMode(
          connection,
          await window.haarness.api<T.ApprovalModeInfo>(
            connection,
            "setApprovalMode",
            [thread.id, { mode: chosen }],
          ),
        );
      } catch (error) {
        showError(error);
      }
    } else if (sharedApprovals(connection))
      await loadApprovalMode(connection, thread.id);
    // The sender may clear the starter draft once it has a conversation owner.
    const initialDraft = state.drafts["new:" + draftScope] ?? "";
    onCreated?.(thread.id);
    if (generation === current && state.connection?.id === connection) {
      set("threads", (items) => [
        thread,
        ...items.filter((item) => item.id !== thread.id),
      ]);
      if (!state.selected)
        set("drafts", sessionKey(connection, thread.id), initialDraft);
      if (selection === currentSelection) {
        if (inheritBrowser) {
          try { await window.haarness.browserAdopt(connection, thread.id); }
          catch (error) { if (!cancelled(error)) set("error", "Your browser remains on the new-chat screen: " + errorLine(error)); }
        }
        if (generation === current && selection === currentSelection) {
          // Choosing a chat shows it at once, so the message box sees this
          // move as the message's own, not one the person made.
          openingCreated = thread.id;
          const opened = choose(thread.id, panel, {
            fresh: freshChat(created, Date.now(), hydration),
          });
          openingCreated = "";
          await opened;
        }
      }
    }
    return thread;
  }
  async function send(
    text: string,
    attachments: string[] = [],
    effort?: string,
    options: { provider?: string; model?: string; agent?: string; engine?: T.EngineRef } = {},
    onCreated?: (id: string) => void,
    context: PromptContext[] = [],
    delivery?: T.InputDelivery,
    /** The sender has taken the text out of its box already: a draft that
     * reads the same is the next message, typed again, and stays. */
    taken = false,
  ) {
    const target = project()?.id;
    const draftProject = newDraftScope();
    const targetThread = state.selected;
    // A message sent in a preview keeps its tab.
    keepTab(targetThread);
    if (activation) await activation.promise;
    const connection = state.connection?.id;
    if (!connection) throw new Error("Open project first");
    if (connection !== target)
      throw new Error(
        "The project changed before sending. Your draft is saved.",
      );
    const targetApi = <V = unknown,>(method: string, ...args: unknown[]) =>
      window.haarness.api<V>(connection, method, args);
    // The server reads mentioned resources when the message arrives.
    const resources = resourceMentions(context);
    if (resources.length && !state.connection?.info.capabilities.includes(RESOURCE_MENTIONS))
      throw new Error(
        t("This server cannot read MCP resources. Remove them from the message, or update the server."),
      );
    const mentioned = resources.length ? { resources } : {};
    // Resolve against this captured project immediately before admission.
    // Commands always execute now; explicit delivery still wins for messages.
    const command = text.match(/^\/([^\s]+)\s*([\s\S]*)$/);
    if (!delivery) {
      delivery =
        command ||
        !state.connection?.info.capabilities.includes("input-settings.v1")
          ? "steer"
          : (
              await targetApi<{ data: { delivery: T.InputDelivery } }>(
                "manageResource",
                "input-settings",
                { action: "get" },
              )
            ).data.delivery;
    }
    if (connection !== state.connection?.id || targetThread !== state.selected)
      throw new Error(
        "The project or chat changed before sending. Your draft is saved.",
      );
    const commands = [...state.commands];
    const turns = [...state.turns];
    // An engine that cannot take a message while it works gets the next one
    // when it is done, and the message waits in sight meanwhile.
    if (
      delivery === "steer" &&
      !command &&
      turns.some((turn) => turn.threadId === targetThread) &&
      !capabilitiesForThread(state.threads.find((item) => item.id === targetThread)).steer
    )
      delivery = "queue";
    // A chat without a project gets a folder of its own, named by what it
    // is about.
    const thread = targetThread
      ? state.threads.find((t) => t.id === targetThread)
      : await create(
          state.connection?.chatHome
            ? { ...options, directory: newChatFolder(text) }
            : options,
          onCreated,
        );
    if (!thread) throw new Error("Chat is unavailable");
    // While it works, a message joins what a subagent is doing. Done, it has
    // answered its parent, which would never hear of more.
    if (thread.isSubagent && !turns.some((turn) => turn.threadId === thread.id))
      throw new Error(t("This subagent is done. Continue from its parent chat."));
    // Keep existing conversations aligned with the connected model displayed
    // by the composer, including a fallback after credentials are removed.
    if (
      delivery === "steer" &&
      options.provider &&
      options.model &&
      (thread.provider !== options.provider || thread.model !== options.model)
    ) {
      await targetApi("updateThread", thread.id, {
        provider: options.provider,
        model: options.model,
      });
    }
    const key = "pending-input:" + connection + ":" + thread.id;
    const bytes = new TextEncoder().encode(
      JSON.stringify({
        text: promptWithContext(text, context),
        attachments,
        ...mentioned,
        effort,
        delivery,
      }),
    );
    const fingerprint = Array.from(
      new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)),
    )
      .map((value) => value.toString(16).padStart(2, "0"))
      .join("");
    const previous = (await window.haarness.storage(key)) as {
      fingerprint: string;
      requestId: string;
      method: string;
    } | null;
    if (
      delivery === "queue" &&
      !state.connection?.info.capabilities.includes("input-queue.v1")
    )
      throw new Error(
        "This server does not support deferred messages. Update it before using Queue.",
      );
    if (delivery === "queue" && command)
      throw new Error(
        "Slash commands cannot be queued. Send a normal message or use Steer.",
      );
    const method =
      delivery === "queue"
        ? "queueInput"
        : command && commands.some((item) => item.name === command[1])
          ? "executeCommand"
          : turns.some((turn) => turn.threadId === thread.id)
            ? "queueInput"
            : "startTurn";
    const pending =
      previous?.fingerprint === fingerprint
        ? previous
        : { fingerprint, requestId: crypto.randomUUID(), method };
    await window.haarness.storage(key, pending);
    const noteKey = sessionKey(connection, thread.id);
    set("commandNotes", noteKey, undefined);
    // A slash command runs at the effort a message would.
    const reasoningEffort = requestedReasoning(
      effort,
      engineId(thread)
        ? threadEngine(thread, state.engines)?.effort
        : state.connection?.info.defaultReasoningEffort,
    );
    const input = messageBody({
      delivery,
      text: promptWithContext(text, context),
      attachments,
      mentioned,
      requestId: pending.requestId,
      effort: reasoningEffort,
    });
    if (pending.method === "executeCommand" && command) {
      const response = await targetApi<T.CommandExecutionResponse>(
        "executeCommand",
        thread.id,
        commandBody({
          name: command[1],
          arguments: promptWithContext(command[2], context),
          mentioned,
          effort: reasoningEffort,
          requestId: pending.requestId,
        }),
      );
      const note = commandNote(
        text,
        response.kind === "workflow_run"
          ? {
              ...response,
              run: latestRun(response.run, workflowRuns.get(response.run.id)),
            }
          : response,
      );
      if (note) set("commandNotes", noteKey, note);
    } else await targetApi(pending.method, thread.id, input);
    await window.haarness.storage(key, null);
    if (!taken && state.drafts[sessionKey(connection, thread.id)] === text)
      set("drafts", sessionKey(connection, thread.id), "");
    if (!taken && !targetThread && state.drafts["new:" + draftProject] === text)
      set("drafts", "new:" + draftProject, "");
    if (state.connection?.id === connection) await refresh();
    return thread.id;
  }
  async function settings(input: Partial<Preferences>) {
    set("preferences", await window.haarness.preferences(input));
  }
  function ordered(
    scope: string,
    ids: string[],
    newcomers: "start" | "end" = "end",
  ) {
    return orderedIds(ids, state.ordering[scope], newcomers);
  }
  async function reorder(
    scope: string,
    ids: string[],
    id: string,
    target: number,
  ) {
    if (!scope.startsWith("list:")) throw new Error("Invalid ordering scope");
    set(
      "ordering",
      scope,
      moveInOrder(state.ordering[scope] ?? ids, ids, id, target),
    );
    // Moving the preview tab keeps it.
    if (state.preview === id && state.connection && scope === tabOrderScope(state.connection.id))
      keepTab(id);
    await saveOrdering();
  }
  function saveOrdering() {
    return window.haarness.storage("ordering:v1", {
      version: 1,
      lists: unwrap(state.ordering),
    });
  }
  async function boot() {
    const value = await window.haarness.boot();
    set(
      "modelRecents",
      readModelRecents(await window.haarness.storage("model-recents:v1")),
    );
    set(
      "approvalModes",
      readApprovalModes(await window.haarness.storage("approval-modes:v1")),
    );
    set("ordering", readOrdering(await window.haarness.storage("ordering:v1")));
    set(
      "projectMeta",
      readProjectMeta(
        await window.haarness.storage("project-presentation:v1"),
      ),
    );
    const expansion = (await window.haarness.storage(
      "project-expansion:v1",
    )) as { version?: unknown; projects?: Record<string, unknown> } | null;
    if (
      expansion?.version === 1 &&
      expansion.projects &&
      typeof expansion.projects === "object"
    ) {
      set(
        "expandedProjects",
        Object.fromEntries(
          Object.entries(expansion.projects).filter(
            (entry): entry is [string, boolean] =>
              typeof entry[1] === "boolean",
          ),
        ),
      );
    }
    for (const [key, field] of [
      ["worktree-views:v1", "worktreeViews"],
      ["worktree-expansion:v1", "expandedLocations"],
    ] as const) {
      const saved = await window.haarness.storage(key);
      if (saved && typeof saved === "object" && !Array.isArray(saved))
        set(
          field,
          Object.fromEntries(
            Object.entries(saved).filter(
              ([, value]) => typeof value === "boolean",
            ),
          ),
        );
    }
    set("preferences", value.preferences);
    set("servers", value.servers);
    applyRecent(value.recent);
    set("version", value.version);
    set("platform", value.platform);
    if (value.doubleClick) set("doubleClick", value.doubleClick);
    set("fullScreen", !!value.fullScreen);
    if (value.update) set("update", reconcile(value.update));
    set("chatHomeAt", value.chatHome);
    void followHomeAtLaunch();
    // A window opened for one project shows it, whatever the others show.
    const wanted = value.recent.find((item) => item.id === value.project);
    const savedProject = wanted?.id ?? (await window.haarness.storage("active-project"));
    const savedServer = wanted ? serverKey(wanted) : await window.haarness.storage("active-server");
    const legacy = value.recent.find((item) => item.id === savedProject);
    const server =
      typeof savedServer === "string" &&
      servers().some((item) => item.id === savedServer)
        ? savedServer
        : savedServer == null && legacy
          ? serverKey(legacy)
          : "local";
    set("activeServer", server);
    const remembered = wanted?.id ?? (await window.haarness.storage(
      "server-project:" + server,
    ));
    const locations = serverProjects(value.recent, server);
    const project = locations.find(
      (item) => item.id === (remembered ?? savedProject),
    );
    // A message from Quick Entry opened this window: its chat is what it shows.
    const messages = await window.haarness.quickEntryListen();
    if (messages.length) setQuickEntries((items) => [...items, ...messages]);
    else if (project)
      await connect(
        { recent: project.id },
        // This computer's new chat shows at once, as a first launch's does.
        !!project.chatHome && !(await window.haarness.storage("session:" + project.id)),
      );
    // No project remembered on this computer: a ready message box, for a
    // chat that needs none.
    else if (server === localServer.id) await openChatHome();
    else set("ready", true);
    const target = await window.haarness.notificationReady();
    if (target) await openNotification(target);
  }
  const off = window.haarness.onEvent((event: DesktopEvent) => {
    if (event.kind === "notification-open") {
      void run(() => openNotification(event.data as NotificationTarget));
      return;
    }
    if (event.kind === "quick-entry") {
      setQuickEntries((items) => [...items, event.data as QuickEntryMessage]);
      return;
    }
    if (event.kind === "unread") {
      takeUnread(event.data as UnreadChat[]);
      return;
    }
    if (event.kind === "projects") {
      applyRecent(event.data as Recent[]);
      return;
    }
    if (event.kind === "update") {
      set("update", reconcile(event.data as UpdateState));
      return;
    }
    if (event.kind === "window") {
      set("fullScreen", !!(event.data as { fullScreen?: unknown })?.fullScreen);
      return;
    }
    if (event.kind === "menu") {
      // Signed out, or on another account: another computer shown here was
      // reached with the account before, so the window goes to this
      // computer's projects instead of trying it again and again.
      if ((event.data as { closed?: unknown })?.closed && currentServer().host)
        void run(() => switchServer(localServer.id));
      menuHandler(event.data);
      return;
    }
    if (
      event.kind === "connection" &&
      (!event.connection || event.connection === state.connection?.id)
    ) {
      // Main says when a stream's response arrived: only a stream that stayed
      // open from then counts as working (see `createReconnectWait`).
      if (event.data === "opened" && event.id) {
        if (event.id === subscription) reconnectWait.opened();
        else openedEarly = event.id;
        return;
      }
      if (isWake(event)) {
        hint(true);
        wakeClock();
        return;
      }
      if (event.id && event.id !== subscription) return;
      // The stream ended, or (with no stream named) a reconnect was asked for.
      if (event.id) reconnectWait.ended();
      else reconnectWait.reset();
      reconnect(!event.id);
      return;
    }
    const connection = state.connection?.id;
    if (event.kind !== "server" || !connection || event.connection !== connection)
      return;
    const item = event.data as T.EventEnvelope | { type: "resync_required" };
    if (item.type === "resync_required") {
      forceSnapshot = true;
      reconnectWait.ended();
      reconnect();
      return;
    }
    const envelope = item as T.EventEnvelope;
    if (envelope.serverInstanceId !== lastInstance) {
      forceSnapshot = true;
      reconnectWait.ended();
      reconnect();
      return;
    }
    if (envelope.eventId <= lastCursor) return;
    lastCursor = envelope.eventId;
    for (const journal of journals) journal.push(item as T.EventEnvelope);
    if (deltas.add(envelope)) return;
    deltas.flush();
    history.event(envelope, state.threads);
    // Read before the event adds its item to the chat.
    const preview =
      envelope.threadId === state.selected && !state.loadingChat
        ? previewToOpen(envelope, state.items, openedPreviews)
        : undefined;
    // A message sent after an undo replaces the undone turns, which the
    // server then drops: the open chat drops them too, at once, and reads
    // its history again, or they would show once the undo is over.
    const undone = replacedUndo(envelope, state.threads, state.selected);
    const replaced = !!undone;
    if (undone) set("items", (items) => withoutUndone(items, undone, envelope.turnId!));
    reduceEvent(state, set, item as T.EventEnvelope);
    // Nothing is left for a Stop still on its way to stop.
    if (envelope.type === "turn.finished" && envelope.threadId) stops.ended(stopKey(envelope.threadId));
    work.event(connection, envelope);
    swarm.event(connection, envelope);
    // Goals pause, block and finish on their own. One still open says so in
    // the strip above the composer; the last word of one that is over has
    // no other place than a note beside the composer.
    if (envelope.type === "goal.updated" && envelope.threadId) {
      const key = sessionKey(connection, envelope.threadId);
      const { message: said, state: goal } = envelope.payload as Partial<T.GoalUpdatedEvent>;
      const message = said?.trim();
      // A /goal command already showing this message keeps its own title.
      if (message && goal?.status === "complete" && state.commandNotes[key]?.text !== message)
        set("commandNotes", key, { title: "/goal", text: message });
    }
    // A workflow command's answer follows its run to the end.
    const workflowRun = envelope.type === "workflow.updated"
      ? (envelope.payload as { info?: T.WorkflowRun }).info
      : undefined;
    if (workflowRun) {
      workflowRuns.delete(workflowRun.id);
      workflowRuns.set(workflowRun.id, workflowRun);
      if (workflowRuns.size > 64)
        workflowRuns.delete(workflowRuns.keys().next().value!);
      for (const [key, note] of Object.entries(state.commandNotes))
        if (note?.run === workflowRun.id)
          set("commandNotes", key, followRun(note, workflowRun));
    }
    if (envelope.type === "approval_mode.changed")
      rememberApprovalMode(connection, envelope.payload as T.ApprovalModeInfo);
    if (preview)
      set("fileRequest", { connection, path: preview.path, mode: preview.mode, thread: state.selected, preview: true, automatic: true, fromHome: true, sequence: envelope.eventId });

    if (item.type === "permission.resolved")
      retainPermissionErrors(connection, state.permissions);
    // A reloaded configuration can change models, agents, commands and the
    // server's capabilities (Auto's reviewer turned on or off).
    if (item.type === "assets.updated" && (envelope.payload as { resource?: string })?.resource === "engines")
      void readEngines();
    else if (item.type === "assets.updated" || item.type === "configuration.reloaded") {
      void catalogs().catch(showError);
      if (item.type === "configuration.reloaded") void readEngines();
    }
    if (item.type === "configuration.reload_failed") {
      settingsFailures++;
      setConfigErrors(reloadFailure(envelope.payload));
    }
    if (
      (replaced ||
        ["thread.reverted", "thread.unreverted", "thread.compacted"].includes(
          item.type,
        )) &&
      "threadId" in item &&
      item.threadId === state.selected
    ) {
      // A compaction happens mid-turn, and the turn goes on: what it writes
      // while this read is in flight arrives as events, which the read takes.
      const selected = state.selected;
      const here = () => state.connection?.id === connection && state.selected === selected;
      void history
        .load(selected, true)
        .then((items) => {
          if (items && here()) showItems(items);
        })
        .catch((error) => {
          if (here()) showError(error);
        });
    }
  });
  const systemTheme = matchMedia("(prefers-color-scheme: dark)");
  const updateAppearance = () => applyAppearance(state.preferences, systemTheme.matches);
  systemTheme.addEventListener("change", updateAppearance);
  onCleanup(() => systemTheme.removeEventListener("change", updateAppearance));
  createEffect(updateAppearance);
  onCleanup(() => {
    stopped = true;
    generation++;
    off();
    clearTimeout(reconnectTimer);
    clearTimeout(noticeTimer);
    if (subscription) void window.haarness.unsubscribe(subscription);
  });
  return {
    state,
    approvalMode,
    setApprovalMode,
    yoloOffered,
    allowOnceAndAuto,
    set,
    api,
    native,
    run,
    showError,
    notify,
    connect,
    projectConnection,
    projects,
    chatHome,
    chatHomeGroup,
    chatFolder,
    chatDirectory,
    homeOpening,
    homeOpened,
    moveNewChat,
    carryNewChatParts,
    openingCreatedChat,
    homeFailed,
    retryOpening,
    chatHomeLocation,
    composerShown,
    fileScope,
    unfoldered,
    fromChatHome,
    startFolderlessChat,
    openNewChat,
    draftScopeOf,
    quickEntries,
    setQuickEntries,
    servers,
    currentServer,
    switchServer,
    openComputer,
    openProject,
    forgetProject,
    removeServer,
    applyRecent,
    indexes,
    conversations,
    currentProject,
    draftKey,
    attachmentDraft,
    loadAttachmentDraft,
    setAttachmentDraft,
    addAttachments,
    attachFiles,
    promptContext,
    loadPromptContext,
    addPromptContext,
    removePromptContext,
    setPromptContext,
    clearPromptContext,
    newDraftScope,
    setWorktreeView,
    updateProjectMeta,
    renameSection,
    removeSection,
    fileProjectBeside,
    fileProjectInSection,
    archiveProjectChats,
    revealProject,
    expandLocation,
    selectProject,
    refreshProjects,
    expandProject,
    activateProject,
    project,
    startChat,
    chooseProjectSession,
    /** Opens a chat of any saved project, on whichever server it is. */
    openChat: navigateNotification,
    go,
    canGo,
    unreadChat,
    markUnread,
    markRead,
    choose,
    prepareChat,
    keepTab,
    closeTab,
    create,
    send,
    refresh,
    /** Shows an item of the open chat as the server just answered it is, or
     * without it, rather than waiting for the event that says the same. */
    replaceItem: (item: T.Item) =>
      set("items", (items) => items.map((value) => (value.id === item.id ? item : value))),
    dropItem: (id: string) => set("items", (items) => items.filter((value) => value.id !== id)),
    permissionError,
    recordPermissionError,
    hydrate,
    rememberModel,
    /** The external engines the server lists, and whether it has any such
     * thing: without it, nothing about engines shows. */
    engines: () => state.engines,
    enginesOffered,
    localModelsOffered,
    useLocalModel,
    enabledDirectEngines,
    enabledDelegateEngines: () => delegateEngines(state.engines),
    engineForThread: (thread: T.Thread | null | undefined) => threadEngine(thread, state.engines),
    capabilitiesForThread,
    composerCapabilities,
    readEngines,
    askEngines,
    engineAsked: (id: string) => asking().includes(id),
    engineDiscovery,
    /** Whether a chat's Stop is on its way: it takes no other meanwhile. */
    stopping: (thread: string | undefined) => !!thread && stops.stopping(stopKey(thread)),
    /** Stops a chat with `request`, once however often it is pressed. */
    stopChat: (thread: string, request: () => Promise<unknown>) => stops.stop(stopKey(thread), request),
    probeEngine,
    updateEngine,
    addEngine,
    removeEngine,
    catalogs,
    /** Settles once an opening project's model choices are in. */
    catalogsSettled: () => catalogLoad ?? Promise.resolve(),
    /** Settles once the newest model list read has, whichever started it. */
    catalogsIn,
    settings,
    boot,
    ordered,
    reorder,
    registerSearch,
    work,
    swarm,
    searchCommands: () =>
      Object.values(registrations()).flatMap((entries) => entries()),
    /** Open the `/remote-control` dialog for the selected chat. */
    openRemoteControl: (action: RemoteAction = "start") => {
      if (!state.connection || !state.selected) return;
      set("remoteControl", { action });
    },
    /** Start a status read of a chat's share; pass the number to `setRemoteShare` with its answer. */
    readRemoteShare: (key: string) => shareRevisions.begin(key),
    /** Record a chat's share. A status read's answer (`read` set) is dropped
     * once a later read or a dialog action has started for that chat. */
    setRemoteShare: (key: string, share: RemoteShare, read?: number) => {
      if (read === undefined) shareRevisions.begin(key);
      else if (!shareRevisions.latest(key, read)) return;
      set("remoteShares", key, share);
    },
    /** Open the connect-a-provider dialog; `onboarding` when nothing works yet. */
    openConnect: (options: { provider?: string; onboarding?: boolean } = {}) => {
      if (!state.connection) return;
      set("connect", {
        ...options,
        onboarding:
          options.onboarding ??
          !state.providers.some((provider) => provider.authenticated && provider.models.length),
      });
    },
    openSettings: async (section: string, target: string | null = null) => {
      if (state.settings && !(await leaveSettings())) return false;
      batch(() => {
        set("settingsTarget", target);
        set("settings", section);
        set("settingsRevision", (revision) => revision + 1);
      });
      return true;
    },
    closeSettings: async () => {
      if (!(await leaveSettings())) return false;
      batch(() => {
        set("settings", null);
        set("settingsTarget", null);
      });
      return true;
    },
    canLeaveSettings: () => leaveSettings(),
    canLeaveWorkspace: () => leaveWorkspace(),
    onLeaveSettings: (fn: typeof leaveSettings) => (leaveSettings = fn),
    onLeaveWorkspace: (fn: typeof leaveWorkspace) => (leaveWorkspace = fn),
    onMenu: (fn: typeof menuHandler) => (menuHandler = fn),
  };
}
type AppContext = ReturnType<typeof createApp>;
const Context = createContext<AppContext>();
export const AppProvider = (props: ParentProps<{ preferences?: Preferences }>) => (
  <Context.Provider value={createApp(props.preferences)}>{props.children}</Context.Provider>
);
export function useApp() {
  return useContext(Context)!;
}
