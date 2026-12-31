import type * as T from "@haarness/sdk";
import { batch, createEffect, on } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { sessionKey } from "../projects";
import { goalOpen, runOf } from "./work-state";

/**
 * The goals, repeats and workflow runs of the open project, kept current from
 * its events. A chat's own are read when it opens and when the connection
 * comes back; one that cannot be read (an older server, another engine's
 * chat) shows nothing rather than an error: nobody asked for it.
 */
export interface ChatWorkSource {
  connection: () => { id: string; capabilities: readonly string[] } | undefined;
  /** The connection is up, not coming back. */
  connected: () => boolean;
  selected: () => string;
  call: <V>(connection: string, method: string, args: unknown[]) => Promise<V>;
  /** What this computer remembers: reads a key, or writes it when given a value (null forgets it). */
  storage: (key: string, value?: unknown) => Promise<unknown>;
}

/** A repeat held back: the server only starts and ends one, so what it said is kept here. */
export type PausedLoop = Pick<T.LoopConfig, "prompt" | "intervalSeconds">;
const pausedKey = (key: string) => "loop-paused:v1:" + key;
export function readPausedLoop(value: unknown): PausedLoop | undefined {
  const kept = value as Partial<PausedLoop> | null;
  return kept && typeof kept.prompt === "string" && kept.prompt.trim() && Number.isFinite(kept.intervalSeconds)
    ? { prompt: kept.prompt, intervalSeconds: kept.intervalSeconds! }
    : undefined;
}

/** The runs read for one chat, newest first; the window can ask for more. */
export const RUNS_READ = 50;

