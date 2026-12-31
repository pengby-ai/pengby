import type * as T from "@haarness/sdk";
import { createEffect, on } from "solid-js";
import { createStore, produce, reconcile } from "solid-js/store";

/**
 * The agent teams of the open project, as the strip above the message box and
 * the board beside the chat (SwarmBoard.tsx) show them. The team of a chat is
 * read when the chat opens and when the connection comes back; its events keep
 * it current from then on. A chat without one, and a server without teams,
 * show nothing.
 */

/** Servers with `/v1/teams`, `/swarm` and the `team.*` events. */
export const TEAMS = "teams.v1";
/** The member that leads a team, whose chat the team belongs to. */
export const COORDINATOR = "coordinator";
/** Who the person is on a board. */
export const PERSON = "user";

/** How a member and a task stand, as catalog keys. */
export const memberWords: Record<T.TeamMemberStatus, string> = {
  idle: "Idle",
  working: "Working",
  waiting: "Waiting for you",
  done: "Done",
  failed: "Failed",
  stopped: "Stopped",
};
export const taskWords: Record<T.TeamTaskStatus, string> = {
  open: "Open (task)",
  in_progress: "In progress",
  review: "Review",
  done: "Done",
  blocked: "Blocked",
};
/** Catalog keys reached through the tables above, for the catalog guard. */
export const swarmKeys = [...Object.values(memberWords), ...Object.values(taskWords)];

export interface SwarmSource {
  connection: () => { id: string; capabilities: readonly string[] } | undefined;
  /** The connection is up, not coming back. */
  connected: () => boolean;
  selected: () => string;
  call: <V>(connection: string, method: string, args: unknown[]) => Promise<V>;
}

const put = <V>(all: readonly V[], value: V, same: (known: V) => boolean) =>
  all.some(same) ? all.map((known) => (same(known) ? value : known)) : [...all, value];

/**
 * A team with one of its events taken in; the same team when the event is
 * about another one. Told twice, or late, an event changes nothing more.
 */
export function followTeam(team: T.TeamSnapshot, type: string, payload: unknown): T.TeamSnapshot {
  const id = team.team.id;
  const said = payload as {
    team?: T.Team;
    member?: T.TeamMember;
    task?: T.TeamTask;
    message?: T.TeamMessage;
  };
  if (type === "team.updated" && said.team?.id === id) return { ...team, team: said.team };
  if (type === "team.member_updated" && said.member?.teamId === id) {
    const member = said.member;
    return { ...team, members: put(team.members, member, (known) => known.id === member.id) };
  }
  if (type === "team.task_updated" && said.task?.teamId === id) {
    const task = said.task;
    return { ...team, tasks: put(team.tasks, task, (known) => known.id === task.id) };
  }
  if (type === "team.message_posted" && said.message?.teamId === id) {
    const message = said.message;
    return {
      ...team,
      messages: put(team.messages, message, (known) => known.id === message.id).sort((a, b) => a.sequence - b.sequence),
    };
  }
  return team;
}

/** The team an event is about. */
export function teamOf(type: string, payload: unknown): string | undefined {
  if (!type.startsWith("team.")) return undefined;
  const said = payload as {
    team?: { id?: string };
    member?: { teamId?: string };
    task?: { teamId?: string };
    message?: { teamId?: string };
  };
  return said.team?.id ?? said.member?.teamId ?? said.task?.teamId ?? said.message?.teamId;
}

/** How a team stands, in numbers. */
export function teamCounts(team: T.TeamSnapshot) {
  const members = (status: T.TeamMemberStatus) => team.members.filter((member) => member.status === status).length;
  return {
    working: members("working"),
    waiting: members("waiting"),
    done: team.tasks.filter((task) => task.status === "done").length,
    tasks: team.tasks.length,
  };
}

/** What is still to do comes first, in the order it was planned; what is done after it. */
export function tasksInOrder(tasks: readonly T.TeamTask[]) {
  const done = (task: T.TeamTask) => Number(task.status === "done");
  return [...tasks].sort((a, b) => done(a) - done(b));
}

/** A branch without what every branch of the team starts with. */
export const shortBranch = (branch: string) => branch.split("/").slice(-1)[0] || branch;

