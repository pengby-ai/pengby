/**
 * The chat the side bar shows. It reads the chat once, then follows the server's events, and tells the view what
 * changed. It knows nothing of VS Code, so tests run it against a server of their own.
 */

import { randomUUID } from "node:crypto";
import { ApiError } from "../../typescript/src/transport.js";
import type { Api } from "../../typescript/src/api.js";
import type {
  EngineInfo,
  EventEnvelope,
  FileDiff,
  Item,
  PendingPermissionInfo,
  PendingQuestionInfo,
  PermissionReply,
  ProviderInfo,
  Thread,
  Turn,
} from "../../typescript/src/types.js";
import type { Connection } from "./connection.ts";
import { compose, type Attachment } from "./context.ts";
import type { ToView, ViewState } from "./protocol.ts";
import { approval, question, Rows } from "./rows.ts";

export interface Host {
  post(message: ToView): void;
  /** The chat this folder had open last. */
  remembered(): string | undefined;
  remember(chat: string | undefined): void;
  /** Between two looks for a server that went away. */
  retryMs?: number;
}

/** What a server says it can do: chats on other engines, and changing a message the agent has not read. */
const ENGINES = "engines.v1";
const STEER_EDIT = "steer-edit.v1";
/** The model a chat names while its engine picks one itself. */
const ENGINE_CHOICE = "default";

/** Why a waiting message could not be changed, by what the server answers. */
function late(answer: string): string {
  if (/already read/i.test(answer)) return "This message was already read by the agent.";
  if (/already removed/i.test(answer)) return "This message was already removed or moved to the queue.";
  return "It is too late to change this message.";
}

/** How long text is gathered before the view gets it: a fast model writes many times in a frame. */
const GATHER = 40;

export class Chat {
  private thread?: Thread;
  private turn?: string;
  private capabilities: readonly string[] = [];
  /** What engines and models are called, and the chat's engine and model it was asked for last. */
  private names: { engines: EngineInfo[]; providers: ProviderInfo[] } = { engines: [], providers: [] };
  private named?: string;
  private learning = false;
  private readonly rows = new Rows();
  private readonly approvals = new Map<string, PendingPermissionInfo>();
  private readonly questions = new Map<string, PendingQuestionInfo>();
  private attachments: Attachment[] = [];
  private editor?: { label: string; text: string };
  private text = "";
  private unsent = "";
  private gathering?: NodeJS.Timeout;
  private follow?: AbortController;
  private readonly life = new AbortController();

  constructor(
    readonly connection: Connection,
    private readonly host: Host,
  ) {}

  get id(): string | undefined {
    return this.thread?.id;
  }

  get state(): ViewState {
    return {
      connection: this.connection.state,
      detail: this.connection.detail,
      chat: this.thread && { id: this.thread.id, title: this.thread.title, ...this.runs(this.thread) },
      rows: this.rows.all,
      running: this.turn !== undefined,
      changeable: this.changeable,
      text: this.text,
      approvals: [...this.approvals.values()].map(approval),
      questions: [...this.questions.values()].map(question),
      attachments: this.attachments.map(({ id, label }) => ({ id, label })),
      editor: this.shownEditor?.label,
    };
  }

  /** The engine of `thread`. None for Pengby itself. */
  private engine(thread: Thread): string | undefined {
    return thread.engine?.type === "external" ? thread.engine.instanceId : undefined;
  }

  /** What answers in the chat. No server tells a chat's effort, except that it is Ultracode. */
  private runs(thread: Thread): { engine?: string; model?: string; effort?: string } {
    const id = this.engine(thread);
    const engine = this.names.engines.find((engine) => engine.id === id);
    const provider = this.names.providers.find((provider) => provider.id === thread.provider);
    const model = id
      ? engine?.models?.find((model) => model.id === thread.model)?.name
      : provider?.models.find((model) => model.id === thread.model)?.displayName;
    // An id only says something where no name is to come.
    const named = (name: string | undefined, id: string) => name || (this.learning ? undefined : id);
    return {
      engine: id && named(engine?.name, id),
      model: id && thread.model === ENGINE_CHOICE ? undefined : named(model, thread.model),
      effort: thread.ultracode ? "Ultracode" : undefined,
    };
  }

