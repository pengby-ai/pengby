/*
 * Engines that came on by themselves, until the person has seen that they
 * did. The new-chat screen shows them once in a quiet strip
 * (EngineDiscoveryStrip.tsx); what was seen there is remembered per server on
 * this computer, so only an engine installed later is ever shown again.
 */
import type { EngineInfo } from "@haarness/sdk";
import { createEffect, createMemo, createSignal, untrack } from "solid-js";

export const ACKNOWLEDGED = "pengby:engines-acknowledged:v1";
/** The ids of the engines already seen, by server. */
export type Acknowledged = Record<string, string[]>;

/** What was stored, without whatever does not read as such a record. */
export function readAcknowledged(stored: unknown): Acknowledged {
  if (!stored || typeof stored !== "object" || Array.isArray(stored)) return {};
  return Object.fromEntries(
    Object.entries(stored).flatMap(([server, ids]) =>
      Array.isArray(ids) ? [[server, ids.filter((id) => typeof id === "string")]] : [],
    ),
  );
}
export const withAcknowledged = (seen: Acknowledged, server: string, ids: string[]): Acknowledged => ({
  ...seen,
  [server]: [...new Set([...(seen[server] ?? []), ...ids])],
});
/** Engines on without anyone having turned them on, and not in `seen`. */
export const unseenEngines = (engines: EngineInfo[], seen: string[]) =>
  engines.filter((engine) => engine.autoEnabled && engine.available && !seen.includes(engine.id));

export function createEngineDiscovery(from: {
  /** The server whose engines are listed; "" while it has none to offer. */
  server: () => string;
  engines: () => EngineInfo[];
  storage: (key: string, value?: unknown) => Promise<unknown>;
  /** Has the server turn an engine on or off. */
  turn: (id: string, enabled: boolean) => Promise<unknown>;
}) {
  // Not known until it is read, so nothing seen before flashes up again.
  const [seen, setSeen] = createSignal<Acknowledged>();
  // One turned off in the strip no longer came on by itself, and stays there
  // to be turned back on.
  const [shown, setShown] = createSignal<Record<string, string[]>>({});
  const read = () => from.storage(ACKNOWLEDGED).then(readAcknowledged);
  void read().then(setSeen, () => setSeen({}));
  createEffect(() => {
    const server = from.server();
    const known = seen();
    if (!server || !known) return;
    const fresh = unseenEngines(from.engines(), known[server] ?? []).map((engine) => engine.id);
    if (fresh.length) setShown((all) => withAcknowledged(all, server, fresh));
  });
  const engines = createMemo(() => {
    const ids = shown()[from.server()] ?? [];
    return from.engines().filter((engine) => engine.available && ids.includes(engine.id));
  });
  /** Remembers that `ids` were seen, at once; they leave the strip when `gone`
   * settles, once it has faded out. */
  async function acknowledge(ids = untrack(engines).map((engine) => engine.id), gone?: Promise<unknown>) {
    const server = untrack(from.server);
    if (!server || !ids.length) return;
    setSeen((known) => withAcknowledged(known ?? {}, server, ids));
    // Over what another window may have stored since this one read it.
    const stored = read()
      .catch(() => ({}))
      .then((before) => from.storage(ACKNOWLEDGED, withAcknowledged(before, server, ids)))
      .catch(() => {});
    await gone;
    setShown((all) => ({ ...all, [server]: (all[server] ?? []).filter((id) => !ids.includes(id)) }));
    await stored;
  }
  /** What each engine was last set to here, until the server has it. */
  const [asked, setAsked] = createSignal<Record<string, boolean>>({});
  const isChanging = (id: string) => id in asked();
  const isOn = (engine: EngineInfo) => asked()[engine.id] ?? engine.enabled;
  /** Turns an engine off, or back on. Pressed again before the server has
   * answered, the change on its way is followed by the new one, so the last
   * press is the one that counts. */
  async function toggle(engine: EngineInfo) {
    const { id } = engine;
    const sending = untrack(() => isChanging(id));
    const enabled = !untrack(() => isOn(engine));
    setAsked((all) => ({ ...all, [id]: enabled }));
    if (sending) return;
    try {
      for (let sent: boolean | undefined; sent !== untrack(asked)[id]; ) {
        sent = untrack(asked)[id];
        await from.turn(id, sent);
      }
    } finally {
      setAsked(({ [id]: _, ...others }) => others);
    }
  }
  return { engines, acknowledge, isOn, isChanging, toggle };
}
