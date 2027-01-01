import { test } from "node:test";
import assert from "node:assert/strict";
import {
  canBuy,
  canSetPrivacy,
  changesModels,
  cloudCanPay,
  credits,
  forAccount,
  hasSubscription,
  planAction,
  planName,
  plansFor,
  purchasedLabel,
  purchasedPays,
  recommendedPlan,
  settled,
  shortDuration,
  spendableCredits,
  usd,
  waitsForOverage,
  windowRows,
  type BillingState,
  type Plan,
} from "../src/billing";

type Summary = NonNullable<BillingState["summary"]>;
const summary = (fields: Partial<Summary>): Summary => ({
  accountId: "a", accountName: "Sam Rivera", plan: "No plan", accountStatus: "active",
  includedCredits: "0.000000", purchasedCredits: "0.000000", heldCredits: "0", cloudUnits: "0.00",
  cloudUnitsHeld: "0.00", cancelAtPeriodEnd: false, overageOptIn: false,
  billingUrl: "https://pengby.com/app/billing", usageUrl: "https://pengby.com/app/billing/usage",
  ...fields,
});

test("credit formatting retains large integers and never rounds up spendable balances", () => {
  assert.equal(credits("9007199254740993.123456"), `${BigInt("9007199254740993").toLocaleString()}.12`);
  assert.equal(credits("0.000001"), "<0.01");
  assert.equal(credits("0.009999"), "<0.01");
  assert.equal(credits("19.999999"), "19.99");
  assert.equal(credits("0"), "0");
  assert.equal(credits("1.200000"), "1.2");
  assert.equal(credits("NaN"), "—");
});

test("Cloud can pay with a credit that pays now; signed out or loading, nothing is known", () => {
  const state = (fields: Partial<Summary>): BillingState => ({ loggedIn: true, summary: summary(fields) });
  assert.equal(cloudCanPay(state({})), false);
  assert.equal(cloudCanPay(state({ plan: "trial", trial: true, includedCredits: "2000.000000" })), true);
  assert.equal(cloudCanPay(state({ purchasedCredits: "20.000000" })), false, "an older Pengby: Extra usage off");
  assert.equal(cloudCanPay(state({ purchasedCredits: "20.000000", purchasedPays: true })), true, "no plan");
  assert.equal(cloudCanPay(state({ plan: "pro", purchasedCredits: "20.000000", purchasedPays: false })), false);
  assert.equal(cloudCanPay(state({ purchasedCredits: "20.000000", purchasedPays: true, purchasedFrozen: true })), false);
  assert.equal(cloudCanPay(state({ purchasedCredits: "20.000000", overageOptIn: true })), true);
  assert.equal(cloudCanPay(state({ purchasedCredits: "20.000000", overageOptIn: true, purchasedFrozen: true })), false);
  assert.equal(cloudCanPay(state({ includedCredits: "5.000000", accountStatus: "suspended" })), false);
  assert.equal(cloudCanPay({ loggedIn: false }), true);
  assert.equal(cloudCanPay({ loggedIn: true }), true);
});

// Without a plan, purchased (or a new account's starter) credits pay as they are: they count toward the glance
// and never wait for Extra usage. On a plan with it off they still wait.
test("purchased credits count and wait as the account's billing says", () => {
  const starter = summary({ purchasedCredits: "1000.000000", purchasedPays: true, purchasedIsStarter: true });
  assert.equal(purchasedPays(starter), true);
  assert.equal(spendableCredits(starter), "1000");
  assert.equal(waitsForOverage(starter), false);
  assert.equal(purchasedLabel(starter), "Starter credits");
  assert.equal(purchasedLabel(summary({ purchasedCredits: "5.000000" })), "Purchased credits");

  const waiting = summary({ plan: "pro", includedCredits: "3.000000", purchasedCredits: "20.000000", purchasedPays: false });
  assert.equal(spendableCredits(waiting), "3.000000");
  assert.equal(waitsForOverage(waiting), true);
  assert.equal(waitsForOverage({ ...waiting, overageOptIn: true, purchasedPays: true }), false);
  assert.equal(waitsForOverage({ ...waiting, purchasedFrozen: true }), false, "on hold, Extra usage would not help");

  // An older Pengby says nothing: purchased credits pay only with Extra usage on and not on hold.
  const older = summary({ includedCredits: "3.000000", purchasedCredits: "20.000000", overageOptIn: true });
  assert.equal(purchasedPays(older), true);
  assert.equal(spendableCredits(older), "23");
  assert.equal(purchasedPays({ ...older, purchasedFrozen: true }), false);
  assert.equal(waitsForOverage({ ...older, overageOptIn: false }), true);
});