  /**
   * Whether a message the agent has not read can be taken back or rewritten. Not in a chat on an engine, which is handed
   * each message as it comes.
   */
  private get changeable(): boolean {
    return !!this.connection.api && !!this.thread && !this.engine(this.thread) && this.turn !== undefined && this.capabilities.includes(STEER_EDIT);
  }

  /** Sends the view everything, as when it opens. */
  show(): void {
    this.unsent = "";
    this.host.post({ type: "state", ...this.state });
  }

  /** Connects and opens the folder's last chat. Without `start`, only to a server that runs. */
  async open(start: boolean): Promise<boolean> {
    if (this.follow && this.connection.api) return true;
    const api = await this.connection.connect(start);
    if (!api) return false;
    if (!this.follow) await this.watch(api);
    return true;
  }

  /** Shows another chat, or with none the empty page a new one starts from. */
  async pick(id?: string): Promise<void> {
    this.host.remember(id);
    this.thread = undefined;
    this.forget();
    const api = this.connection.api;
    if (api && id) await this.read(api, id);
    this.show();
  }

  attach(attachment: Attachment): void {
    this.attachments = [...this.attachments.filter(({ id }) => id !== attachment.id), attachment];
    this.attached();
  }

  detach(id: string): void {
    this.attachments = this.attachments.filter((attachment) => attachment.id !== id);
    this.attached();
  }

  private attached(): void {
    const { attachments, editor } = this.state;
    this.update({ attachments, editor });
  }

  /** What the editor shows, told with the next message unless the person leaves it out. */
  setEditor(editor?: { label: string; text: string }): void {
    if (editor?.label === this.editor?.label && editor?.text === this.editor?.text) return;
    this.editor = editor;
    this.update({ editor: this.shownEditor?.label });
  }

  /** What the editor shows, unless those very lines are attached with their code. */
  private get shownEditor(): { label: string; text: string } | undefined {
    return this.attachments.some(({ label }) => label === this.editor?.label) ? undefined : this.editor;
  }

  /** Sends a message: into the turn that runs, else as a new one, in a new chat when none is open. */
  async send(text: string, withEditor = true): Promise<void> {
    if (!text.trim() && !this.attachments.length) return;
    await this.open(true);
    const api = this.need();
    const attachments = this.attachments;
    const message = compose(text, attachments, withEditor ? this.shownEditor?.text : undefined);
    if (!this.thread) {
      this.thread = await api.createThread({});
      this.host.remember(this.thread.id);
      void this.learn(api);
      this.update({ chat: this.state.chat });
    }
    const chat = this.thread.id;
    // One id for both ways: a message that went through is not sent again.
    const requestId = randomUUID();
    const steer = () => api.queueInput(chat, { requestId, text: message, delivery: "steer" });
    if (this.turn) {
      await steer();
    } else {
      try {
        this.started(await api.startTurn(chat, { requestId, text: message }));
      } catch (error) {
        // Another client started a turn a moment before.
        if (!(error instanceof ApiError) || error.status !== 409) throw error;
        await steer();
      }
    }
    this.attachments = this.attachments.filter((attachment) => !attachments.includes(attachment));
    this.attached();
    this.host.post({ type: "sent" });
  }

  async stop(): Promise<void> {
    if (this.turn) await this.need().interruptTurn(this.turn);
  }

  /** Rewrites a message the agent has not read yet, where it stands. */
  async edit(row: string, text: string): Promise<void> {
    await this.rework(row, async (api, chat) => {
      const item = await api.editSteeredInput(chat, row, { text });
      // It may have been read since, which the events told first.
      const now = this.thread?.id === chat && this.rows.has(row) ? this.rows.add(item) : undefined;
      if (now) this.host.post({ type: "row", row: now });
    });
  }

