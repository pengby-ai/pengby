import { For, Show, createEffect, createMemo, createSignal, createUniqueId, on, onCleanup, onMount } from "solid-js";
import { useApp } from "./state";
import { Icon, confirm } from "./ui";
import { Segmented } from "./Segmented";
import { Select } from "./Select";
import { SettingRow as Row } from "./SettingRow";
import { Balances, PlanBadge, UsageWindows, billingDate, initials } from "./BillingSummary";
import { CheckoutConsent, CheckoutNote, createCheckout, loadPrices, prices, pricesMissing } from "./checkout";
import { SignInWaiting, createSignIn } from "./SignIn";
import { billing } from "./cloud-billing";
import { cancelled } from "./error-text";
import { errorLine, formatNumber, language, t } from "./i18n";
import {
  PASS_MODELS,
  canBuy,
  canSetPrivacy,
  forAccount,
  hasSubscription,
  planAction,
  planName,
  plansFor,
  recommendedPlan,
  usd,
  waitsForOverage,
  type CloudSession,
  type CreditPack,
  type Plan,
  type PrivacySettings,
} from "../billing";
import "./billing-settings.css";

/**
 * Settings → Plan & billing: the account's plan, what is left of it, the
 * plans and credits it can buy, and who may serve its models. Everything to
 * pay for opens Stripe in the browser; what comes of it arrives through the
 * billing main watches, so nothing here is reloaded. It belongs to the
 * account, not to a project, and works with none open.
 */
