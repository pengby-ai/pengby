import { mkdirSync, writeFileSync } from "node:fs";
import { createServer, type ServerResponse } from "node:http";
import { join } from "node:path";
import { WebSocketServer } from "ws";

/** The person's own account, and the team they may also belong to. */
export const account = "00000000-0000-4000-8000-00000000d002";
export const team = "00000000-0000-4000-8000-00000000d003";

/** What the account's billing says: its plan's code (none without one) with
 * its subscription's state and billing period, the credits it holds, how much
 * of each window is used, in percent, whether purchased credits pay past the
 * plan, and where its free trial stands. */
export interface PassBilling {
  plan?: string;
  status?: string;
  interval?: "month" | "year";
  included: number;
  purchased: number;
  used?: { rolling?: number; weekly?: number; monthly: number };
  extraUsage?: boolean;
  trial?: "available" | "refused";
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

/** A request the app made: what it asked, of which account, and with which
 * key a repeat of it would be known by. */
export interface PassRequest {
  call: string;
  account: string | null;
  signedIn: boolean;
  key?: string;
  body?: unknown;
}

/** The plans and packs this Cloud sells, as its public price list says. */
const priceList = {
  plans: [
    { code: "pass", name: "Pass", monthlyPriceUsd: "10", monthlyAiCredits: 15_000, monthlyCloudUnits: 5, includedModelScope: "curated_pass" },
    { code: "pass_plus", name: "Pass Plus", monthlyPriceUsd: "40", monthlyAiCredits: 60_000, monthlyCloudUnits: 60, includedModelScope: "curated_pass" },
    { code: "max", name: "Max", monthlyPriceUsd: "100", annualPriceUsd: "1000", monthlyAiCredits: 120_000, monthlyCloudUnits: 300, includedModelScope: "all" },
    { code: "pass_team", name: "Team", monthlyPriceUsd: "20", monthlyAiCredits: 20_000, monthlyCloudUnits: 20, seats: { min: 2, max: 200 }, includedModelScope: "curated_pass" },
  ].map((plan) => ({ diskGb: 20, monthlyEgressGb: 50, maxRunning: 2, purchasable: true, ...plan })),
  topups: [
    { code: "topup_10", faceUsd: "10", credits: 10_000, priceUsd: "10.60" },
    { code: "topup_20", faceUsd: "20", credits: 20_000, priceUsd: "21.20" },
    { code: "topup_50", faceUsd: "50", credits: 50_000, priceUsd: "53.00" },
    { code: "topup_100", faceUsd: "100", credits: 100_000, priceUsd: "106.00" },
    { code: "topup_250", faceUsd: "250", credits: 250_000, priceUsd: "265.00" },
  ],
  trial: { days: 14, aiCredits: 2000, cloudUnits: 5 },
  serviceFeePercent: "6",
  fundingFeePercent: "6",
  starterCredits: 1000,
};

/** Where Stripe's pages are. Their addresses end in a fragment the page does
 * not open without. */
export const stripePages = {
  checkout: "https://checkout.stripe.com/c/pay/cs_test_a1B2c3?locale=en#fidkdWxOYHwnPyd1blpxYHZxWjA0",
  portal: "https://billing.stripe.com/p/session/test_YWNjdF8x",
};

const nanos = (credits: number) => String(credits * 1_000_000);
const amount = (credits: number) => ({ nanos: nanos(credits), credits: credits.toFixed(6), usd: (credits / 1000).toFixed(2) });

/** A Pengby Cloud for tests: one account, its billing, and a router whose
 * model list follows the plan. `become` changes the billing the way a purchase
 * in the browser does, and tells whoever watches it. */
export async function passCloud(
  models: PassModel[],
  first: PassBilling,
  /** The models the account lets in to begin with, and the person's role in a
   * team they also belong to, which has no plan. */
  options: { region?: "us_eu" | "global"; teamRole?: string } = {},
) {
  let billing = first;
  let listings = 0;
  let selling = true;
  let signedInto = account;
  let privacy = { regionPolicy: options.region ?? "global", allowTraining: false };
  const requests: PassRequest[] = [];
  const sockets = new WebSocketServer({ noServer: true });
  const later = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString();
  const wallet = (id: string, billing: PassBilling) => {
    const { included, purchased, used } = billing;
    const window = (percent: number, hours: number) => ({
      status: percent < 100 ? "ok" : "rate_limited",
      percent,
      used: amount(percent),
      limit: amount(100),
      resetsAt: later(hours),
    });
    return {
      billingAccountId: id,
      status: "active",
      overageOptIn: !!billing.extraUsage,
      buckets: [],
      includedAi: amount(included),
      purchased: amount(purchased),
      purchasedPays: !billing.plan || !!billing.extraUsage,
      trialAvailable: billing.trial === "available",
      trialRefused: billing.trial === "refused",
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
    data: models
      .filter((model) => model.region !== "global" || privacy.regionPolicy === "global")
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
    let text = "";
    for await (const part of request) text += part;
    const { pathname, searchParams } = new URL(request.url!, "http://cloud");
    const body = request.headers["content-type"]?.includes("json") && text ? JSON.parse(text) : undefined;
    const whose: string = body?.accountId ?? searchParams.get("accountId") ?? account;
    const held = whose === team ? { included: 0, purchased: 0 } : billing;
    const call = `${request.method} ${pathname}`;
    requests.push({
      call,
      account: body?.accountId ?? searchParams.get("accountId"),
      signedIn: !!request.headers.authorization,
      key: request.headers["idempotency-key"] as string | undefined,
      body,
    });
    switch (call) {
      case "POST /api/v1/billing/checkout":
        return json(response, 200, { checkoutUrl: stripePages.checkout, paymentOperationId: "00000000-0000-4000-8000-00000000e001" });
      case "POST /api/v1/billing/portal":
        return json(response, 200, { portalUrl: stripePages.portal });
      case "PATCH /api/v1/billing/wallet":
        // Nobody is told of it, so the app has to look for itself.
        billing = { ...billing, extraUsage: body.overageOptIn };
        return json(response, 200, wallet(whose, billing));
      case "PATCH /api/v1/account/privacy":
        privacy = { ...privacy, ...body };
        return json(response, 200, privacy);
    }
    switch (pathname) {
      case "/api/v1/billing/plans":
        return selling
          ? json(response, 200, priceList)
          : json(response, 503, { error: { code: "unavailable", message: "Try again shortly." } });
      case "/api/v1/account/privacy":
        return json(response, 200, privacy);
      case "/oauth/token":
        return json(response, 200, { access_token: "renewed", refresh_token: "again", expires_in: 3600 });
      case "/api/v1/me":
        return json(response, 200, {
          user: { id: "u1", displayName: "Sam Rivera", email: "sam@fixture.invalid" },
          accounts: [
            { id: account, name: "Sam Rivera", role: "owner", kind: "personal" },
            ...(options.teamRole ? [{ id: team, name: "Acme", role: options.teamRole, kind: "organization" }] : []),
          ],
          defaultAccountId: signedInto,
        });
      case "/api/v1/billing/wallet":
        return json(response, 200, wallet(whose, held));
      case "/api/v1/billing/subscription":
        return held.plan
          ? json(response, 200, { planCode: held.plan, status: held.status ?? "active", cancelAtPeriodEnd: false, currentPeriodEnd: later(480), billingInterval: held.interval ?? "month" })
          : json(response, 404, { error: { code: "not_found", message: "No subscription" } });
      case "/api/v1/billing/entitlements":
        return json(response, 200, held.plan ? { planCode: held.plan } : {});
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
    /** What the app asked for so far, oldest first; `call` ("POST /api/v1/…")
     * picks one kind of request. */
    requests: (call?: string) => requests.filter((request) => !call || request.call === call),
    /** How often the router was asked for its models. */
    listings: () => listings,
    /** Whether the app follows this account's changes yet. */
    watched: () => sockets.clients.size > 0,
    /** `quietly`: nobody is told, as when the connection that says so broke. */
    become(next: PassBilling, quietly = false) {
      billing = next;
      if (quietly) return;
      for (const link of sockets.clients)
        link.send(JSON.stringify({ type: "entity.changed", entity: "billing", accountId: account }));
    },
    /** Whether the price list can be read. */
    sells(available: boolean) {
      selling = available;
    },
    /** Whose account a sign-in made elsewhere, in a terminal, is now for. */
    signInAs(id: string) {
      signedInto = id;
    },
    /** The settings of an app that uses this Cloud and keeps its sign-in in
     * `folder`, with nobody signed in yet. */
    signedOut(folder: string): Record<string, string> {
      return { HAARNESS_CLOUD_CONFIG_DIR: join(folder, "account"), HAARNESS_CLOUD_API_URL: url, HAARNESS_CLOUD_WEB_ORIGIN: url };
    },
    /** The same for an app that is signed in. */
    signedIn(folder: string): Record<string, string> {
      const settings = this.signedOut(folder);
      const directory = settings.HAARNESS_CLOUD_CONFIG_DIR;
      mkdirSync(directory, { recursive: true });
      writeFileSync(
        join(directory, "credentials.json"),
        JSON.stringify({ apiUrl: url + "/", accessToken: "first", refreshToken: "refresh", accessExpiresAt: later(1) }),
        { mode: 0o600 },
      );
      return settings;
    },
    close() {
      for (const link of sockets.clients) link.terminate();
      server.closeAllConnections();
      server.close();
    },
  };
}