  /** Takes a message back before the agent reads it. */
  async remove(row: string): Promise<void> {
    await this.rework(row, async (api, chat) => {
      await api.removeSteeredInput(chat, row);
      if (this.thread?.id === chat) this.gone(row);
    });
  }

  /** Changes a waiting message, and tells the view what became of that. The agent may be the quicker one: that is no failure. */
  private async rework(row: string, change: (api: Api, chat: string) => Promise<void>): Promise<void> {
    let problem: string | undefined;
    const chat = this.thread?.id;
    try {
      const api = this.need();
      if (!chat || !this.changeable || !this.rows.waits(row)) problem = late("");
      else
        await change(api, chat).catch(async (error: unknown) => {
          if (!(error instanceof ApiError) || (error.status !== 404 && error.status !== 409)) throw error;
          problem = late(error.message);
          await this.recheck(api, chat, row);
        });
    } catch (error) {
      problem = error instanceof Error ? error.message : String(error);
    }
    this.host.post({ type: "changed", row, ...(problem ? { problem } : {}) });
  }

  /** Shows a message the server would not change as it is there: read, or gone. */
  private async recheck(api: Api, chat: string, row: string): Promise<void> {
    const items = await api.listItems(chat).catch(() => undefined);
    if (this.thread?.id !== chat) return;
    const item = items?.find(({ id }) => id === row);
    if (items && !item) return this.gone(row);
    if (item) this.rows.add(item);
    const read = this.rows.read(row);
    if (read) this.host.post({ type: "row", row: read });
  }

  private gone(row: string): void {
    if (this.rows.drop(row)) this.host.post({ type: "gone", row });
  }

  /** Answers an approval with one of the choices it was shown with. */
  async approve(id: string, choice: string): Promise<void> {
    const pending = this.approvals.get(id);
    if (!pending || !approval(pending).choices.some((offered) => offered.id === choice)) return;
    let reply: PermissionReply;
    if (choice.startsWith("option:")) {
      const option = pending.options?.find((offered) => `option:${offered.id}` === choice);
      reply = { decision: option?.kind.startsWith("reject") ? "reject" : "once", optionId: option?.id };
    } else {
      reply = { decision: choice as PermissionReply["decision"] };
    }
    await this.settled(this.need().replyPermission(id, reply));
    this.approvals.delete(id);
    this.asked();
  }

  async answer(id: string, answer: string): Promise<void> {
    if (!this.questions.has(id) || !answer.trim()) return;
    await this.settled(this.need().replyQuestion(id, { answer }));
    this.questions.delete(id);
    this.asked();
  }

  /** Another client may have answered first: then there is nothing left to answer. */
  private async settled(reply: Promise<void>): Promise<void> {
    try {
      await reply;
    } catch (error) {
      if (!(error instanceof ApiError) || (error.status !== 404 && error.status !== 409)) throw error;
    }
  }

  change(row: string, file: string): FileDiff | undefined {
    return this.rows.change(row, file);
  }

  /** What the chat's last turn changed. */
  async changes(): Promise<FileDiff[]> {
    if (!this.thread) return [];
    return this.need().lastTurnDiff(this.thread.id);
  }

  /** The project's chats, forks included; the threads of subagents are left out. */
  async chats(): Promise<Thread[]> {
    await this.open(true);
    const threads = await this.need().listThreads({ sort: "recent" });
    return threads.filter((thread) => !thread.archived && !thread.isSubagent);
  }

  dispose(): void {
    this.life.abort();
    this.follow?.abort();
    clearTimeout(this.gathering);
    this.connection.dispose();
  }

  private need(): Api {
    if (!this.connection.api) throw new Error(this.connection.detail ?? "Pengby is not connected.");
    return this.connection.api;
  }

  private update(change: Extract<ToView, { type: "update" }>["change"]): void {
    this.host.post({ type: "update", change });
  }

  private asked(): void {
    const { approvals, questions } = this.state;
    this.update({ approvals, questions });
  }

