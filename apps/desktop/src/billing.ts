/** One of the windows a plan's included credits are paced by. */
export type UsageWindow = {
  /** Spent so far plus what requests in flight hold, in nanos. */
  usedNanos: string;
  limitNanos: string;
  resetsAt: string;
  /** What is left, 0 to 100; what requests in flight hold counts as left. */
  leftPercent: number;
};

/** Public account data only. Cloud credentials stay in the native account client. */
export type BillingState = {
  loggedIn: boolean;
  error?: string | null;
  summary?: {
    accountId: string;
    accountName: string;
    plan: string;
    subscriptionStatus?: string | null;
    accountStatus: string;
    /** Credits left, counting what requests in flight hold, so the balance does not dip during a reply. */
    includedCredits: string;
    purchasedCredits: string;
    /** Credits requests in flight hold; part of the balances above. */
    heldCredits: string;
    cloudUnits: string;
    cloudUnitsHeld: string;
    resetsAt?: string | null;
    periodEndsAt?: string | null;
    cancelAtPeriodEnd: boolean;
    overageOptIn: boolean;
    billingUrl: string;
    usageUrl: string;
    /** Seats on a per-seat (Team) plan. */
    seats?: number | null;
    /** `month` or `year` for a subscription. */
    billingInterval?: string | null;
    /** The current allowance is the one-time trial. */
    trial?: boolean;
    trialAvailable?: boolean;
    /** A trial checkout saved a card that had already been used for a trial. */
    trialRefused?: boolean;
    /** Purchased credits are on hold and pay for nothing. */
    purchasedFrozen?: boolean;
    /** Purchased credits pay for model requests now: Extra usage is on, or there is no plan or trial. Never while
     * on hold. Absent from an older Pengby, which let them pay only with Extra usage on (see `purchasedPays`). */
    purchasedPays?: boolean;
    /** The purchased balance is a new account's free starter credits, with nothing bought yet. */
    purchasedIsStarter?: boolean;
    autoTopup?: boolean;
    autoTopupFailure?: string | null;
    /** Days the credits that can pay last at the last week's pace. */
    daysLeft?: number | null;
    /** The account has a plan or has held credits (purchased or starter ones), yet no AI credit can pay. */
    outOfCredits?: boolean;
    /** How the included credits are paced: five hours from the first request, the week and the allowance period.
     * A plan without the shorter ones has the last only; absent without a plan, and from an older Pengby. */
    usageWindows?: {
      rolling?: UsageWindow | null;
      weekly?: UsageWindow | null;
      monthly?: UsageWindow | null;
    } | null;
  } | null;
};

/** Whether the account's purchased credits pay for model requests now, as its summary says; without that word,
 * the older rule: only with Extra usage on, and never while on hold. */
export function purchasedPays(s: NonNullable<BillingState["summary"]>): boolean {
  return s.purchasedPays ?? (s.overageOptIn && !s.purchasedFrozen);
}

/** Whether Pengby Cloud models can be paid for, as far as `state` says: false only for a signed-in account
 * whose summary shows no credit that can pay (nothing included left, and purchased credits none, waiting on
 * Extra usage on a plan, or on hold), or that is not active. Signed out or still loading, nothing is known. */
export function cloudCanPay(state: BillingState): boolean {
  const s = state.summary;
  if (!state.loggedIn || !s) return true;
  const some = (value: string) => /[1-9]/.test(value);
  return (
    s.accountStatus === "active" &&
    (some(s.includedCredits) || (purchasedPays(s) && !s.purchasedFrozen && some(s.purchasedCredits)))
  );
}

/** The credits that can pay now, for a glance: included ones, plus purchased ones while they pay. */
export function spendableCredits(s: NonNullable<BillingState["summary"]>): string {
  return purchasedPays(s) && !s.purchasedFrozen ? addCredits(s.includedCredits, s.purchasedCredits) : s.includedCredits;
}

/** Whether the model lists read before `after` arrived may be out of date: the account's plan, or whether Cloud can
 * be paid at all, is not what it was. A balance that only moved changes no list. */
export function changesModels(before: BillingState, after: BillingState): boolean {
  return before.summary?.plan !== after.summary?.plan || cloudCanPay(before) !== cloudCanPay(after);
}

/** Purchased credits sit unspent until Extra usage is turned on: on a plan with it off. Without a plan they pay
 * as they are, and on hold it would not help. */
export function waitsForOverage(s: NonNullable<BillingState["summary"]>): boolean {
  return !purchasedPays(s) && !s.overageOptIn && !s.purchasedFrozen && /[1-9]/.test(s.purchasedCredits);
}

/** The English key naming the purchased balance: a new account's free credits until it buys some. */
export function purchasedLabel(s: NonNullable<BillingState["summary"]>): string {
  return s.purchasedIsStarter ? "Starter credits" : "Purchased credits";
}

