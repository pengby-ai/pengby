import type { EventEnvelope, Item } from "@haarness/sdk";

export interface PreviewInfo {
  path: string;
  kind: string;
  version: string;
  title: string;
  mode: "preview" | "code";
}
export function previewInfo(metadata: unknown): PreviewInfo | undefined {
  if (!metadata || typeof metadata !== "object" || !("preview" in metadata))
    return;
  const value = metadata.preview;
  if (!value || typeof value !== "object") return;
  const info = value as Record<string, unknown>;
  if (
    typeof info.path !== "string" ||
    typeof info.version !== "string" ||
    !/^[a-f0-9]{64}$/.test(info.version)
  )
    return;
  return {
    path: info.path,
    version: info.version,
    kind: String(info.kind ?? ""),
    title: String(info.title ?? info.path),
    mode: info.mode === "code" ? "code" : "preview",
  };
}

/**
 * The preview `event` brings up by itself, once: a preview the agent just
 * made in the open chat, whose items so far are `items`. One the chat already
 * holds (read again as the window reconnected, whose events are then sent
 * once more) or one already brought up (`opened`) leaves the panel as the
 * person has it.
 */
export function previewToOpen(
  event: Pick<EventEnvelope, "type" | "payload">,
  items: readonly Pick<Item, "id">[],
  opened: Set<string>,
): PreviewInfo | undefined {
  if (event.type !== "item.created") return undefined;
  const item = event.payload as Partial<Item> | undefined;
  const data = item?.data;
  if (!item?.id || data?.type !== "tool_result" || data.name !== "preview" || data.is_error) return undefined;
  const info = previewInfo(data.metadata);
  if (!info || opened.has(item.id)) return undefined;
  opened.add(item.id);
  return items.some((known) => known.id === item.id) ? undefined : info;
}

// Coalesce status reads for banners showing several versions of the same file.
// Never cache file bodies, and keep neither snapshots nor workspace state indefinitely.
const pending = new Map<string, Promise<{ revision: string | null }>>();
export function currentPreview(connection: string, path: string) {
  const key = JSON.stringify([connection, path]);
  const existing = pending.get(key);
  if (existing) return existing;
  const request = window.haarness.files<{ revision: string | null }>(
    connection,
    "previewCurrent",
    { path },
  );
  pending.set(key, request);
  void request
    .finally(() => {
      if (pending.get(key) === request) pending.delete(key);
    })
    .catch(() => {});
  return request;
}
