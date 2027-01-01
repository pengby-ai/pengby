import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import { useApp } from "./state";
import { Button, dismissOnBackdrop, Icon } from "./ui";
import { cancelled as requestCancelled } from "./error-text";
import { Select } from "./Select";
import { Shimmer } from "./Shimmer";
import { language, t, errorLine } from "./i18n";
import { accountKnown, setAccountKnown, setSignedIn } from "./computers";
import { Balances, PlanBadge, UsageWindows, billingDate, initials, planLabel } from "./BillingSummary";
import { CheckoutConsent, CheckoutNote, createCheckout, loadPrices, prices } from "./checkout";
import { SignInWaiting, createSignIn } from "./SignIn";
import "./account.css";
import {
  canBuy,
  changesModels,
  credits,
  creditsShort,
  forAccount,
  hasSubscription,
  planName,
  spendableCredits,
  usd,
  waitsForOverage,
  type BillingState,
  type CloudSession,
} from "../billing";

type CloudWorkspace = {
  id: string;
  title: string;
  agentSnapshot?: { name: string };
  observedState: string;
};
type CloudRouter = { id: string; name: string; isDefault: boolean; credentialMode: string };
type CloudAgent = { id: string; name: string };

// English keys; t() runs where they render.
const workspaceStates: Record<string, string> = {
  created: "Preparing…",
  pending: "Preparing…",
  starting: "Starting…",
  running: "Running",
  stopping: "Stopping…",
  stopped: "Stopped",
  failed: "Failed",
  deleting: "Deleting…",
};

