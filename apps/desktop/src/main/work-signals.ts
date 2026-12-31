import type { Preferences } from "../shared";
import type { UnreadChat, WaitingRequest } from "../activity";
import { sessionKey } from "../projects";

/** The part of Electron's `powerSaveBlocker` this uses. */
export interface SleepBlocker {
  start(kind: "prevent-app-suspension"): number;
  stop(id: number): unknown;
}

/** Holds the computer awake (its screen may still sleep) while `on`. */
export function createKeepAwake(blocker: SleepBlocker) {
  let held: number | undefined;
  return {
    update(on: boolean) {
      if (on && held === undefined) held = blocker.start("prevent-app-suspension");
      else if (!on && held !== undefined) {
        blocker.stop(held);
        held = undefined;
      }
    },
    get holding() {
      return held !== undefined;
    },
  };
}

/**
 * The number on the app's icon: chats that wait for an answer or have
 * something unread, each counted once. It follows the notification settings,
 * so what the person asked not to hear about is not counted either.
 */
export function badgeCount(
  settings: Pick<
    Preferences,
    "dockBadge" | "notifications" | "permissionNotifications" | "questionNotifications" | "completionNotifications"
  >,
  waiting: readonly Pick<WaitingRequest, "connection" | "thread" | "kind">[],
  unread: readonly UnreadChat[],
) {
  if (!settings.dockBadge || !settings.notifications) return 0;
  const chats = new Set<string>();
  for (const item of waiting)
    if (item.kind === "approval" ? settings.permissionNotifications : settings.questionNotifications)
      chats.add(sessionKey(item.connection, item.thread));
  for (const item of unread)
    if (item.by === "person" || settings.completionNotifications !== "never") chats.add(item.key);
  return chats.size;
}

/**
 * Asks before Pengby quits while chats of this computer work. `ask` resolves
 * whether to quit all the same; the question is asked once at a time, and an
 * answer to go is final.
 */
export function createQuitGuard(options: {
  working: () => number;
  ask: (chats: number) => Promise<boolean>;
  /** Quits again, now unasked. */
  quit: () => void;
  /** The person chose to go on with it. */
  kept?: () => void;
}) {
  let decided = false;
  let asking = false;
  return {
    /** Lets every quit through from now on (an update, a shutdown). */
    release() {
      decided = true;
    },
    /** A quit that was let through came to nothing: the next one asks. */
    rearm() {
      decided = false;
    },
    /** Whether this quit waits for an answer; the caller then stops it. */
    holds() {
      if (decided) return false;
      if (asking) return true;
      const chats = options.working();
      if (!chats) return false;
      asking = true;
      void options
        .ask(chats)
        .catch(() => true)
        .then((go) => {
          asking = false;
          if (!go) return options.kept?.();
          decided = true;
          options.quit();
        });
      return true;
    },
  };
}