  private forget(): void {
    this.rows.clear();
    this.approvals.clear();
    this.questions.clear();
    this.turn = undefined;
    this.text = "";
    this.unsent = "";
  }

  /** Reads the chat whole. The events that come meanwhile are applied after it, by items' own ids. */
  private async read(api: Api, id: string): Promise<void> {
    try {
      const [thread, items, turn, approvals, questions] = await Promise.all([
        api.getThread(id),
        api.listItems(id),
        api.activeTurn(id),
        api.listPermissions(),
        api.listQuestions(),
      ]);
      this.forget();
      this.thread = thread;
      for (const item of items) this.rows.add(item);
      this.turn = turn?.id;
      this.rows.settle(turn?.id);
      for (const pending of approvals) if (this.concerns(pending)) this.approvals.set(pending.permissionId, pending);
      for (const pending of questions) if (this.concerns(pending)) this.questions.set(pending.questionId, pending);
      void this.learn(api);
    } catch (error) {
      if (!(error instanceof ApiError) || error.status !== 404) throw error;
      // Deleted since: start from an empty page.
      this.thread = undefined;
      this.forget();
      this.host.remember(undefined);
    }
  }

  /** Asks what the chat's engine and model are called, once for each. The chat is shown without waiting for it. */
  private async learn(api: Api): Promise<void> {
    const { thread } = this;
    if (!thread) return;
    const engine = this.engine(thread);
    const asked = JSON.stringify([engine, thread.provider, thread.model]);
    if (this.named === asked) return;
    this.named = asked;
    this.learning = true;
    const [engines, providers] = await Promise.all([
      this.capabilities.includes(ENGINES) ? api.listEngines().catch(() => []) : [],
      engine ? this.names.providers : api.providers().catch(() => []),
    ]);
    if (this.named !== asked) return;
    this.learning = false;
    this.names = { engines, providers };
    for (const row of this.rows.name(engines)) this.host.post({ type: "row", row });
    this.update({ chat: this.state.chat });
  }

  /** An approval or question of this chat, or of an agent working for it. */
  private concerns(pending: { threadId: string; rootThreadId?: string | null }): boolean {
    return !!this.thread && (pending.threadId === this.thread.id || pending.rootThreadId === this.thread.id);
  }

  private async watch(api: Api): Promise<void> {
    const follow = new AbortController();
    this.follow = follow;
    try {
      const cursor = await this.hydrate(api);
      void this.listen(api, cursor, AbortSignal.any([follow.signal, this.life.signal])).finally(() => {
        if (this.follow === follow) this.follow = undefined;
        if (!this.life.signal.aborted) void this.again();
      });
    } catch (error) {
      this.follow = undefined;
      this.connection.lost(api, error instanceof Error ? error.message : undefined);
      throw error;
    }
  }

  /** Reads the server's place in its events first, so what happens during the reads is not missed. */
  private async hydrate(api: Api): Promise<number | undefined> {
    const { eventCursor, capabilities } = await api.info();
    this.capabilities = capabilities;
    this.named = undefined;
    const id = this.thread?.id ?? this.host.remembered();
    if (id) await this.read(api, id);
    this.show();
    return eventCursor;
  }

  /** Follows the server's events until it goes away. */
  private async listen(api: Api, after: number | undefined, signal: AbortSignal): Promise<void> {
    let cursor = after;
    while (!signal.aborted) {
      let resync = false;
      try {
        for await (const event of api.events({ after: cursor, signal, idleTimeoutMs: 45_000 })) {
          if (!("eventId" in event)) {
            resync = true;
            break;
          }
          cursor = event.eventId;
          this.take(event);
        }
      } catch {
        // Looked into below.
      }
      if (signal.aborted) return;
      try {
        if (resync) cursor = await this.hydrate(api);
        // The stream ended: a server that still answers goes on from where it was.
        else await api.info({ timeoutMs: 5_000 });
      } catch {
        this.connection.lost(api);
        return;
      }
      await this.pause(resync ? 0 : 250);
    }
  }