export function BillingSettings() {
  const app = useApp();
  // Nothing is known before the first answer: signed out is an answer too.
  const [account, setAccount] = createSignal<CloudSession>();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [now, setNow] = createSignal(Date.now());
  const signIn = createSignIn();
  /** How many seats each account asked for of each plan. Kept here, as the
   * cards are drawn anew whenever the price list is read. */
  const [wantedSeats, setWantedSeats] = createSignal<Record<string, number>>({});
  let alive = true;
  let reads = 0;

  const selected = () => account()?.accounts?.find((item) => item.id === account()?.selectedAccountId);
  const summary = () =>
    billing().summary?.accountId === account()?.selectedAccountId ? billing().summary : undefined;
  const checkout = createCheckout(summary);
  const keyed = () => account()?.authKind === "api_key";
  const readsBilling = () => !keyed() || !!account()?.scopes?.includes("billing:read");
  const team = () => selected()?.kind === "organization";
  const buyer = () => !keyed() && canBuy(selected());
  const noPrices = () => !prices() && pricesMissing();

  async function refresh() {
    const read = ++reads;
    const value = await window.haarness.account({ action: "status" });
    if (alive && read === reads) setAccount(value);
  }
  async function act(work: () => Promise<unknown>) {
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (cause) {
      if (alive && !cancelled(cause)) setError(errorLine(cause));
    } finally {
      if (alive) setBusy(false);
    }
  }
  const web = (page: string) => void act(() => window.haarness.account({ action: "web", page }));

  const off = window.haarness.onEvent((event) => {
    if (event.kind === "menu" && (event.data as { action?: string })?.action === "account-changed")
      void refresh().catch(() => {});
  });
  onMount(() => {
    void act(refresh);
    void loadPrices();
    const timer = setInterval(() => setNow(Date.now()), 5000);
    onCleanup(() => clearInterval(timer));
  });
  // A sign-in, sign-out or account switch made in a terminal reaches billing
  // first: who it is for is read again with it.
  createEffect(
    on(
      () => `${billing().loggedIn} ${billing().summary?.accountId ?? ""}`,
      () => void refresh().catch(() => {}),
      { defer: true },
    ),
  );
  onCleanup(() => {
    alive = false;
    off();
    // Nobody is left here to come back to.
    if (signIn.active()) signIn.cancel();
  });

  return (
    <div class="billing-settings">
      <Show when={error()}>
        {/* What failed may have been pressed further down the page. */}
        <p class="form-error" role="alert" ref={(line) => queueMicrotask(() => line.scrollIntoView({ block: "nearest" }))}>{error()}</p>
      </Show>
      <Show
        when={account()}
        fallback={
          <Show when={error()} fallback={<p class="muted">{t("Loading billing…")}</p>}>
            <button type="button" disabled={busy()} onClick={() => void act(refresh)}>{t("Retry")}</button>
          </Show>
        }
      >
        {(current) => (
          <Show when={current().loggedIn} fallback={<Welcome />}>
            <Show
              when={readsBilling()}
              fallback={<p class="muted">{t("This API key does not include billing access.")}</p>}
            >
              <CurrentPlan />
              <Plans />
              <Credits />
            </Show>
            <Show when={!keyed()}>
              <Privacy />
            </Show>
            <Row title="Billing on the web" description="Invoices, payment methods, budgets and automatic top-ups.">
              <button type="button" onClick={() => web("billing")}>
                {t("Manage billing")}
                <Icon name="external" size="sm" />
              </button>
            </Row>
          </Show>
        )}
      </Show>
    </div>
  );

  /** In place of the plans when the price list could not be read. */
  function PlansMissing() {
    return (
      <Show when={noPrices()}>
        <p class="billing-missing">
          {t("Plans could not be loaded.")}
          <button type="button" onClick={() => void loadPrices()}>{t("Retry")}</button>
        </p>
      </Show>
    );
  }

  /** Signed out: what an account gives, the sign-in itself, and the prices. */
  function Welcome() {
    const offered = createMemo(() => plansFor(prices()?.plans ?? [], false));
    const from = () => {
      const amounts = offered().map((plan) => Number(plan.monthlyPriceUsd));
      return usd(amounts.length ? Math.min(...amounts) : 10, language());
    };
    // Another Cloud service may give new accounts nothing, so it is said only once known.
    const starter = () => prices()?.starterCredits ?? (account()?.officialCloud ? 1000 : 0);
    return (
      <>
        <section class="billing-welcome" aria-labelledby="billing-welcome-title">
          <span class="billing-welcome-icon" aria-hidden="true"><Icon name="cloud" size="lg" /></span>
          <div class="billing-welcome-text">
            <h2 id="billing-welcome-title">{t("Pengby Pass & Cloud")}</h2>
            <p>
              {t("{count} curated coding models from {price}/month, plus Cloud workspaces that keep running when your laptop sleeps.", {
                count: PASS_MODELS,
                price: from(),
              })}
              <Show when={starter() > 0}>
                {" " + t("New accounts start with {credits} free AI credits.", { credits: formatNumber(starter()) })}
              </Show>
            </p>
            <Show
              when={signIn.active()}
              fallback={
                <div class="billing-welcome-action">
                  <button
                    type="button"
                    class="primary"
                    disabled={busy()}
                    onClick={() => void act(() => signIn.start(refresh))}
                  >
                    {t("Sign in to Pengby")}
                  </button>
                  <span>{t("Opens your browser. You’ll come back here when you’re done.")}</span>
                </div>
              }
            >
              <SignInWaiting flow={signIn} />
            </Show>
          </div>
        </section>
        <Show when={offered().length || noPrices()}>
          <section class="billing-section">
            <header class="billing-heading">
              <h3>{t("Plans")}</h3>
              <button type="button" class="settings-link" onClick={() => web("pass")}>
                {t("What a Pass includes")}
              </button>
            </header>
            <PlansMissing />
            <div class="billing-plans">
              <For each={offered()}>
                {(plan) => <PlanCard plan={plan} recommended={plan.code === recommendedPlan(offered(), false)} />}
              </For>
            </div>
          </section>
        </Show>
      </>
    );
  }

  function CurrentPlan() {
    const trialDays = () => prices()?.trial?.days ?? 0;
    const name = () =>
      (team() ? selected()?.name : account()?.user?.displayName || account()?.user?.email) || t("Pengby account");
    return (
      <section class="billing-section billing-current" data-setting="Current plan">
        <header class="billing-identity">
          <span class="account-avatar" aria-hidden="true">{initials(name())}</span>
          <div>
            <h3><bdi>{name()}</bdi></h3>
            <Show when={account()?.user?.email}>{(email) => <p><bdi>{email()}</bdi></p>}</Show>
          </div>
          <Show when={summary()}>{(s) => <PlanBadge summary={s()} none={t("Free")} />}</Show>
          <Show when={(account()?.accounts?.length ?? 0) > 1}>
            <Select
              aria-label={t("Account")}
              value={account()?.selectedAccountId}
              disabled={busy()}
              options={(account()?.accounts ?? []).map((item) => ({ value: item.id, label: item.name }))}
              onChange={(id) =>
                void act(async () => {
                  await window.haarness.account({ action: "select", id });
                  await refresh();
                })
              }
            />
          </Show>
        </header>
        <Show when={billing().error}>
          {(problem) => (
            <p class="form-error" role="status">{problem()} {summary() ? t("Showing last known balances.") : ""}</p>
          )}
        </Show>
        <Show when={keyed()}>
          <p class="account-note">{t("Connected with PENGBY_API_KEY. Manage its permissions and expiration in Cloud. Unset the environment variable to disconnect.")}</p>
        </Show>
        <Show
          when={summary()}
          fallback={<Show when={!billing().error}><p class="muted">{t("Loading billing…")}</p></Show>}
        >
          {(s) => (
            <>
              <Show when={s().accountStatus !== "active"}>
                <p class="form-error" role="status">
                  {t("This account is {status}. Cloud requests are paused until billing is resolved.", { status: s().accountStatus })}
                </p>
              </Show>
              <Show when={s().outOfCredits}>
                <p class="form-error" role="status">{t("You're out of AI credits.")}</p>
              </Show>
              <Balances summary={s()} />
              <UsageWindows summary={s()} now={now()} />
              <Show when={s().periodEndsAt}>
                {(at) => (
                  <p class="account-note" data-testid="plan-renewal">
                    {s().cancelAtPeriodEnd
                      ? t("Your plan ends on {date}.", { date: billingDate(at()) })
                      : t("Your plan renews on {date}.", { date: billingDate(at()) })}
                  </p>
                )}
              </Show>
              <Show when={s().trialRefused}>
                <p class="account-note">{t("Your free trial didn't start: that card was already used for a trial.")}</p>
              </Show>
              <div class="account-actions">
                <Show when={hasSubscription(s()) && buyer()}>
                  <button
                    type="button"
                    class="primary"
                    disabled={checkout.busy() || busy()}
                    onClick={() => void checkout.open({ action: "billing-portal", ...forAccount(account()) })}
                  >
                    {t("Manage subscription")}
                    <Icon name="external" size="sm" />
                  </button>
                </Show>
                <Show when={s().trialAvailable && !hasSubscription(s()) && buyer()}>
                  <button
                    type="button"
                    class="primary"
                    data-testid="billing-trial"
                    disabled={checkout.busy() || busy()}
                    onClick={() => void checkout.open({ action: "checkout", kind: "trial", ...forAccount(account()) })}
                  >
                    {trialDays() ? t("Start {days}-day free trial", { days: trialDays() }) : t("Start free trial")}
                    <Icon name="external" size="sm" />
                  </button>
                </Show>
                <button type="button" onClick={() => web("usage")}>
                  {t("View usage")}
                  <Icon name="external" size="sm" />
                </button>
              </div>
              <Show when={s().trialAvailable && !hasSubscription(s()) && buyer()}>
                <p class="account-hint">{t("The trial needs a card but charges nothing, and never turns into a paid plan by itself.")}</p>
              </Show>
              <CheckoutNote checkout={checkout} />
              <Show when={!buyer() && !keyed()}>
                <p class="account-note" data-testid="billing-read-only">
                  {t("Only the team's owner or a billing member can change its plan and credits.")}
                </p>
              </Show>
            </>
          )}
        </Show>
      </section>
    );
  }

  function Plans() {
    const offered = createMemo(() => plansFor(prices()?.plans ?? [], team(), summary()?.plan));
    const yearly = () => offered().filter((plan) => plan.annualPriceUsd);
    const [chosen, setChosen] = createSignal<"month" | "year">();
    // A yearly subscriber reads the prices they pay.
    const interval = () => chosen() ?? (summary()?.billingInterval === "year" ? "year" : "month");
    /** What paying for the year saves, in months of the monthly price. */
    const monthsFree = (plan: Plan) => Math.round(12 - Number(plan.annualPriceUsd) / Number(plan.monthlyPriceUsd));
    return (
      <section class="billing-section" data-setting="Choose a plan">
        <header class="billing-heading">
          <div>
            <h3>{hasSubscription(summary()) ? t("Change plan") : t("Choose a plan")}</h3>
            <Show when={yearly()[0]}>
              {(plan) => (
                <p>
                  {t("Yearly billing is available for {plan}: {months} months free.", {
                    plan: plan().name,
                    months: monthsFree(plan()),
                  })}
                </p>
              )}
            </Show>
          </div>
          <Show when={yearly().length}>
            <Segmented
              label={t("Billing period")}
              value={interval()}
              options={[
                { value: "month", label: t("Monthly") },
                { value: "year", label: t("Yearly") },
              ]}
              onChange={setChosen}
            />
          </Show>
        </header>
        <PlansMissing />
        <Show when={offered().length ? summary() : undefined}>
          {(s) => (
            <>
              <div class="billing-plans">
                <For each={offered()}>
                  {(plan) => (
                    <PlanCard
                      plan={plan}
                      yearly={interval() === "year"}
                      recommended={!hasSubscription(s()) && plan.code === recommendedPlan(offered(), team())}
                      action={planAction(plan, s(), interval())}
                    />
                  )}
                </For>
              </div>
              <CheckoutNote checkout={checkout} place="plans" />
              <Show when={!hasSubscription(s()) && buyer()}><CheckoutConsent /></Show>
              <Show when={!team()}>
                <p class="billing-aside">
                  {t("Buying for two or more people? A team shares one plan and one pool of credits.")}{" "}
                  <button type="button" class="settings-link" onClick={() => web("pass")}>{t("See Team")}</button>
                </p>
              </Show>
            </>
          )}
        </Show>
      </section>
    );
  }

  /** A plan as it is sold. Without `action` it only says what it is. */
  function PlanCard(props: {
    plan: Plan;
    yearly?: boolean;
    recommended?: boolean;
    action?: "current" | "switch" | "buy";
  }) {
    const plan = () => props.plan;
    const range = () => plan().seats;
    // A team has one plan to choose, with nothing to recommend it over.
    const recommended = () => !!props.recommended && !range();
    const seatsId = createUniqueId();
    const seatsFor = () => `${account()?.selectedAccountId} ${plan().code}`;
    const inRange = (count: number) => Math.min(range()?.max ?? 1, Math.max(range()?.min ?? 1, count));
    const seats = () => inRange(wantedSeats()[seatsFor()] ?? 1);
    const setSeats = (count: number) => setWantedSeats((all) => ({ ...all, [seatsFor()]: count }));
    const yearly = () => !!props.yearly && !!plan().annualPriceUsd;
    const price = () => (yearly() ? Number(plan().annualPriceUsd) / 12 : Number(plan().monthlyPriceUsd));
    const terms = () => {
      if (yearly()) return t("{price} billed yearly", { price: usd(plan().annualPriceUsd!, language()) });
      const seated = range();
      return seated ? t("From {count} seats, billed monthly", { count: seated.min }) : t("Billed monthly");
    };
    const includes = () => [
      range()
        ? t("{credits} AI credits per seat, pooled", { credits: formatNumber(plan().monthlyAiCredits) })
        : t("{credits} AI credits", { credits: formatNumber(plan().monthlyAiCredits) }),
      plan().includedModelScope === "curated_pass"
        ? t("{count} coding models", { count: PASS_MODELS })
        : t("All models, frontier ones included"),
      range()
        ? t("{hours} h of Cloud compute per seat", { hours: formatNumber(plan().monthlyCloudUnits) })
        : t("{hours} h of Cloud compute", { hours: formatNumber(plan().monthlyCloudUnits) }),
    ];
    return (
      <article
        class="billing-plan"
        aria-label={plan().name}
        data-plan={plan().code}
        classList={{ recommended: recommended(), current: props.action === "current" }}
      >
        <header>
          <h4>{plan().name}</h4>
          <Show when={recommended()}><span class="billing-tag">{t("Recommended")}</span></Show>
        </header>
        <p class="billing-price">
          <strong>{usd(price(), language())}</strong>
          <span>{range() ? t("/ seat / month") : t("/ month")}</span>
        </p>
        <p class="billing-terms">{terms()}</p>
        <ul>
          <For each={includes()}>
            {(line) => <li><Icon name="check" size="sm" /><span>{line}</span></li>}
          </For>
        </ul>
        <Show when={props.action === "buy" && buyer() && range()}>
          {(seated) => (
            <div class="billing-seats">
              <label for={seatsId}>{t("Seats")}</label>
              <input
                id={seatsId}
                type="number"
                min={seated().min}
                max={seated().max}
                value={seats()}
                onInput={(event) => {
                  // The total follows a number that can be bought; one half typed waits.
                  const typed = Number(event.currentTarget.value);
                  if (Number.isInteger(typed) && typed === inRange(typed)) setSeats(typed);
                }}
                onChange={(event) => {
                  const next = inRange(Math.round(Number(event.currentTarget.value)) || 0);
                  setSeats(next);
                  event.currentTarget.value = String(next);
                }}
              />
              <output>{t("{price} / month", { price: usd(price() * seats(), language()) })}</output>
            </div>
          )}
        </Show>
        <Show when={props.action}>
          {(action) => (
            <button
              type="button"
              classList={{ primary: action() === "buy" && props.recommended }}
              disabled={action() === "current" || checkout.busy() || busy() || !buyer()}
              onClick={() =>
                void checkout.open(
                  action() === "switch"
                    ? { action: "billing-portal", ...forAccount(account()) }
                    : {
                        action: "checkout",
                        kind: "subscription",
                        planCode: plan().code,
                        interval: yearly() ? "year" : "month",
                        ...(range() ? { seats: seats() } : {}),
                        ...forAccount(account()),
                      },
                  "plans",
                )
              }
            >
              {action() === "current"
                ? t("Current plan")
                : action() === "switch"
                  ? t("Switch plan")
                  : t("Get {plan}", { plan: plan().name })}
            </button>
          )}
        </Show>
      </article>
    );
  }

  function Credits() {
    const [saving, setSaving] = createSignal(false);
    const [problem, setProblem] = createSignal("");
    const fee = () => prices()?.serviceFeePercent ?? prices()?.fundingFeePercent;
    async function setExtraUsage(box: HTMLInputElement) {
      const enabled = box.checked;
      const automatic = !!summary()?.autoTopup;
      // Read before the question: the answer is for the account it was asked about.
      const whose = forAccount(account());
      // The switch shows what Cloud says, so it moves once the change is in.
      box.checked = !enabled;
      if (
        enabled &&
        !(await confirm(
          "Turn on Extra usage?",
          "Purchased credits will pay, at published rates, for models outside your Pass and for requests after a usage window is full. Only credits you have already bought are spent, and you can turn this off at any time.",
          { submit: "Turn on Extra usage" },
        ))
      )
        return;
      if (
        !enabled &&
        automatic &&
        !(await confirm(
          "Turn off Extra usage?",
          "Automatic top-ups turn off too: the credits they buy are spent only while Extra usage is on.",
          { submit: "Turn off Extra usage" },
        ))
      )
        return;
      setSaving(true);
      setProblem("");
      try {
        await window.haarness.account({ action: "extra-usage", enabled, ...whose });
      } catch (cause) {
        if (alive && !cancelled(cause)) setProblem(errorLine(cause));
      } finally {
        if (alive) setSaving(false);
      }
    }
    return (
      <Show when={summary()}>
        {(s) => (
          <>
            <Row
              title="Extra usage"
              description={
                planName(s().plan)
                  ? "Let purchased credits pay for models outside your Pass and after a usage window is full."
                  : "Without a plan, purchased credits already pay for every Cloud model."
              }
              detail={
                <>
                  <Show when={problem()}><p class="form-error" role="alert">{problem()}</p></Show>
                  <Show when={waitsForOverage(s())}>
                    <p data-testid="extra-usage-waiting">{t("It is off, so your purchased credits are not being spent.")}</p>
                  </Show>
                </>
              }
            >
              <input
                type="checkbox"
                role="switch"
                aria-label={t("Extra usage")}
                checked={s().overageOptIn}
                disabled={saving() || busy() || !buyer()}
                onChange={(event) => void setExtraUsage(event.currentTarget)}
              />
            </Row>
            <Show when={prices()?.topups.length}>
              <section class="billing-section" data-setting="Add credits">
                <header class="billing-heading">
                  <div>
                    <h3>{t("Add credits")}</h3>
                    <p>
                      {t("They never expire.")}
                      <Show when={fee()}>
                        {(percent) => (
                          <>{" " + t("The total includes a {percent}% service fee, before tax.", { percent: formatNumber(Number(percent())) })}</>
                        )}
                      </Show>
                    </p>
                  </div>
                </header>
                <div class="billing-packs">
                  <For each={prices()?.topups}>{(pack) => <Pack pack={pack} />}</For>
                </div>
                <CheckoutNote checkout={checkout} place="credits" />
                <Show when={buyer()}><CheckoutConsent /></Show>
              </section>
            </Show>
          </>
        )}
      </Show>
    );
  }

  function Pack(props: { pack: CreditPack }) {
    return (
      <button
        type="button"
        data-topup={props.pack.code}
        disabled={checkout.busy() || busy() || !buyer()}
        onClick={() =>
          void checkout.open({ action: "checkout", kind: "topup", topupCode: props.pack.code, ...forAccount(account()) }, "credits")
        }
      >
        <strong>{usd(props.pack.faceUsd, language())}</strong>
        <span>{t("{credits} credits", { credits: formatNumber(props.pack.credits) })}</span>
        <small>{t("{price} total", { price: usd(props.pack.priceUsd, language()) })}</small>
      </button>
    );
  }

  function Privacy() {
    const [privacy, setPrivacy] = createSignal<PrivacySettings>();
    const [problem, setProblem] = createSignal("");
    const [saving, setSaving] = createSignal(false);
    const editable = () => canSetPrivacy(selected());
    const owner = () => account()?.selectedAccountId;
    async function load() {
      const whose = owner();
      setProblem("");
      try {
        const value = await window.haarness.account({ action: "privacy" });
        if (alive && whose === owner()) setPrivacy(value);
      } catch (cause) {
        if (alive && whose === owner() && !cancelled(cause)) setProblem(errorLine(cause));
      }
    }
    createEffect(
      on(owner, () => {
        setPrivacy(undefined);
        void load();
      }),
    );
    async function save(change: Partial<PrivacySettings>) {
      const [before, whose] = [privacy(), owner()];
      if (!before || saving()) return;
      setSaving(true);
      setProblem("");
      setPrivacy({ ...before, ...change });
      try {
        const value = await window.haarness.account({ action: "update-privacy", ...change, ...forAccount(account()) });
        if (alive && whose === owner()) setPrivacy(value);
        // The region decides which models Cloud lists.
        if (change.regionPolicy && app.state.connection) void app.catalogs(true).catch(() => {});
      } catch (cause) {
        if (alive && whose === owner()) {
          setPrivacy(before);
          if (!cancelled(cause)) setProblem(errorLine(cause));
        }
      } finally {
        if (alive) setSaving(false);
      }
    }
    return (
      <section class="billing-section billing-privacy">
        <header class="billing-heading">
          <div>
            <h3>{t("Cloud model privacy")}</h3>
            <p>{t("For requests paid with Pengby credits.")}</p>
          </div>
          <button type="button" class="settings-link" onClick={() => web("privacy")}>{t("How privacy works")}</button>
        </header>
        <Show when={problem()}>
          <p class="billing-missing form-error" role="alert">
            {problem()}
            <Show when={!privacy()}>
              <button type="button" onClick={() => void load()}>{t("Retry")}</button>
            </Show>
          </p>
        </Show>
        <Show when={privacy()}>
          {(current) => (
            <>
              <Show when={!editable()}>
                <p class="account-note" data-testid="privacy-read-only">
                  {t("Only an owner or admin of the team can change these settings.")}
                </p>
              </Show>
              <Row
                title="Available models"
                description="Standard excludes models served only from outside Europe and the United States. This setting does not decide where other requests are processed."
              >
                <Segmented
                  label={t("Available models")}
                  value={current().regionPolicy}
                  options={[
                    { value: "us_eu", label: t("Standard") },
                    { value: "global", label: t("Global") },
                  ]}
                  disabled={!editable() || saving() || busy()}
                  onChange={(regionPolicy) => void save({ regionPolicy })}
                />
              </Row>
              <Row title="Model training" description="Allow endpoints that train on requests">
                <input
                  type="checkbox"
                  role="switch"
                  aria-label={t("Allow endpoints that train on requests")}
                  checked={current().allowTraining}
                  disabled={!editable() || saving() || busy()}
                  onChange={(event) => void save({ allowTraining: event.currentTarget.checked })}
                />
              </Row>
            </>
          )}
        </Show>
      </section>
    );
  }
}