/** The `@name` being typed where the caret stands, if one is. */
export function mentionAt(text: string, caret: number): { start: number; typed: string } | undefined {
  const before = text.slice(0, caret);
  const match = /(^|[^\w@/.-])@([a-z0-9-]*)$/i.exec(before);
  return match ? { start: caret - match[2].length - 1, typed: match[2].toLowerCase() } : undefined;
}

/** The members a typed `@name` can still become. */
export function mentionChoices(team: T.TeamSnapshot, typed: string) {
  return team.members.filter((member) => member.name.startsWith(typed));
}

/**
 * A message with the members it names set in bold, for its Markdown: code
 * keeps its `@`s as they are, and so does a name the team has nobody for.
 */
export function markMentions(body: string, names: readonly string[]) {
  const known = new Set(names);
  // Fences and inline code are passed over whole.
  return body.replace(/(```[\s\S]*?(?:```|$)|`[^`\n]*`)|(^|[^\w@/.*-])@([a-z0-9][a-z0-9-]*)/gi, (whole, code, before, name) =>
    code || !known.has(String(name).toLowerCase()) ? whole : `${before}**@${name}**`,
  );
}

export function createSwarm(source: SwarmSource) {
  const [state, set] = createStore<{ teams: Record<string, T.TeamSnapshot | undefined> }>({ teams: {} });
  /** What was said while a team was being read, to be taken in after it. */
  const heard = new Map<symbol, { type: string; payload: unknown }[]>();

  const store = (team: T.TeamSnapshot) => set("teams", team.team.id, reconcile(team, { key: "id" }));

  /** Reads the newest team `chat` leads or works for. */
  async function read(connection: string, chat: string) {
    const known = source.connection();
    if (!chat || known?.id !== connection || !known.capabilities.includes(TEAMS)) return;
    const reading = Symbol();
    const events: { type: string; payload: unknown }[] = [];
    heard.set(reading, events);
    try {
      const [latest] = await source.call<T.Team[]>(connection, "listTeams", [{ threadId: chat, limit: 1 }]);
      if (!latest || source.connection()?.id !== connection) return;
      const team = await source.call<T.TeamSnapshot>(connection, "getTeam", [latest.id]);
      if (source.connection()?.id !== connection) return;
      store(events.reduce((now, event) => followTeam(now, event.type, event.payload), team));
    } catch {
      // Nobody asked for it: the chat shows no team, and the next event or
      // the connection coming back reads it again.
    } finally {
      heard.delete(reading);
    }
  }

  createEffect(
    on(
      () => [source.connection()?.id ?? "", source.selected(), source.connected()] as const,
      ([connection, chat, connected], before) => {
        if (before && before[0] !== connection) set("teams", reconcile({}));
        if (connection && chat && connected) void read(connection, chat);
      },
    ),
  );

  return {
    /** The newest team the chat leads or works for. */
    of(chat: string): T.TeamSnapshot | undefined {
      if (!chat) return undefined;
      return Object.values(state.teams)
        .filter(
          (team): team is T.TeamSnapshot =>
            !!team && (team.team.rootThreadId === chat || team.members.some((member) => member.threadId === chat)),
        )
        .sort((a, b) => b.team.createdAt.localeCompare(a.team.createdAt))[0];
    },
    read,
    /** Takes in one event of the open project. */
    event(connection: string, envelope: T.EventEnvelope) {
      const id = teamOf(envelope.type, envelope.payload);
      if (!id) return;
      for (const events of heard.values()) events.push({ type: envelope.type, payload: envelope.payload });
      const team = state.teams[id];
      if (team) store(followTeam(team, envelope.type, envelope.payload));
      // A team that has just started in the open chat.
      else if (envelope.threadId && envelope.threadId === source.selected() && !heard.size) void read(connection, envelope.threadId);
    },
    /** What the person did, ahead of the event that says so. */
    note(type: string, payload: unknown) {
      const team = state.teams[teamOf(type, payload) ?? ""];
      if (team) store(followTeam(team, type, payload));
    },
    drop: (id: string) => set("teams", produce((teams) => void delete teams[id])),
  };
}

export type Swarm = ReturnType<typeof createSwarm>;