test("a plan reads by its name, never by its code", () => {
  for (const [code, name] of [
    ["pass", "Pass"],
    ["pass_plus", "Pass Plus"],
    ["pass_team", "Team"],
    ["team", "Team"],
    ["max", "Max"],
    ["pro", "Pro"],
    ["ultra", "Ultra"],
    [" PASS-PLUS ", "Pass Plus"],
    // Newer than this app.
    ["pass_family_plus", "Pass Family Plus"],
  ])
    assert.equal(planName(code), name, code);
  for (const none of [undefined, "", "  ", "No plan", "no_plan", "no-plan", "noplan", "none", "free"])
    assert.equal(planName(none), undefined, String(none));
});

test("usage windows say what is left and when each starts over", () => {
  const now = Date.parse("2027-01-01T12:00:00Z");
  const window = (leftPercent: number, resetsAt: string, usedNanos = "20") =>
    ({ usedNanos, limitNanos: "100", resetsAt, leftPercent });
  const on = (usageWindows: Summary["usageWindows"], more: Partial<Summary> = {}) =>
    windowRows(summary({ plan: "pass_plus", usageWindows, ...more }), now);
  const usageWindows = {
    rolling: window(80, "2027-01-01T15:11:30Z"),
    weekly: window(65, "2027-01-04T00:00:00Z"),
    monthly: window(90, "2027-01-20T00:00:00Z"),
  };
  assert.deepEqual(on(usageWindows), [
    { id: "rolling", name: "5-hour window", leftPercent: 80, reset: { kind: "in", minutes: 192 }, ends: false },
    { id: "weekly", name: "This week", leftPercent: 65, reset: { kind: "on", at: "2027-01-04T00:00:00Z" }, ends: false },
    { id: "monthly", name: "This month", leftPercent: 90, reset: { kind: "on", at: "2027-01-20T00:00:00Z" }, ends: false },
  ]);
  // The last month of a plan, or a trial's allowance, ends; the shorter ones still start over.
  assert.deepEqual(on(usageWindows, { cancelAtPeriodEnd: true }).map((row) => row.ends), [false, false, true]);
  assert.deepEqual(on(usageWindows, { trial: true }).map((row) => row.ends), [false, false, true]);
  // Five hours nobody has started; a snapshot older than its reset; a share out of range.
  assert.deepEqual(on({ rolling: window(100, "2027-01-01T17:00:00Z", "0") })[0].reset, { kind: "next" });
  assert.deepEqual(on({ weekly: window(100, "2027-01-04T00:00:00Z", "0") })[0].reset, { kind: "on", at: "2027-01-04T00:00:00Z" });
  assert.deepEqual(on({ rolling: window(140, "2027-01-01T11:00:00Z") })[0], {
    id: "rolling", name: "5-hour window", leftPercent: 100, reset: { kind: "in", minutes: 1 }, ends: false,
  });
  // A plan without the shorter windows, one with a reset nobody can read, no plan, and an older Pengby.
  assert.deepEqual(on({ rolling: null, monthly: usageWindows.monthly }).map((row) => row.id), ["monthly"]);
  assert.deepEqual(on({ rolling: window(80, "soon") }), []);
  assert.deepEqual(on(null), []);
  assert.deepEqual(on(undefined), []);
});

test("a countdown is written in the reader's language", () => {
  assert.equal(shortDuration(192, "en"), "3h 12m");
  assert.equal(shortDuration(120, "en"), "2h");
  assert.equal(shortDuration(45, "en"), "45m");
  assert.match(shortDuration(192, "ru"), /^3\s?ч 12\s?мин$/);
});

