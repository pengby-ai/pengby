import type { Thread } from "@haarness/sdk";
import type { useApp } from "./state";
import { patchOverviewThread } from "./project-overview";
import { sessionKey } from "../projects";
import { t } from "./i18n";

/** Pinned rows first, each part in the order it came. */
export function pinnedFirst<T>(rows: readonly T[], pinned: (row: T) => boolean): T[] {
  return [...rows.filter(pinned), ...rows.filter((row) => !pinned(row))];
}

/** Chats whose pin is on its way to the server, so a second click waits. */
const underWay = new Set<string>();

/**
 * Pins a chat, or lets it go. The list moves at once and moves back when the
 * server says no. An older server takes the request and leaves the chat as
 * it was, which counts as a no.
 */
export async function pinChat(app: ReturnType<typeof useApp>, connection: string, thread: Pick<Thread, "id" | "pinned">, pinned: boolean) {
  const key = sessionKey(connection, thread.id);
  if (underWay.has(key)) return;
  underWay.add(key);
  const show = (value: boolean) => {
    if (app.state.connection?.id === connection)
      app.set("threads", (item) => item.id === thread.id, "pinned", value);
    const overview = app.indexes()[connection];
    if (overview) patchOverviewThread(overview, thread.id, { pinned: value });
  };
  const before = !!thread.pinned;
  show(pinned);
  try {
    const saved = await window.haarness.api<Thread>(connection, "updateThread", [thread.id, { pinned }]);
    if (!!saved.pinned !== pinned) throw new Error(t("Update Pengby on that computer to pin chats."));
  } catch (error) {
    show(before);
    throw error;
  } finally {
    underWay.delete(key);
  }
}
