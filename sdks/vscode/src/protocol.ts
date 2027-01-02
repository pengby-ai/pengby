/** What the extension and its side bar view say to each other. The view has no address, token or network of its own. */

export type ConnectionState = "connected" | "starting" | "disconnected";

export interface ChangedFile {
  file: string;
  additions: number;
  deletions: number;
  /** A unified diff's lines, cut when it is long. */
  lines: string[];
  cut?: boolean;
}

export type Row =
  /** `waiting`: sent into the work under way, and not read by the agent yet. */
  | { id: string; kind: "user"; text: string; waiting?: boolean }
  | { id: string; kind: "assistant"; text: string }
  | { id: string; kind: "error" | "note"; text: string }
  | {
      id: string;
      kind: "tool";
      name: string;
      target: string;
      /** The model and effort of an agent that does the step, and its engine where the target does not say it. */
      about?: string;
      state: "running" | "done" | "failed";
      /** The agent works on beside the chat: the call was answered, and the work is not over. */
      background?: boolean;
      output: string;
      files: ChangedFile[];
    };

export interface Choice {
  /** What is sent back: a decision, or an engine's own option. */
  id: string;
  label: string;
  tone: "allow" | "always" | "deny";
  /** What it covers beyond this step. */
  covers?: string;
}

export interface Approval {
  id: string;
  title: string;
  /** The command, file or address it is about. */
  subject: string;
  /** The change it would make, as a diff's lines. */
  lines: string[];
  reason?: string;
  choices: Choice[];
}

export interface Question {
  id: string;
  prompt: string;
  choices: string[];
  multiple: boolean;
  custom: boolean;
}

export interface ViewState {
  connection: ConnectionState;
  detail?: string;
  /** What answers in the chat is told by the names a person knows, and left out while those are not known. */
  chat?: { id: string; title: string; engine?: string; model?: string; effort?: string };
  rows: Row[];
  running: boolean;
  /** A waiting message can still be edited and removed. */
  changeable?: boolean;
  /** The answer being written. */
  text: string;
  approvals: Approval[];
  questions: Question[];
  attachments: { id: string; label: string }[];
  /** The file and lines that go with the next message. */
  editor?: string;
}

export type ToView =
  | ({ type: "state" } & ViewState)
  | { type: "row"; row: Row }
  /** A message taken back before the agent read it. */
  | { type: "gone"; row: string }
  /** What became of an edit or a removal of a waiting message: done, or why not. */
  | { type: "changed"; row: string; problem?: string }
  | { type: "delta"; text: string }
  | { type: "update"; change: Partial<Omit<ViewState, "rows" | "text">> }
  | { type: "notice"; text: string }
  | { type: "sent" }
  | { type: "focus" };

type Change = Extract<ToView, { type: "update" }>["change"];

/** A message as it can cross to the view: as JSON, where a value that went away has to be `null` to be told at all. */
export function toWire(message: ToView): unknown {
  if (message.type !== "update") return message;
  return { ...message, change: Object.fromEntries(Object.entries(message.change).map(([key, value]) => [key, value ?? null])) };
}

/** The other side of `toWire`. */
export function changeFromWire(change: object): Change {
  return Object.fromEntries(Object.entries(change).map(([key, value]) => [key, value ?? undefined])) as Change;
}

export type FromView =
  | { type: "ready" }
  | { type: "send"; text: string; editor: boolean }
  | { type: "stop" }
  | { type: "connect" }
  | { type: "approve"; id: string; choice: string }
  | { type: "answer"; id: string; text: string }
  | { type: "detach"; id: string }
  | { type: "edit"; row: string; text: string }
  | { type: "remove"; row: string }
  | { type: "open"; path: string; line?: number }
  | { type: "diff"; row: string; file: string }
  | { type: "link"; url: string };

/** `value` when it is a message the view may send. The view shows text a model wrote, so nothing it says is trusted. */
export function fromView(value: unknown): FromView | undefined {
  if (!value || typeof value !== "object") return undefined;
  const message = value as Record<string, unknown>;
  const text = (key: string) => typeof message[key] === "string";
  switch (message.type) {
    case "ready":
    case "stop":
    case "connect":
      return message as FromView;
    case "send":
      return text("text") && typeof message.editor === "boolean" ? (message as FromView) : undefined;
    case "approve":
      return text("id") && text("choice") ? (message as FromView) : undefined;
    case "answer":
      return text("id") && text("text") ? (message as FromView) : undefined;
    case "detach":
      return text("id") ? (message as FromView) : undefined;
    case "edit":
      return text("row") && text("text") ? (message as FromView) : undefined;
    case "remove":
      return text("row") ? (message as FromView) : undefined;
    case "open":
      return text("path") && (message.line === undefined || Number.isInteger(message.line)) ? (message as FromView) : undefined;
    case "diff":
      return text("row") && text("file") ? (message as FromView) : undefined;
    case "link":
      return text("url") && /^https?:\/\//i.test(message.url as string) ? (message as FromView) : undefined;
    default:
      return undefined;
  }
}
