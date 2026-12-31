/** The Pengby server of one folder: found when it runs, started when it is needed, found again when it went away. */

import { Api } from "../../typescript/src/api.js";
import type { Server } from "./discovery.ts";
import type { ConnectionState } from "./protocol.ts";

export interface Ways {
  /** The server that runs already. Starts nothing. */
  find(folder: string): Promise<Server | undefined>;
  /** That server, or one started now. */
  start(folder: string, signal: AbortSignal): Promise<Server>;
}

export class Connection {
  state: ConnectionState = "disconnected";
  /** Why it is not connected, when something went wrong. */
  detail?: string;
  api?: Api;
  private pending?: Promise<Api | undefined>;
  private readonly life = new AbortController();

  constructor(
    readonly folder: string,
    private readonly ways: Ways,
    private readonly changed: () => void = () => {},
  ) {}

  /**
   * The server's client. Without `start`, `undefined` when none runs. Calls that come while one is under way share it.
   */
  async connect(start: boolean): Promise<Api | undefined> {
    if (this.api) return this.api;
    if (this.pending) {
      const api = await this.pending;
      if (api || !start || this.state === "disconnected") return api ?? (start ? this.connect(true) : undefined);
    }
    this.pending = this.open(start).finally(() => (this.pending = undefined));
    return this.pending;
  }

  private async open(start: boolean): Promise<Api | undefined> {
    try {
      let server = await this.ways.find(this.folder);
      if (!server && start) {
        this.set("starting");
        server = await this.ways.start(this.folder, this.life.signal);
      }
      if (this.life.signal.aborted) return undefined;
      if (!server) {
        this.set("disconnected");
        return undefined;
      }
      this.api = new Api({ baseUrl: server.url, token: server.token });
      this.set("connected");
      return this.api;
    } catch (error) {
      this.set("disconnected", error instanceof Error ? error.message : String(error));
      throw error;
    }
  }

  /** The server stopped answering: the next call looks for it again. */
  lost(api: Api, detail?: string): void {
    if (this.api !== api) return;
    this.api.close();
    this.api = undefined;
    this.set("disconnected", detail);
  }

  dispose(): void {
    this.life.abort();
    this.api?.close();
    this.api = undefined;
  }

  private set(state: ConnectionState, detail?: string): void {
    this.state = state;
    this.detail = detail;
    this.changed();
  }
}