export function AccountMenu(props: {
  models?: boolean;
  connected?: () => void;
}) {
  const app = useApp();
  const [account, setAccount] = createSignal<CloudSession>({ loggedIn: false });
  // Until the first status answer, "signed out" is only the default.
  let statusKnown = false;
  const permits = (scope: string) => account().authKind !== "api_key" || account().scopes?.includes(scope);
  const [open, setOpen] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const signInFlow = createSignIn();
  const signingIn = signInFlow.active;
  const [error, setError] = createSignal("");
  const [workspaces, setWorkspaces] = createSignal<CloudWorkspace[]>([]);
  const [name, setName] = createSignal("");
  const [routers, setRouters] = createSignal<CloudRouter[]>([]);
  const [agents, setAgents] = createSignal<CloudAgent[]>([]);
  const [agentId, setAgentId] = createSignal("");
  const [configuration, setConfiguration] = createSignal("");
  const [instructions, setInstructions] = createSignal("");
  const [creating, setCreating] = createSignal(false);
  const [billing, setBilling] = createSignal<BillingState>({ loggedIn: false });
  const summary = () => billing().summary?.accountId === account().selectedAccountId ? billing().summary : undefined;
  /** The clock the usage windows count down by, kept while the dialog shows them. */
  const [now, setNow] = createSignal(Date.now());
  const checkout = createCheckout(summary);
  const selected = () => account().accounts?.find((item) => item.id === account().selectedAccountId);
  const buyer = () => account().authKind !== "api_key" && canBuy(selected());
  /** The plan a person starts with, where Cloud sells it: a team buys by the seat, in Settings. */
  const pass = () =>
    buyer() && selected()?.kind !== "organization" ? prices()?.plans.find((plan) => plan.code === "pass") : undefined;
  /** Whether this person can start the free trial from here. */
  const trial = () => !!summary()?.trialAvailable && !hasSubscription(summary()) && buyer();
  const displayName = () =>
    account().user?.displayName || account().user?.email || t("Pengby account");
  let dialog: HTMLDialogElement | undefined;
  let alive = true;
  async function refresh() {
    const result = await window.haarness.account({ action: "status" });
    if (!alive) return;
    setAccount(result);
    setSignedIn(!!result.loggedIn);
    setAccountKnown(true);
    statusKnown = true;
    if (result.loggedIn && open() && (result.authKind !== "api_key" || result.scopes?.includes("models:read"))) {
      try {
        const catalog = await window.haarness.account({ action: "routers" });
        if (!alive) return;
        setRouters(catalog.items ?? []);
      } catch (cause) {
        if (!alive) return;
        setRouters([]); if (!requestCancelled(cause)) setError(errorLine(cause));
      }
    } else setRouters([]);
    if (result.loggedIn && open() && (result.authKind !== "api_key" || result.scopes?.includes("workspaces:read"))) {
      const [spaces, templates] = await Promise.allSettled([
        window.haarness.account({ action: "workspaces" }),
        window.haarness.account({ action: "agents" }),
      ]);
      if (!alive) return;
      if (spaces.status === "fulfilled")
        setWorkspaces(spaces.value.items ?? []);
      else if (!requestCancelled(spaces.reason)) setError(errorLine(spaces.reason));
      if (templates.status === "fulfilled")
        setAgents(templates.value.items ?? []);

    } else {
      setWorkspaces([]);
      if (!result.loggedIn) setBilling({ loggedIn: false });
    }
  }
  async function act(fn: () => Promise<unknown>) {
    setBusy(true);
    setError("");
    try {
      await fn();
    } catch (e) {
      if (alive && !requestCancelled(e)) setError(errorLine(e));
    } finally {
      if (alive) setBusy(false);
    }
  }
  function show() {
    setNow(Date.now());
    setOpen(true);
    queueMicrotask(() => dialog?.showModal());
    void act(refresh);
    void loadPrices();
  }
  function close() {
    if (signingIn()) signInFlow.cancel();
    dialog?.close();
    setOpen(false);
  }
  /** Settings → Plan & billing, in place of this dialog and of the one it
   * was opened from; `target` is the part of it to land on. */
  function openPlans(target?: string) {
    close();
    props.connected?.();
    void app.openSettings("billing", target);
  }
  const signIn = () =>
    act(() =>
      signInFlow.start(async () => {
        await refresh();
        if (app.state.connection) await app.catalogs(true);
        if (props.models) {
          close();
          props.connected?.();
        }
      }),
    );
  const web = (page: string, id?: string) =>
    act(() => window.haarness.account({ action: "web", page, ...(id ? { id } : {}) }));
  onMount(() => {
    // Only the sidebar's instance answers app-wide requests to show the account.
    if (!props.models) {
      const request = () => show();
      window.addEventListener("haarness:account", request);
      onCleanup(() => window.removeEventListener("haarness:account", request));
    }
    void refresh().catch(() => {});
    void window.haarness.account({ action: "billing-state" }).then(value => { if (alive) setBilling(value); });
    const timer = setInterval(() => {
      if (open()) setNow(Date.now());
      if (open() && !busy()) void refresh().catch(() => {});
    }, 5000);
    onCleanup(() => clearInterval(timer));
  });
  const off = window.haarness.onEvent((event) => {
    if (event.kind !== "menu") return;
    const data = event.data as { action?: string; state?: BillingState };
    if (data.action === "account-billing" && data.state) {
      // A plan bought, changed or ended in the browser changes what the model
      // picker lists: it is read again now, once, by the sidebar's instance.
      const stale = !props.models && changesModels(billing(), data.state);
      setBilling(data.state);
      if (stale && app.state.connection) void app.catalogs(true).catch(() => {});
    }
    if (data.action === "account-changed") {
      void refresh().catch(() => {});
      if (app.state.connection) void app.catalogs(true).catch(() => {});
    }
  });
  onCleanup(() => {
    alive = false;
    off();
  });
  const navSummary = () => {
    const s = summary();
    if (!s) return undefined;
    if (billing().error) return t("Billing unavailable");
    // Credits that can pay: purchased ones while they pay (no plan, or Extra usage on), never while on hold.
    const total = creditsShort(spendableCredits(s));
    return t("{plan} · {credits} credits", { plan: planLabel(s) ?? t("No plan"), credits: total });
  };
  return (
    <>
      <button
        class={props.models ? "account-connect" : "nav-row"}
        aria-label={props.models ? t("Use Pengby Cloud") : account().loggedIn ? account().user?.displayName || t("Pengby account") : t("Sign in to Pengby")}
        onClick={() => {
          show();
          // The card already said what Cloud gives; signed out, it goes
          // straight to the browser rather than to a second pitch. A click
          // before the first status answer waits for it, so a signed-in
          // account never starts another sign-in.
          if (props.models)
            void (statusKnown ? Promise.resolve() : refresh()).then(
              () => {
                if (!account().loggedIn && !signingIn()) void signIn();
              },
              () => {},
            );
        }}
      >
        <Show
          when={props.models}
          fallback={
            <>
              <Icon name="cloud" size="md" />
              <span class="account-nav-label">
                <span class="account-nav-name">
                  {account().loggedIn
                    ? account().user?.displayName || t("Pengby account")
                    : t("Sign in to Pengby")}
                </span>
                <Show when={navSummary()}>{text => <small>{text()}</small>}</Show>
              </span>
            </>
          }
        >
          <span class="account-connect-icon" aria-hidden="true">
            <Icon name="cloud" size="lg" />
          </span>
          <span class="account-connect-text">
            <strong>{t("Use Pengby Cloud")}</strong>
            {/* Free credits are named for the official Cloud only: another Cloud service may give new
                accounts none. Said once the account status is in, so the line never changes under the reader. */}
            <Show when={accountKnown()}>
              <small>
                {account().officialCloud
                  ? t("Top models with one Pengby account. New accounts come with free credits.")
                  : t("Top models with one Pengby account. No API keys to manage.")}
              </small>
            </Show>
          </span>
          <Icon name="chevron" size="sm" />
        </Show>
      </button>
      <Show when={open()}>
        <dialog
          ref={dialog}
          class="dialog account-dialog"
          aria-label={t("Pengby account")}
          {...dismissOnBackdrop(close)}
          onCancel={(event) => {
            event.preventDefault();
            close();
          }}
        >
          <header class="account-header">
            <Show
              when={account().loggedIn}
              fallback={
                <span class="account-avatar account-avatar-brand" aria-hidden="true">
                  <Icon name="cloud" size="lg" />
                </span>
              }
            >
              <span class="account-avatar" aria-hidden="true">{initials(displayName())}</span>
            </Show>
            <div class="account-identity">
              <h2>{account().loggedIn ? displayName() : t("Pengby account")}</h2>
              <p class="muted">
                {account().loggedIn
                  ? account().user?.email
                  : t("One account for Cloud models, workspaces and billing.")}
              </p>
            </div>
            <Button icon="close" label={t("Close dialog")} onClick={close} />
          </header>
          <div class="account-body">
            <Show when={error()}>
              <p class="form-error" role="alert">
                {error()}
              </p>
            </Show>
            <Show
              when={account().loggedIn}
              fallback={
                <div class="account-signin">
                  <Show
                    when={signingIn()}
                    fallback={
                      <>
                        <ul class="account-perks">
                          <li>
                            <Icon name="reasoning" size="md" />
                            <span>{t("Use Cloud models without managing provider keys.")}</span>
                          </li>
                          <li>
                            <Icon name="cloud" size="md" />
                            <span>{t("Run Cloud workspaces that keep working when your computer sleeps.")}</span>
                          </li>
                          <li>
                            <Icon name="billing" size="md" />
                            <span>{t("Share one plan and credit balance across Desktop, the CLI and the web.")}</span>
                          </li>
                        </ul>
                        <button class="primary account-signin-button" onClick={() => void signIn()}>
                          {t("Sign in to Pengby")}
                        </button>
                        <p class="account-hint">
                          {t("Opens your browser. You’ll come back here when you’re done.")}
                        </p>
                        <button class="account-signin-plans" onClick={() => openPlans()}>
                          {t("See plans")}
                        </button>
                      </>
                    }
                  >
                    <SignInWaiting flow={signInFlow} />
                  </Show>
                </div>
              }
            >
              <Show when={(account().accounts?.length ?? 0) > 1}>
                <div class="account-row">
                  <div>
                    <strong>{t("Account")}</strong>
                    <p class="muted">{t("Billing, workspaces and members belong to the selected account.")}</p>
                  </div>
                  <Select
                    aria-label={t("Account")}
                    value={account().selectedAccountId}
                    disabled={busy()}
                    options={(account().accounts ?? []).map((a) => ({ value: a.id, label: a.name }))}
                    onChange={(id) =>
                      void act(async () => {
                        await window.haarness.account({ action: "select", id });
                        await refresh();
                        if (app.state.connection) await app.catalogs(true);
                      })
                    }
                  />
                </div>
              </Show>
              <Show when={account().authKind === "api_key"}><p class="account-note">{t("Connected with PENGBY_API_KEY. Manage its permissions and expiration in Cloud. Unset the environment variable to disconnect.")}</p></Show>
              <Show when={permits("billing:read")} fallback={<p class="account-note">{t("This API key does not include billing access.")}</p>}>
              <section class="account-section account-billing" aria-label={t("Plan and credits")}>
                <div class="account-heading">
                  <h3>{t("Plan and credits")}</h3>
                  <Show when={summary()}>
                    {s => <PlanBadge summary={s()} none={t("No plan")} />}
                  </Show>
                </div>
                <Show when={billing().error}><p class="form-error" role="status">{billing().error} {summary() ? t("Showing last known balances.") : ""}</p></Show>
                <Show when={summary()} fallback={<Show when={!billing().error}><p class="muted">{t("Loading billing…")}</p></Show>}>{s => <>
                  {/* A subscription waiting for its payment is managed below, never bought beside. */}
                  <Show when={!planName(s().plan) && !hasSubscription(s())}>
                    <div class="account-upsell">
                      <p>{t("Choose a plan for monthly AI credits and Cloud compute, or add credits that never expire.")}</p>
                      <div class="account-upsell-actions">
                        <Show when={pass()}>
                          {plan => (
                            <button
                              class="primary"
                              data-testid="get-pass"
                              disabled={checkout.busy() || busy()}
                              onClick={() => void checkout.open({ action: "checkout", kind: "subscription", planCode: plan().code, interval: "month", ...forAccount(account()) })}
                            >
                              {t("Get Pengby Pass — {price}/mo", { price: usd(plan().monthlyPriceUsd, language()) })}
                              <Icon name="external" size="sm" />
                            </button>
                          )}
                        </Show>
                        <Show when={trial()}>
                          <button
                            classList={{ primary: !pass() }}
                            data-testid="start-trial"
                            disabled={checkout.busy() || busy()}
                            onClick={() => void checkout.open({ action: "checkout", kind: "trial", ...forAccount(account()) })}
                          >
                            {t("Start free trial")}
                            <Icon name="external" size="sm" />
                          </button>
                        </Show>
                        <button classList={{ primary: !pass() && !trial() }} onClick={() => openPlans("Choose a plan")}>
                          {t("Compare all plans")}
                        </button>
                      </div>
                      <Show when={trial()}>
                        <p class="account-hint">{t("The trial needs a card but charges nothing, and never turns into a paid plan by itself.")}</p>
                      </Show>
                      <Show when={pass()}><CheckoutConsent /></Show>
                    </div>
                  </Show>
                  <Show when={s().outOfCredits}>
                    <p class="form-error" role="status" data-testid="out-of-credits">{t("You're out of AI credits.")}</p>
                  </Show>
                  <Show when={s().accountStatus !== "active"}>
                    <p class="form-error" role="status">{t("This account is {status}. Cloud requests are paused until billing is resolved.", { status: s().accountStatus })}</p>
                  </Show>
                  <Balances summary={s()} />
                  <UsageWindows summary={s()} now={now()} />
                  <Show when={/[1-9]/.test(s().heldCredits)}>
                    <p class="account-note">{t("{credits} credits are held by requests in progress.", { credits: credits(s().heldCredits) })}</p>
                  </Show>
                  <Show when={waitsForOverage(s())}>
                    <p class="account-note" data-testid="overage-off">{t("Extra usage is off, so purchased credits are not spent. Turn it on in Billing.")}</p>
                  </Show>
                  <Show when={!s().outOfCredits && (s().daysLeft ?? 30) < 30}>
                    <p class="account-note" data-testid="days-left">
                      {s().daysLeft === 0
                        ? t("Less than a day left at this pace")
                        : s().daysLeft === 1
                          ? t("About 1 day left at this pace")
                          : t("About {days} days left at this pace", { days: s().daysLeft ?? 0 })}
                    </p>
                  </Show>
                  <Show when={s().trialRefused}>
                    <p class="account-note">{t("Your free trial didn't start: that card was already used for a trial.")}</p>
                  </Show>
                  <Show when={s().autoTopupFailure}>
                    {reason => <p class="form-error" role="status">{t("The last automatic top-up failed, so they are off: {reason}", { reason: reason() })}</p>}
                  </Show>
                  <Show when={s().periodEndsAt}>
                    {at => (
                      <p class="account-note">
                        {s().cancelAtPeriodEnd
                          ? t("Your plan ends on {date}.", { date: billingDate(at()) })
                          : t("Your plan renews on {date}.", { date: billingDate(at()) })}
                        <Show when={s().overageOptIn}>{" " + t("Extra usage is on: purchased credits cover usage beyond your allowance.")}</Show>
                      </p>
                    )}
                  </Show>
                </>}</Show>
                <CheckoutNote checkout={checkout} />
                <div class="account-actions">
                  <Show when={hasSubscription(summary()) && buyer()}>
                    <button
                      class="primary"
                      disabled={checkout.busy() || busy()}
                      onClick={() => void checkout.open({ action: "billing-portal", ...forAccount(account()) })}
                    >
                      {t("Manage subscription")}
                      <Icon name="external" size="sm" />
                    </button>
                  </Show>
                  <button onClick={() => (buyer() ? openPlans("Add credits") : void web("topup"))}>{t("Add credits")}</button>
                  <button onClick={() => openPlans()}>{t("Plan & billing")}</button>
                  <button onClick={() => void web("usage")}>
                    {t("View usage")}
                    <Icon name="external" size="sm" />
                  </button>
                </div>
              </section>
              </Show>
              <Show when={routers().length > 1}>
                <section class="account-section">
                  <div class="account-row">
                    <div>
                      <strong>{t("Model router")}</strong>
                      <p class="muted">{t("Pengby Cloud model requests from this computer go through this router.")}</p>
                    </div>
                    <Select
                      aria-label={t("Cloud router")}
                      value={account().selectedRouterId ?? routers().find(r => r.isDefault)?.id}
                      disabled={busy()}
                      options={routers().map(router => ({
                        value: router.id,
                        label: router.name,
                        group: router.credentialMode === "byok" ? t("Your provider keys · no Cloud credits") : t("Cloud credits"),
                      }))}
                      onChange={id => void act(async () => {
                        await window.haarness.account({ action: "select-router", id });
                        await refresh();
                        if (app.state.connection) await app.catalogs(true);
                      })}
                    />
                  </div>
                </section>
              </Show>
              <Show when={permits("workspaces:read")} fallback={<p class="account-note">{t("This API key does not include Cloud workspace access.")}</p>}>
              <section class="account-section">
                <div class="account-heading">
                  <h3>{t("Cloud workspaces")}</h3>
                  <Show when={!creating()}>
                    <button
                      disabled={busy() || !permits("workspaces:write")}
                      onClick={() => setCreating(true)}
                    >
                      <Icon name="plus" size="sm" />
                      {t("New workspace")}
                    </button>
                  </Show>
                </div>
                <Show when={creating()}>
                  <form
                    class="account-create"
                    onSubmit={(event) => {
                      event.preventDefault();
                      void act(async () => {
                        await window.haarness.account({
                          action: "create-workspace",
                          name: name(),
                          id: agentId() || undefined,
                          configuration: { ...(configuration().trim() ? JSON.parse(configuration()) : {}), ...(instructions().trim() ? { instructions: instructions() } : {}) },
                        });
                        setCreating(false);
                        setName("");
                        setAgentId("");
                        setConfiguration("");
                        setInstructions("");
                        await refresh();
                      });
                    }}
                  >
                    <label class="field">
                      <span>{t("Title")}</span>
                      <input
                        aria-label={t("Workspace title")}
                        placeholder={t("What will this workspace work on?")}
                        required
                        value={name()}
                        onInput={(event) => setName(event.currentTarget.value)}
                      />
                    </label>
                    <div class="field">
                      <span>{t("Cloud agent")} <em>{t("Optional")}</em></span>
                      <Select
                        aria-label={t("Use Cloud agent (optional)")}
                        value={agentId()}
                        options={[
                          { value: "", label: t("No template") },
                          ...agents().map((agent) => ({ value: agent.id, label: agent.name })),
                        ]}
                        onChange={setAgentId}
                      />
                    </div>
                    <label class="field">
                      <span>{t("Instructions")} <em>{t("Optional")}</em></span>
                      <textarea
                        aria-label={t("Workspace instructions")}
                        rows={3}
                        value={instructions()}
                        onInput={e => setInstructions(e.currentTarget.value)}
                        placeholder={t("For example: run the test suite and summarise any failures.")}
                      />
                    </label>
                    <details class="account-advanced">
                      <summary>
                        <Icon name="chevron" size="xs" />
                        {t("Advanced workspace configuration")}
                      </summary>
                      <p class="muted">{t("Optional JSON settings for model, reasoningEffort, mcp, agents, skills and permissions. Supplied fields override the template. Manage secrets in Cloud workspace settings.")}</p>
                      <textarea aria-label={t("Workspace configuration JSON")} rows={6} value={configuration()} onInput={e => setConfiguration(e.currentTarget.value)} placeholder={'{"mcp":{},"agents":{},"skills":{}}'} />
                    </details>
                    <p class="account-hint">
                      {t("Starts an independent Cloud machine with its own files. It runs on your plan's compute hours and disk.")}
                    </p>
                    <div class="account-create-footer">
                      <button type="button" class="account-link" onClick={() => void web("agents")}>
                        {t("Manage agent templates")}
                        <Icon name="external" size="sm" />
                      </button>
                      <button type="button" onClick={() => setCreating(false)}>
                        {t("Cancel")}
                      </button>
                      <button class="primary" disabled={busy()}>
                        {t("Start workspace")}
                      </button>
                    </div>
                  </form>
                </Show>
                <Show
                  when={workspaces().length}
                  fallback={
                    <Show when={!creating()}>
                      <p class="account-empty">
                        {t("No Cloud workspaces yet. A workspace runs Pengby on a Cloud machine with its own files, and keeps working while you are away.")}
                      </p>
                    </Show>
                  }
                >
                  <ul class="account-workspaces">
                    <For each={workspaces()}>
                      {(w) => (
                        <li class="account-workspace" data-state={w.observedState}>
                          <span class="account-workspace-dot" aria-hidden="true" />
                          <div class="account-workspace-text">
                            <strong>{w.title}</strong>
                            <Shimmer
                              class="account-workspace-state"
                              active={/…$/.test(workspaceStates[w.observedState] ?? "")}
                            >
                              {t(workspaceStates[w.observedState] ?? w.observedState)}
                              <Show when={w.agentSnapshot?.name}>{(name) => " · " + name()}</Show>
                            </Shimmer>
                          </div>
                          <div class="account-workspace-actions">
                            <Show when={w.observedState === "running"}>
                              <button
                                disabled={busy() || !permits("workspaces:write")}
                                onClick={() =>
                                  void act(async () => {
                                    await window.haarness.account({ action: "workspace-stop", id: w.id });
                                    await refresh();
                                  })
                                }
                              >
                                {t("Stop")}
                              </button>
                              <button
                                class="primary"
                                disabled={busy() || !permits("workspaces:agent")}
                                onClick={() =>
                                  void act(async () => {
                                    const connected = await app.connect({ cloudWorkspace: w.id });
                                    if (connected) close();
                                  })
                                }
                              >
                                {t("Open")}
                              </button>
                            </Show>
                            <Show when={w.observedState === "stopped"}>
                              <button
                                disabled={busy() || !permits("workspaces:write")}
                                onClick={() =>
                                  void act(async () => {
                                    await window.haarness.account({ action: "workspace-start", id: w.id });
                                    await refresh();
                                  })
                                }
                              >
                                <Icon name="start" size="sm" />
                                {t("Start")}
                              </button>
                            </Show>
                            <Button
                              icon="settings"
                              label={t("Cloud workspace settings")}
                              onClick={() => void web("workspace-settings", w.id)}
                            />
                          </div>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              </section>
              </Show>
            </Show>
          </div>
          <Show when={account().loggedIn}>
            <footer class="account-footer">
              <Show when={account().authKind !== "api_key"}>
                <button
                  class="account-signout"
                  disabled={busy()}
                  onClick={() =>
                    void act(async () => {
                      await window.haarness.account({ action: "logout" });
                      await refresh();
                      if (app.state.connection) await app.catalogs(true);
                    })
                  }
                >
                  <Icon name="sign-out" size="sm" />
                  {t("Sign out")}
                </button>
              </Show>
              <button class="primary" onClick={close}>
                {t("Done")}
              </button>
            </footer>
          </Show>
        </dialog>
      </Show>
    </>
  );
}