/** Round down at the display boundary so tiny balances never become overspendable. */
export function credits(value: string): string {
  const match = /^(\d+)(?:\.(\d+))?$/.exec(value);
  if (!match) return "—";
  const whole = BigInt(match[1]).toLocaleString();
  const fraction = (match[2] ?? "").slice(0, 2).replace(/0+$/, "");
  if (whole === "0" && !fraction && /[1-9]/.test(match[2] ?? "")) return "<0.01";
  return fraction ? `${whole}.${fraction}` : whole;
}

/** Sum two decimal credit strings exactly, so a total never rounds up past the parts. */
export function addCredits(a: string, b: string): string {
  const scaled = (value: string) => {
    const match = /^(\d+)(?:\.(\d+))?$/.exec(value);
    if (!match) return 0n;
    return BigInt(match[1]) * 1_000_000n + BigInt((match[2] ?? "").slice(0, 6).padEnd(6, "0"));
  };
  const total = scaled(a) + scaled(b);
  const fraction = (total % 1_000_000n).toString().padStart(6, "0").replace(/0+$/, "");
  return (total / 1_000_000n).toString() + (fraction ? "." + fraction : "");
}

/** A glanceable balance: whole credits once there are enough for fractions not to matter. */
export function creditsShort(value: string): string {
  const whole = /^(\d+)/.exec(value)?.[1];
  return whole && BigInt(whole) >= 100n ? BigInt(whole).toLocaleString() : credits(value);
}

/** The name a plan goes by, from the code Cloud gives it (`pass_plus` is "Pass Plus"); "no plan" variants mean
 * none. A plan newer than this app reads as its code's words. Mirrors `plan_display_name` in
 * crates/haarness-account/src/billing.rs. */
export function planName(plan: string | undefined): string | undefined {
  const words = (plan ?? "").toLowerCase().split(/[\s_-]+/).filter(Boolean);
  const code = words.join("_");
  if (!code || /^(no_?plan|none|free)$/.test(code)) return undefined;
  // Seats at the Pass's price, and the older plan with seats.
  if (code === "pass_team") return "Team";
  return words.map((word) => word.charAt(0).toUpperCase() + word.slice(1)).join(" ");
}

/** When a window starts over, as its reader needs it: `next`, five hours nobody has started yet; `in`, whole
 * minutes under a day away, rounded up so that nobody comes back early; `on`, a day further off. */
export type WindowReset = { kind: "next" } | { kind: "in"; minutes: number } | { kind: "on"; at: string };

export type WindowRow = {
  id: "rolling" | "weekly" | "monthly";
  /** The English key naming it. */
  name: string;
  leftPercent: number;
  reset: WindowReset;
  /** It stops there instead of starting over: a trial's allowance, or one on a plan set to end. */
  ends: boolean;
};

const DAY_MINUTES = 24 * 60;

/** The windows the included credits are paced by, as they stand at `now`; empty without any. */
export function windowRows(s: NonNullable<BillingState["summary"]>, now: number): WindowRow[] {
  const named = [
    ["rolling", "5-hour window"],
    ["weekly", "This week"],
    ["monthly", "This month"],
  ] as const;
  return named.flatMap(([id, name]) => {
    const window = s.usageWindows?.[id];
    const at = Date.parse(window?.resetsAt ?? "");
    if (!window || Number.isNaN(at)) return [];
    const minutes = Math.max(1, Math.ceil((at - now) / 60_000));
    const reset: WindowReset =
      id === "rolling" && !/[1-9]/.test(window.usedNanos)
        ? { kind: "next" }
        : minutes < DAY_MINUTES
          ? { kind: "in", minutes }
          : { kind: "on", at: window.resetsAt };
    return [{
      id,
      name,
      leftPercent: Math.min(100, Math.max(0, window.leftPercent)),
      reset,
      ends: id === "monthly" && (!!s.trial || s.cancelAtPeriodEnd),
    }];
  });
}

/** Hours and minutes in `language`'s own short words ("3h 12m"). */
export function shortDuration(minutes: number, language: string): string {
  const part = (value: number, unit: string) =>
    new Intl.NumberFormat(language, { style: "unit", unit, unitDisplay: "narrow" }).format(value);
  const [hours, rest] = [Math.floor(minutes / 60), minutes % 60];
  return [...(hours ? [part(hours, "hour")] : []), ...(rest || !hours ? [part(rest, "minute")] : [])].join(" ");
}

/** A plan as Cloud sells it (`GET /billing/plans`). Dollar amounts are decimal strings. */
export type Plan = {
  code: string;
  name: string;
  monthlyPriceUsd: string;
  /** What a year costs when it is paid at once; absent for a plan sold by the month only. */
  annualPriceUsd?: string;
  monthlyAiCredits: number;
  monthlyCloudUnits: number;
  /** A plan bought by the seat, for a team: its price and allowances are for one. */
  seats?: { min: number; max: number };
  /** Which models the included credits pay for; absent from an older Cloud, whose plans pay for all. */
  includedModelScope?: "all" | "curated_pass";
};

/** A pack of credits that never expire: what it adds, and what the card is charged with the service fee. */
export type CreditPack = { code: string; faceUsd: string; credits: number; priceUsd: string };

