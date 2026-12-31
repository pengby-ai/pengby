import type { PendingPermissionInfo } from "@haarness/sdk";
import type { QuickEntryLook } from "./quick-entry";

/**
 * What the chats of the open projects are doing, as the main process keeps
 * it for everything that shows it outside a chat: the Dock's number, the
 * menu bar, the unread dots, keeping the computer awake and asking before
 * Pengby quits.
 */

/** A chat, by its connection and the conversation at its root. */
export interface ChatPlace {
  connection: string;
  thread: string;
}
/** Something a chat waits for the person to answer. */
export interface WaitingRequest extends ChatPlace {
  id: string;
  /** A `plan` waits to be approved or sent back. */
  kind: "approval" | "question" | "plan";
  /** The chat's title, as the server has it. */
  title: string;
  /** Its project, and the computer when it is another one. */
  project: string;
  createdAt: string;
  /** An approval, whole. */
  permission?: PendingPermissionInfo;
  /** A question's words, or a plan's title. */
  prompt?: string;
}
export interface WorkingChat extends ChatPlace {
  title: string;
  project: string;
  /** When its turn began; absent for work without one. */
  startedAt?: string;
}
/** How a chat's last turn ended, kept with its unread mark. */
export interface FinishedTurn {
  at: string;
  failed: boolean;
  title?: string;
  project?: string;
}
/** A chat with something in it the person has not looked at. */
export interface UnreadChat {
  /** `sessionKey` of the chat. */
  key: string;
  /** Marked by the person, or finished while they were elsewhere. */
  by: "person" | "finish";
  /** How it finished; absent for a mark the person made. */
  finish?: FinishedTurn;
}
/** A chat that finished and has not been looked at. */
export interface FinishedChat extends ChatPlace, FinishedTurn {
  key: string;
}
/** What the Now page lists, from every project that is connected. */
export interface NowView {
  waiting: WaitingRequest[];
  working: WorkingChat[];
  finished: FinishedChat[];
}

/** What the menu bar's panel shows. */
export interface TrayView {
  look: QuickEntryLook;
  platform: string;
  waiting: WaitingRequest[];
  working: WorkingChat[];
  /** The tallest the page may get on this display, in its own pixels. */
  room: number;
}
export type TrayEvent = { kind: "view"; view: TrayView };
/** What the panel's page can ask of the app, and nothing else. */
export interface TrayBridge {
  loaded(): Promise<void>;
  resize(height: number): Promise<void>;
  /** Answers a request it was shown; throws the reason it could not. */
  answer(connection: string, id: string, allow: boolean): Promise<void>;
  open(place: ChatPlace): Promise<void>;
  openMain(): Promise<void>;
  dismiss(): Promise<void>;
  onEvent(callback: (event: TrayEvent) => void): () => void;
}