test("a plan or a way to pay that changed makes the model lists stale; a balance that moved does not", () => {
  const state = (fields: Partial<Summary>): BillingState => ({ loggedIn: true, summary: summary(fields) });
  const free = state({ purchasedCredits: "5.000000", purchasedPays: true });
  const pass = state({ plan: "pass", includedCredits: "15000.000000" });
  assert.equal(changesModels(free, pass), true, "a Pass was bought");
  assert.equal(changesModels(pass, state({ plan: "pass_plus", includedCredits: "15000.000000" })), true, "an upgrade");
  assert.equal(changesModels(pass, state({ plan: "pass", includedCredits: "14999.000000" })), false, "a balance moved");
  assert.equal(changesModels(pass, state({ plan: "pass" })), true, "nothing is left to pay with");
  assert.equal(changesModels(pass, { ...pass, error: "Could not update billing. Reconnecting…" }), false);
  assert.equal(changesModels(pass, { loggedIn: false }), true, "signed out");
  assert.equal(changesModels({ loggedIn: false }, { loggedIn: true }), false, "still loading");
});

const plan = (code: string, fields: Partial<Plan> = {}): Plan => ({
  code, name: code, monthlyPriceUsd: "10", monthlyAiCredits: 15_000, monthlyCloudUnits: 5, includedModelScope: "curated_pass", ...fields,
});
const sold = [
  plan("pass"),
  plan("pass_plus", { monthlyPriceUsd: "40" }),
  plan("max", { monthlyPriceUsd: "100", annualPriceUsd: "1000", includedModelScope: "all" }),
  plan("pass_team", { monthlyPriceUsd: "20", seats: { min: 2, max: 200 } }),
];

test("a person is offered the plans for one, a team those by the seat, and both the one they are on", () => {
  const codes = (plans: Plan[]) => plans.map(({ code }) => code);
  assert.deepEqual(codes(plansFor(sold, false)), ["pass", "pass_plus", "max"]);
  assert.deepEqual(codes(plansFor(sold, true)), ["pass_team"]);
  assert.deepEqual(codes(plansFor(sold, true, "max")), ["max", "pass_team"]);
  assert.equal(recommendedPlan(sold, false), "pass_plus");
  assert.equal(recommendedPlan(sold, true), "pass_team");
  assert.equal(recommendedPlan([plan("pass")], false), undefined, "nothing else is led with in its place");
});

// A second subscription beside the first would bill twice: with one, every other plan is a change of it.
test("a plan is bought once, then changed, and bought again only after its subscription ended", () => {
  const on = (plan: string, subscriptionStatus?: string) => summary({ plan, subscriptionStatus });
  const actions = (s: BillingState["summary"]) => sold.slice(0, 3).map((plan) => planAction(plan, s));
  assert.deepEqual(actions(summary({})), ["buy", "buy", "buy"]);
  assert.deepEqual(actions(undefined), ["buy", "buy", "buy"]);
  // One that waits for a payment or is paused is still there, to pay or resume in Stripe's portal.
  for (const status of ["active", "trialing", "past_due", "unpaid", "incomplete", "paused"]) {
    assert.equal(hasSubscription(on("pass_plus", status)), true, status);
    assert.deepEqual(actions(on("pass_plus", status)), ["switch", "current", "switch"], status);
  }
  for (const status of ["canceled", "incomplete_expired"]) {
    assert.equal(hasSubscription(on("pass_plus", status)), false, status);
    assert.deepEqual(actions(on("pass_plus", status)), ["buy", "buy", "buy"], status);
  }
  for (const none of [undefined, null, summary({}), summary({ subscriptionStatus: null }), summary({ subscriptionStatus: "" })])
    assert.equal(hasSubscription(none), false);
  assert.deepEqual(actions(on("max")), ["buy", "buy", "current"], "a plan given without a subscription");
  assert.deepEqual(actions(summary({ plan: "trial", trial: true })), ["buy", "buy", "buy"], "the free trial");
});

