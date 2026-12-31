import { mkdirSync, writeFileSync } from "node:fs";
import { createServer, type ServerResponse } from "node:http";
import { join } from "node:path";
import { WebSocketServer } from "ws";

const account = "00000000-0000-4000-8000-00000000d002";

/** What the account's billing says: its plan's code (none without one), the
 * credits it holds, how much of each window is used, in percent, and whether
 * purchased credits pay past the plan. */
export interface PassBilling {
  plan?: string;
  included: number;
  purchased: number;
  used?: { rolling?: number; weekly?: number; monthly: number };
  extraUsage?: boolean;
}

/** A listed model: its place in the Pass, when it is in it, and where its
 * hosts are. */
export interface PassModel {
  id: string;
  name: string;
  rank?: number;
  region?: "us_eu" | "global";
  recommended?: boolean;
}

const nanos = (credits: number) => String(credits * 1_000_000);
const amount = (credits: number) => ({ nanos: nanos(credits), credits: credits.toFixed(6), usd: (credits / 1000).toFixed(2) });

/** A Pengby Cloud for tests: one account, its billing, and a router whose
 * model list follows the plan. `become` changes the billing the way a purchase
 * in the browser does, and tells whoever watches it. */
export async function passCloud(models: PassModel[], first: PassBilling) {
  let billing = first;
  let listings = 0;
  const sockets = new WebSocketServer({ noServer: true });
  const later = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString();
  const wallet = () => {
    const { included, purchased, used } = billing;
    const window = (percent: number, hours: number) => ({
      status: percent < 100 ? "ok" : "rate_limited",
      percent,
      used: amount(percent),
      limit: amount(100),
      resetsAt: later(hours),
    });
    return {
      billingAccountId: account,
      status: "active",
      overageOptIn: !!billing.extraUsage,
      buckets: [],
      includedAi: amount(included),
      purchased: amount(purchased),
      purchasedPays: !billing.plan || !!billing.extraUsage,
      heldReserve: amount(0),
      cloudUnitSecondsAvailable: 216_000,
      cloudUnitSecondsReserved: 0,
      egressBytesAvailable: 0,
      egressBytesReserved: 0,
      ...(billing.plan ? { resetsAt: later(480) } : {}),
      ...(used
        ? {
            usageWindows: {
              ...(used.rolling === undefined ? {} : { rolling: window(used.rolling, 3.2) }),
              ...(used.weekly === undefined ? {} : { weekly: window(used.weekly, 72) }),
              monthly: window(used.monthly, 480),
            },
          }
        : {}),
    };
  };
  /** The Pass's plans pay for its models only, the others for all of them. */
  const curated = () => /^pass/.test(billing.plan ?? "");
  const listing = () => ({
    object: "list",
    data: [...models]
      .sort((a, b) => Number(!!b.recommended) - Number(!!a.recommended))
      .map((model) => ({
        id: model.id,
        object: "model",
        name: model.name,
        owned_by: model.id.split("/")[0],
        context_length: 200_000,
        supported_parameters: ["tools"],
        haarness_recommended: !!model.recommended,
        pengby_pass: model.rank !== undefined,
        ...(billing.plan ? { covered_by_plan: !curated() || model.rank !== undefined } : {}),
        ...(model.rank === undefined ? {} : { pass_rank: model.rank, zdr: true, region: model.region ?? "us_eu" }),
      })),
  });
  const json = (response: ServerResponse, status: number, body: unknown) => {
    response.writeHead(status, { "Content-Type": "application/json" });
    response.end(JSON.stringify(body));
  };
  const server = createServer(async (request, response) => {
    for await (const _ of request) { /* nothing here depends on a body */ }
    switch (new URL(request.url!, "http://cloud").pathname) {
      case "/oauth/token":
        return json(response, 200, { access_token: "renewed", refresh_token: "again", expires_in: 3600 });
      case "/api/v1/me":
        return json(response, 200, {
          user: { id: "u1", displayName: "Sam Rivera", email: "sam@fixture.invalid" },
          accounts: [{ id: account, name: "Sam Rivera", role: "owner", kind: "personal" }],
          defaultAccountId: account,
        });
      case "/api/v1/billing/wallet":
        return json(response, 200, wallet());
      case "/api/v1/billing/subscription":
        return billing.plan
          ? json(response, 200, { planCode: billing.plan, status: "active", cancelAtPeriodEnd: false, currentPeriodEnd: later(480), billingInterval: "month" })
          : json(response, 404, { error: { code: "not_found", message: "No subscription" } });
      case "/api/v1/billing/entitlements":
        return json(response, 200, billing.plan ? { planCode: billing.plan } : {});
      case "/api/v1/account/router-session":
        return json(response, 200, { token: "grant", routerUrl: url + "/v1", expiresAt: later(0.08) });
      case "/api/v1/routers":
      case "/api/v1/workspaces":
      case "/api/v1/cloud-agents":
        return json(response, 200, { items: [], nextCursor: null });
      case "/v1/models":
        listings++;
        return json(response, 200, listing());
    }
    json(response, 404, { error: { code: "not_found", message: "Not found" } });
  });
  server.on("upgrade", (request, socket, head) => {
    if (!request.url?.startsWith("/api/v1/events")) return socket.destroy();
    sockets.handleUpgrade(request, socket, head, (link) => {
      link.on("error", () => {});
      link.send(JSON.stringify({ type: "ready" }));
    });
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const url = `http://127.0.0.1:${(server.address() as { port: number }).port}`;
  return {
    url,
    /** How often the router was asked for its models. */
    listings: () => listings,
    /** Whether the app follows this account's changes yet. */
    watched: () => sockets.clients.size > 0,
    become(next: PassBilling) {
      billing = next;
      for (const link of sockets.clients)
        link.send(JSON.stringify({ type: "entity.changed", entity: "billing", accountId: account }));
    },
    /** The settings of an app signed in to this Cloud, whose sign-in it
     * keeps in `folder`. */
    signedIn(folder: string): Record<string, string> {
      const directory = join(folder, "account");
      mkdirSync(directory, { recursive: true });
      writeFileSync(
        join(directory, "credentials.json"),
        JSON.stringify({ apiUrl: url + "/", accessToken: "first", refreshToken: "refresh", accessExpiresAt: later(1) }),
        { mode: 0o600 },
      );
      return { HAARNESS_CLOUD_CONFIG_DIR: directory, HAARNESS_CLOUD_API_URL: url, HAARNESS_CLOUD_WEB_ORIGIN: url };
    },
    close() {
      for (const link of sockets.clients) link.terminate();
      server.closeAllConnections();
      server.close();
    },
  };
}
