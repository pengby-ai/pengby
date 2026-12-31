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