test("paying by the year is a change of the monthly subscription, and the other way round", () => {
  const [pass, , max] = sold;
  const on = (plan: string, billingInterval?: string) => summary({ plan, subscriptionStatus: "active", billingInterval });
  assert.equal(planAction(max, on("max", "month"), "month"), "current");
  assert.equal(planAction(max, on("max", "month"), "year"), "switch");
  assert.equal(planAction(max, on("max", "year"), "year"), "current");
  assert.equal(planAction(max, on("max", "year"), "month"), "switch");
  assert.equal(planAction(max, on("max"), "year"), "switch", "a subscription that does not say is monthly");
  assert.equal(planAction(max, { ...on("max", "month"), subscriptionStatus: "unpaid" }, "year"), "switch");
  // The Pass has no yearly price, so the choice says nothing about it.
  assert.equal(planAction(pass, on("pass", "month"), "year"), "current");
  // Without a subscription there is nothing to change.
  assert.equal(planAction(max, summary({ plan: "max" }), "year"), "current", "a plan given without a subscription");
  assert.equal(planAction(max, summary({}), "year"), "buy");
});

test("a change says which account it was made for, once that is known", () => {
  assert.deepEqual(forAccount({ loggedIn: true, selectedAccountId: "a" }), { expectedAccountId: "a" });
  for (const unknown of [undefined, { loggedIn: false }, { loggedIn: true, selectedAccountId: "" }])
    assert.deepEqual(forAccount(unknown), {});
});

test("a team's buttons follow the role Cloud gives: its owner or billing member pays, its owner or admin sets privacy", () => {
  const may = (role?: string) => [canBuy({ id: "a", name: "Team", role }), canSetPrivacy({ id: "a", name: "Team", role })];
  assert.deepEqual(may("owner"), [true, true]);
  assert.deepEqual(may("billing"), [true, false]);
  assert.deepEqual(may("admin"), [false, true]);
  assert.deepEqual(may("member"), [false, false]);
  assert.deepEqual(may(), [true, true]);
});

test("prices drop the cents of whole dollars and follow the interface language", () => {
  assert.equal(usd("10", "en"), "$10");
  assert.equal(usd("10.60", "en"), "$10.60");
  assert.equal(usd(1000 / 12, "en"), "$83.33");
  assert.equal(usd("1000", "de").replace(/\s/g, " "), "1.000 $");
  // Kept in its own order inside a right-to-left sentence, which would show "$US 10".
  assert.equal(usd("10", "ar").replace(/\s/g, " "), "\u206610 US$\u2069");
});

test("a checkout is over once what it was for came in, not when something else moved", () => {
  const before = summary({ purchasedCredits: "5000.000000", includedCredits: "100.000000" });
  const spent = { ...before, includedCredits: "90.000000", purchasedCredits: "4999.999999" };
  const topped = { ...before, purchasedCredits: "15000.000000" };
  const plus = { ...before, plan: "pass_plus", subscriptionStatus: "active", billingInterval: "month" };
  assert.equal(settled({ kind: "topup", before }, spent), false);
  assert.equal(settled({ kind: "topup", before }, plus), false);
  assert.equal(settled({ kind: "topup", before }, topped), true);
  assert.equal(settled({ kind: "subscription", before }, topped), false);
  assert.equal(settled({ kind: "subscription", before }, plus), true);
  assert.equal(settled({ kind: "trial", before }, { ...before, plan: "trial", subscriptionStatus: "trialing" }), true);
  assert.equal(settled({ kind: "trial", before }, { ...before, trial: true }), true);
  // A card already used for a trial: the page says so, and the browser has nothing left to finish.
  assert.equal(settled({ kind: "trial", before }, { ...before, trialRefused: true }), true);
  assert.equal(settled({ kind: "trial", before }, { ...before, trial: false, trialRefused: false }), false, "only said aloud");
  assert.equal(settled({ kind: "portal", before: plus }, { ...plus, includedCredits: "1.000000" }), false);
  for (const change of [{ cancelAtPeriodEnd: true }, { billingInterval: "year" }, { seats: 3 }, { plan: "max" }])
    assert.equal(settled({ kind: "portal", before: plus }, { ...plus, ...change }), true, JSON.stringify(change));
  // Another account, or none, has nothing to wait for.
  assert.equal(settled({ kind: "topup", before }, { ...before, accountId: "b" }), true);
  assert.equal(settled({ kind: "topup", before }, undefined), true);
});