export type PriceList = {
  plans: Plan[];
  topups: CreditPack[];
  trial?: { days: number; aiCredits: number; cloudUnits: number };
  serviceFeePercent?: string;
  fundingFeePercent?: string;
  /** Free credits a person's own new account starts with; 0 when there are none. */
  starterCredits?: number;
};

/** One of the accounts a person belongs to: their own, or a team's with their role in it. */
export type CloudAccount = { id: string; name: string; kind?: string; role?: string };

/** Who is signed in, as the account client says: never a credential. */
export type CloudSession = {
  loggedIn: boolean;
  authKind?: string;
  scopes?: string[];
  user?: { email?: string; displayName?: string };
  accounts?: CloudAccount[];
  selectedAccountId?: string;
  selectedRouterId?: string;
  /** The official Pengby Cloud, whose new accounts start with free credits. */
  officialCloud?: boolean;
};

/** What every change of billing or privacy says of whom it is for: the account on screen. The account client sends
 * nothing once another one is active; no window can choose an account this way. */
export const forAccount = (session: CloudSession | undefined): { expectedAccountId?: string } =>
  session?.selectedAccountId ? { expectedAccountId: session.selectedAccountId } : {};

export type PrivacySettings = { regionPolicy: "us_eu" | "global"; allowTraining: boolean };

/** How many models the Pass is for. Cloud's price list does not say. */
export const PASS_MODELS = 28;

/** Whether the account has a subscription to manage: any that has not ended, so also one that is paused or waits for
 * a payment. Another plan is then a change of that subscription and never a second one. */
export function hasSubscription(s: BillingState["summary"]): boolean {
  return !!s?.subscriptionStatus && !["canceled", "incomplete_expired"].includes(s.subscriptionStatus);
}

/** What a plan's button does for the billing period chosen: nothing for what the account is on, a change of the
 * subscription it has, or a purchase. A plan whose subscription ended can be bought again. */
export function planAction(
  plan: Plan,
  s: BillingState["summary"],
  interval: "month" | "year" = "month",
): "current" | "switch" | "buy" {
  const on = s?.plan === plan.code;
  if (!hasSubscription(s)) return on && !s?.subscriptionStatus ? "current" : "buy";
  // A plan sold by the month only is the same plan under either choice.
  return on && (!plan.annualPriceUsd || interval === (s?.billingInterval ?? "month")) ? "current" : "switch";
}

/** The plans to offer an account: those by the seat to a team, the others to a person, and the one it is on. */
export function plansFor(plans: Plan[], team: boolean, current?: string): Plan[] {
  return plans.filter((plan) => !!plan.seats === team || plan.code === current);
}

/** The plan to lead with: Pass Plus, or a team's first. */
export function recommendedPlan(plans: Plan[], team: boolean): string | undefined {
  return (team ? plans.find((plan) => plan.seats) : plans.find((plan) => plan.code === "pass_plus"))?.code;
}

/** Cloud lets a team's owner or a billing member buy, and its owner or an admin set its privacy. An account that
 * does not say its role is let through: Cloud has the last word. */
export const canBuy = (account: CloudAccount | undefined) => !account?.role || ["owner", "billing"].includes(account.role);
export const canSetPrivacy = (account: CloudAccount | undefined) => !account?.role || ["owner", "admin"].includes(account.role);

/** Dollars as `language` writes them: whole ones without cents. */
export function usd(amount: string | number, language: string): string {
  const value = Number(amount);
  const text = new Intl.NumberFormat(language, {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: Number.isInteger(value) ? 0 : 2,
    maximumFractionDigits: 2,
  }).format(value);
  // A right-to-left sentence would put the sign of "US$" before its letters, so the amount keeps its own order.
  return text.includes("\u200f") ? `\u2066${text.replaceAll("\u200f", "")}\u2069` : text;
}

/** What was opened in the browser, and the billing it was opened from. */
export type Checkout = { kind: "subscription" | "topup" | "trial" | "portal"; before: BillingState["summary"] };

/** Whether what `checkout` was opened for has come in, so that nothing is left to finish in the browser. A change
 * made in the portal shows as another plan, interval, number of seats or end; a trial, as begun or as refused. */
export function settled(checkout: Checkout, now: BillingState["summary"]): boolean {
  const before = checkout.before;
  if (!now || before?.accountId !== now.accountId) return true;
  if (checkout.kind === "topup") return !atMost(now.purchasedCredits, before.purchasedCredits);
  const terms = (s: NonNullable<BillingState["summary"]>) =>
    JSON.stringify([
      s.plan,
      s.subscriptionStatus ?? null,
      s.billingInterval ?? null,
      s.seats ?? null,
      s.cancelAtPeriodEnd,
      !!s.trial,
      !!s.trialRefused,
    ]);
  return terms(now) !== terms(before);
}

/** Whether decimal credits `a` are no more than `b`, exactly. */
function atMost(a: string, b: string): boolean {
  const scaled = (value: string) => {
    const [whole, fraction = ""] = value.split(".");
    return BigInt((whole || "0") + fraction.slice(0, 6).padEnd(6, "0"));
  };
  try {
    return scaled(a) <= scaled(b);
  } catch {
    return true;
  }
}