  /** Looks for the server until it is back, as after an update. It is not started again: nobody asked for it. */
  private async again(): Promise<void> {
    this.turn = undefined;
    this.show();
    while (!this.life.signal.aborted && !this.follow) {
      await this.pause(this.host.retryMs ?? 3_000);
      if (this.follow || this.life.signal.aborted) return;
      try {
        if (await this.open(false)) return;
      } catch {
        // Not yet.
      }
    }
  }

  private pause(ms: number): Promise<void> {
    return new Promise((resolve) => {
      const done = () => {
        clearTimeout(timer);
        this.life.signal.removeEventListener("abort", done);
        resolve();
      };
      const timer = setTimeout(done, ms);
      this.life.signal.addEventListener("abort", done, { once: true });
    });
  }

  private take(event: EventEnvelope): void {
    const chat = this.thread?.id;
    if (!chat || (event.threadId !== chat && event.rootThreadId !== chat)) return;
    const own = event.threadId === chat;
    const payload = (event.payload ?? {}) as Record<string, unknown>;
    switch (event.type) {
      case "turn.text_delta":
        if (own && typeof payload.delta === "string") this.wrote(payload.delta);
        break;
      case "item.created":
      case "item.updated": {
        if (!own) break;
        const item = event.payload as unknown as Item;
        if (!item.data) break;
        // A change to an earlier answer does not end the one being written.
        if (item.data.type === "assistant_message" && !this.rows.has(item.id)) this.wrote();
        for (const row of this.rows.take(item)) this.host.post({ type: "row", row });
        break;
      }
      case "item.deleted":
        if (own) this.gone(String(payload.itemId));
        break;
      case "turn.started":
        if (own) this.started(event.payload as unknown as Turn);
        break;
      case "turn.finished":
        if (own) this.finished(event.payload as unknown as Turn);
        break;
      case "permission.requested": {
        const pending = { threadId: event.threadId, rootThreadId: event.rootThreadId, ...payload } as unknown as PendingPermissionInfo;
        if (pending.permissionId) this.approvals.set(pending.permissionId, pending);
        this.asked();
        break;
      }
      case "permission.resolved":
        if (this.approvals.delete(String(payload.permissionId))) this.asked();
        break;
      case "question.requested": {
        const pending = { threadId: event.threadId, rootThreadId: event.rootThreadId, ...payload } as unknown as PendingQuestionInfo;
        if (pending.questionId) this.questions.set(pending.questionId, pending);
        this.asked();
        break;
      }
      case "question.resolved":
        if (this.questions.delete(String(payload.questionId))) this.asked();
        break;
      case "thread.updated":
        if (own && payload.id === chat) {
          this.thread = event.payload as unknown as Thread;
          if (this.connection.api) void this.learn(this.connection.api);
          this.update({ chat: this.state.chat, changeable: this.changeable });
        }
        break;
      default:
    }
  }

  private started(turn: Turn): void {
    // The answer to the request and the event may come in either order, or after a very short turn's end.
    if (turn.status !== "running" && turn.status !== "queued") return;
    if (this.turn === turn.id || this.over === turn.id) return;
    this.turn = turn.id;
    this.update({ running: true, changeable: this.changeable });
  }

  private over?: string;

  private finished(turn: Turn): void {
    this.over = turn.id;
    this.wrote();
    this.turn = undefined;
    for (const row of this.rows.settle()) this.host.post({ type: "row", row });
    this.update({ running: false, changeable: false });
  }

  /** Adds to the answer being written, or with nothing ends it: its item has come, or its turn is over. */
  private wrote(delta?: string): void {
    if (delta === undefined) {
      clearTimeout(this.gathering);
      this.gathering = undefined;
      this.text = "";
      this.unsent = "";
      return;
    }
    this.text += delta;
    this.unsent += delta;
    this.gathering ??= setTimeout(() => {
      this.gathering = undefined;
      if (this.unsent) this.host.post({ type: "delta", text: this.unsent });
      this.unsent = "";
    }, GATHER);
  }
}