export function createChatWork(source: ChatWorkSource) {
  const [state, set] = createStore<{
    goals: Record<string, T.GoalState | undefined>;
    loops: Record<string, T.LoopConfig | undefined>;
    paused: Record<string, PausedLoop | undefined>;
    runs: Record<string, T.WorkflowRun | undefined>;
  }>({ goals: {}, loops: {}, paused: {}, runs: {} });
  /** Counts events by what they change, so an answer that was on its way when one came is not taken over it. */
  const changes = new Map<string, number>();
  const changed = (key: string) => changes.set(key, (changes.get(key) ?? 0) + 1);
  const unchanged = (key: string) => {
    const seen = changes.get(key) ?? 0;
    return () => (changes.get(key) ?? 0) === seen;
  };

  const setGoal = (key: string, goal: T.GoalState | null | undefined) =>
    set("goals", key, goalOpen(goal ?? undefined) ? reconcile(goal!, { key: "id" }) : undefined);
  /** A repeat that runs is no longer held back, whoever started it. */
  function setLoop(key: string, loop: T.LoopConfig | null | undefined) {
    set("loops", key, loop ?? undefined);
    if (!loop || !state.paused[key]) return;
    set("paused", key, undefined);
    void source.storage(pausedKey(key), null).catch(() => {});
  }
  const setRun = (run: T.WorkflowRun) => set("runs", run.id, reconcile(run, { key: "id" }));

  /** Reads one chat's goal, repeat and runs again. */
  async function read(connection: string, chat: string) {
    const known = source.connection();
    if (known?.id !== connection || !chat) return;
    const key = sessionKey(connection, chat);
    const has = (capability: string) => known.capabilities.includes(capability);
    const still = () => source.connection()?.id === connection;
    const goalSame = unchanged("goal:" + key);
    const loopSame = unchanged("loop:" + key);
    const runsSame = unchanged("runs");
    await Promise.allSettled([
      has("goals") &&
        source.call<T.GoalActionResponse>(connection, "getGoal", [chat]).then((answer) => {
          if (still() && goalSame()) setGoal(key, answer.state);
        }),
      source.call<{ loop?: T.LoopConfig | null }>(connection, "getLoop", [chat]).then((answer) => {
        if (still() && loopSame()) setLoop(key, answer.loop);
      }),
      source.storage(pausedKey(key)).then((kept) => {
        if (still() && loopSame()) set("paused", key, state.loops[key] ? undefined : readPausedLoop(kept));
      }),
      has("workflows") &&
        source.call<T.WorkflowRun[]>(connection, "listWorkflowRuns", [{ limit: RUNS_READ }]).then((runs) => {
          if (!still()) return;
          batch(() => {
            for (const run of runs) if (runsSame() || !state.runs[run.id]) setRun(run);
          });
        }),
    ]);
  }

  createEffect(
    on(
      () => [source.connection()?.id ?? "", source.selected(), source.connected()] as const,
      ([connection, chat, connected], before) => {
        if (before && before[0] !== connection) set("runs", reconcile({}));
        if (connection && chat && connected) void read(connection, chat);
      },
    ),
  );

  return {
    state,
    read,
    goal: (connection: string, chat: string) => state.goals[sessionKey(connection, chat)],
    loop: (connection: string, chat: string) => state.loops[sessionKey(connection, chat)],
    /** A chat's runs, the latest first. */
    runs: (chat?: string) =>
      Object.values(state.runs)
        .filter((run): run is T.WorkflowRun => !!run && (!chat || runOf(run, chat)))
        .sort((a, b) => Date.parse(b.time.created) - Date.parse(a.time.created)),
    setRun(run: T.WorkflowRun) {
      changed("runs");
      setRun(run);
    },
    setGoal(connection: string, chat: string, goal: T.GoalState | null | undefined) {
      const key = sessionKey(connection, chat);
      changed("goal:" + key);
      setGoal(key, goal);
    },
    pausedLoop: (connection: string, chat: string) => state.paused[sessionKey(connection, chat)],
    /** Repeats a message in a chat, in place of what it repeated before. The
     * server sends it first once a turn has ended and the wait is over. */
    async startLoop(connection: string, chat: string, loop: PausedLoop) {
      const answer = await source.call<{ loop?: T.LoopConfig | null }>(connection, "setLoop", [chat, loop]);
      const key = sessionKey(connection, chat);
      changed("loop:" + key);
      setLoop(key, answer.loop);
    },
    /** Holds a repeat back: the server forgets it, this computer does not. */
    async pauseLoop(connection: string, chat: string) {
      const key = sessionKey(connection, chat);
      const loop = state.loops[key];
      if (!loop) return;
      const kept: PausedLoop = { prompt: loop.prompt, intervalSeconds: loop.intervalSeconds };
      await source.storage(pausedKey(key), kept);
      await source.call(connection, "setLoop", [chat, { stop: true }]);
      changed("loop:" + key);
      batch(() => {
        set("loops", key, undefined);
        set("paused", key, kept);
      });
    },
    async stopLoop(connection: string, chat: string) {
      const key = sessionKey(connection, chat);
      await source.call(connection, "setLoop", [chat, { stop: true }]);
      await source.storage(pausedKey(key), null);
      changed("loop:" + key);
      batch(() => {
        set("loops", key, undefined);
        set("paused", key, undefined);
      });
    },
    dropRun(id: string) {
      changed("runs");
      set("runs", id, undefined);
    },
    /** Takes in one event of the open project. */
    event(connection: string, envelope: T.EventEnvelope) {
      const key = envelope.threadId ? sessionKey(connection, envelope.threadId) : "";
      if (envelope.type === "goal.updated" && key) {
        changed("goal:" + key);
        setGoal(key, (envelope.payload as Partial<T.GoalUpdatedEvent>).state);
      } else if (envelope.type === "loop.updated" && key) {
        changed("loop:" + key);
        setLoop(key, (envelope.payload as { loop?: T.LoopConfig | null }).loop);
      } else if (envelope.type === "workflow.updated") {
        const run = (envelope.payload as { info?: T.WorkflowRun }).info;
        if (!run) return;
        changed("runs");
        setRun(run);
      } else if (envelope.type === "workflow.deleted") {
        const id = (envelope.payload as { runId?: string }).runId;
        if (id) {
          changed("runs");
          set("runs", id, undefined);
        }
      }
    },
  };
}

export type ChatWork = ReturnType<typeof createChatWork>;
