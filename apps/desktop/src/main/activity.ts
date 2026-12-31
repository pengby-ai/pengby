import { ApiError, type EventEnvelope, type Pengby, type Thread } from "@haarness/sdk";
import type { WaitingRequest, WorkingChat } from "../activity";

/** The lists that say what a server's chats are doing. */
export type ActivitySource = Pick<
  Pengby,
  "activeTurns" | "listPermissions" | "listQuestions" | "listElicitations" | "listPlanReviews" | "listWorkflowRuns" | "getThread"
>;

/** A burst of events (a turn that ends as the next begins) is read once. */
const SETTLE_MS = 150;
/** A workflow reports every line it logs. */
const WORKFLOW_MS = 1_500;
const WAIT = { timeoutMs: 10_000 };

/** What a change to these can alter: who works, and who waits for the person. */
const RELEVANT = /^(turn\.(started|finished)$|permission\.|question\.|elicitation\.|plan_review\.)/;

export interface ServerActivity {
  working: WorkingChat[];
  waiting: WaitingRequest[];
}

/**
 * Follows every open project's running chats and unanswered requests. An
 * event only says that something changed: the lists are then read again, so
 * a missed event, a request answered on the phone or a server that restarted
 * can never leave work that has ended on the books.
 */
export function createActivity(options: {
  changed: () => void;
  /** How a project is called where its chats are listed. */
  place: (connection: string) => string;
  schedule?: (run: () => void, ms: number) => ReturnType<typeof setTimeout>;
  cancel?: (timer: ReturnType<typeof setTimeout>) => void;
}) {
  const schedule = options.schedule ?? setTimeout;
  const cancel = options.cancel ?? clearTimeout;
  interface Watched {
    source: ActivitySource;
    local: boolean;
    state: ServerActivity;
    /** Each chat's nearest independent ancestor, once known. */
    roots: Map<string, string>;
    timer?: ReturnType<typeof setTimeout>;
    due: number;
    reading: boolean;
    again: boolean;
  }
  const servers = new Map<string, Watched>();

  const later = (id: string, ms: number) => {
    const server = servers.get(id);
    if (!server) return;
    if (server.timer !== undefined) {
      if (server.due <= ms) return;
      cancel(server.timer);
    }
    server.due = ms;
    server.timer = schedule(() => {
      server.timer = undefined;
      void read(id, server);
    }, ms);
    (server.timer as { unref?: () => void }).unref?.();
  };

  async function read(id: string, server: Watched) {
    if (server.reading) {
      server.again = true;
      return;
    }
    server.reading = true;
    try {
      const next = await collect(id, server);
      if (servers.get(id) !== server) return;
      const same = JSON.stringify(next) === JSON.stringify(server.state);
      server.state = next;
      if (!same) options.changed();
    } catch {
      // Out of reach just now: the stream that reports its events comes back
      // on its own and reads again, or gives the server up (`lost`).
    } finally {
      server.reading = false;
      if (server.again) {
        server.again = false;
        later(id, SETTLE_MS);
      }
    }
  }

  async function collect(id: string, server: Watched): Promise<ServerActivity> {
    const { source } = server;
    const [turns, permissions, questions, forms, plans, runs] = await Promise.all([
      source.activeTurns(WAIT),
      absent(source.listPermissions(WAIT)),
      absent(source.listQuestions(WAIT)),
      absent(source.listElicitations(WAIT)),
      absent(source.listPlanReviews(WAIT)),
      absent(source.listWorkflowRuns({ limit: 100 }, WAIT)),
    ]);
    const threads = new Map<string, Promise<Thread | undefined>>();
    const thread = (threadId: string) => {
      const known = threads.get(threadId);
      if (known) return known;
      const asked = source.getThread(threadId, WAIT).catch(() => undefined);
      threads.set(threadId, asked);
      return asked;
    };
    const root = async (threadId: string) => {
      const known = server.roots.get(threadId);
      if (known) return known;
      let at = threadId;
      for (const seen = new Set<string>(); !seen.has(at); ) {
        seen.add(at);
        const found = await thread(at);
        if (!found?.isSubagent || !found.parentId) break;
        at = found.parentId;
      }
      server.roots.set(threadId, at);
      return at;
    };
    const title = async (threadId: string) => (await thread(threadId))?.title ?? "";
    const project = options.place(id);

    const waiting: WaitingRequest[] = [];
    const ask = async (
      request: { threadId: string; rootThreadId?: string | null; createdAt: string },
      own: Pick<WaitingRequest, "id" | "kind" | "permission" | "prompt">,
    ) => {
      const chat = request.rootThreadId ?? (await root(request.threadId));
      waiting.push({ connection: id, thread: chat, title: await title(chat), project, createdAt: request.createdAt, ...own });
    };
    await Promise.all([
      // Auto's reviewer is on it: it may never need the person.
      ...permissions
        .filter((item) => item.review?.status !== "reviewing")
        .map((item) => ask(item, { id: item.permissionId, kind: "approval", permission: item })),
      ...questions.map((item) => ask(item, { id: item.questionId, kind: "question", prompt: item.prompt })),
      ...forms.map((item) => ask(item, { id: item.id, kind: "question", prompt: item.message })),
      ...plans.map((item) => ask(item, { id: item.id, kind: "plan", prompt: item.title })),
    ]);
    waiting.sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.id.localeCompare(b.id));

    const busy = new Set<string>();
    /** The chat's own turn says since when; an agent's only while it alone runs. */
    const since = new Map<string, string>();
    await Promise.all(
      turns.map(async (turn) => {
        const chat = await root(turn.threadId);
        busy.add(chat);
        if (turn.threadId === chat || !since.has(chat)) since.set(chat, turn.createdAt);
      }),
    );
    const orphans = runs.filter((run) => run.status === "running" && !run.threadId);
    for (const run of runs) if (run.status === "running" && run.threadId) busy.add(await root(run.threadId));
    const working = await Promise.all(
      [...busy].sort().map(async (chat): Promise<WorkingChat> => {
        const startedAt = since.get(chat);
        return { connection: id, thread: chat, title: await title(chat), project, ...(startedAt ? { startedAt } : {}) };
      }),
    );
    // A workflow started outside any chat works as well.
    working.push(...orphans.map((run) => ({ connection: id, thread: "", title: run.workflowName, project })));
    return { working, waiting };
  }

  return {
    /** Starts following a server, or follows it at its new address. */
    watch(id: string, source: ActivitySource, local: boolean) {
      const before = servers.get(id);
      if (before?.timer !== undefined) cancel(before.timer);
      servers.set(id, {
        source,
        local,
        state: before?.state ?? { working: [], waiting: [] },
        roots: before?.roots ?? new Map(),
        due: 0,
        reading: false,
        again: false,
      });
      later(id, 0);
    },
    /** Reads a server again: its stream has just begun, or begun again. */
    refresh: (id: string) => later(id, 0),
    event(id: string, event: Pick<EventEnvelope, "type">) {
      if (RELEVANT.test(event.type)) later(id, SETTLE_MS);
      else if (event.type.startsWith("workflow.")) later(id, WORKFLOW_MS);
    },
    /** The server stopped answering: nothing of it is known to run. */
    lost(id: string) {
      const server = servers.get(id);
      if (!server || (!server.state.working.length && !server.state.waiting.length)) return;
      server.state = { working: [], waiting: [] };
      options.changed();
    },
    forget(id: string) {
      const server = servers.get(id);
      if (!server) return;
      if (server.timer !== undefined) cancel(server.timer);
      servers.delete(id);
      if (server.state.working.length || server.state.waiting.length) options.changed();
    },
    /** Takes an answered request off at once, ahead of the next read. */
    settled(id: string, request: string) {
      const server = servers.get(id);
      if (!server) return;
      const waiting = server.state.waiting.filter((item) => item.id !== request);
      if (waiting.length !== server.state.waiting.length) {
        server.state = { ...server.state, waiting };
        options.changed();
      }
      later(id, SETTLE_MS);
    },
    working: (only?: "local") =>
      [...servers.values()].filter((item) => !only || item.local).flatMap((item) => item.state.working),
    waiting: () =>
      [...servers.values()]
        .flatMap((item) => item.state.waiting)
        .sort((a, b) => a.createdAt.localeCompare(b.createdAt) || a.id.localeCompare(b.id)),
  };
}

/** A list too new for the server has nothing in it. */
const absent = <T>(read: Promise<T[]>) =>
  read.catch((error: unknown) => {
    if (error instanceof ApiError && (error.status === 404 || error.status === 400)) return [] as T[];
    throw error;
  });
