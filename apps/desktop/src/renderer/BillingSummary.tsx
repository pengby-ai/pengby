import { For, Show } from "solid-js";
import { language, t } from "./i18n";
import {
  credits,
  planName,
  purchasedLabel,
  shortDuration,
  windowRows,
  type BillingState,
  type WindowRow,
} from "../billing";
import "./account.css";

/** What an account's billing says, as the account dialog and Settings both show it. */
export type Summary = NonNullable<BillingState["summary"]>;

// English keys; t() runs where they render.
const subscriptionStates: Record<string, string> = {
  active: "Active",
  trialing: "Trial",
  past_due: "Payment due",
  unpaid: "Payment due",
  canceled: "Canceled",
  incomplete: "Incomplete",
  paused: "Paused",
};
const subscriptionState = (state: string | null | undefined) => (state ? t(subscriptionStates[state] ?? state) : "");

/** What a person or a team is drawn as: the first letters of its name. */
export const initials = (name: string) =>
  name
    .split(/[\s@._-]+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]!.toUpperCase())
    .join("") || "H";

export const billingDate = (value: string) =>
  new Intl.DateTimeFormat(language(), { month: "short", day: "numeric", year: "numeric" }).format(new Date(value));

/** The trial is not a plan name; it reads as "Free trial" in the reader's language. */
export const planLabel = (s: Summary) => (s.trial ? t("Free trial") : planName(s.plan));

/** The plan's name with what there is to know of its subscription. `none`: what an account without a plan reads. */
export function PlanBadge(props: { summary: Summary; none: string }) {
  const s = () => props.summary;
  return (
    <span class="account-plan" data-plan={planName(s().plan) ? "paid" : "none"}>
      {planLabel(s()) ?? props.none}
      <Show when={s().billingInterval === "year"}>{" · " + t("Yearly")}</Show>
      <Show when={planName(s().plan) && s().subscriptionStatus && s().subscriptionStatus !== "active"}>
        {" · " + subscriptionState(s().subscriptionStatus)}
      </Show>
    </span>
  );
}

const hours = (value: string) => Number(value).toLocaleString(language(), { maximumFractionDigits: 1 });

/** What is left: included credits, purchased ones and compute. */
export function Balances(props: { summary: Summary }) {
  const s = () => props.summary;
  return (
    <dl class="account-balances">
      <div>
        <dt>{t("Included credits")}</dt>
        <dd data-testid="included-credits">{credits(s().includedCredits)}</dd>
        <span>
          <Show when={s().resetsAt} fallback={t("From your plan")}>
            {(at) => (
              // In a fragment, so that a later date or another language is followed.
              <>
                {s().trial || s().cancelAtPeriodEnd
                  ? t("Ends {date}", { date: billingDate(at()) })
                  : t("Resets {date}", { date: billingDate(at()) })}
              </>
            )}
          </Show>
        </span>
      </div>
      <div>
        <dt>{t(purchasedLabel(s()))}</dt>
        <dd data-testid="purchased-credits">{credits(s().purchasedCredits)}</dd>
        <span>{s().purchasedFrozen ? t("On hold") : t("Never expire")}</span>
      </div>
      <div>
        <dt>{t("Cloud compute")}</dt>
        <dd>{t("{hours} h", { hours: hours(s().cloudUnits) })}</dd>
        <span>{t("Left this period")}</span>
      </div>
    </dl>
  );
}

const windowReset = ({ reset, ends }: WindowRow) => {
  if (reset.kind === "next") return t("Starts with your next request");
  if (reset.kind === "in") {
    const time = shortDuration(reset.minutes, language());
    return ends ? t("Ends in {time}", { time }) : t("Resets in {time}", { time });
  }
  return ends ? t("Ends {date}", { date: billingDate(reset.at) }) : t("Resets {date}", { date: billingDate(reset.at) });
};

/** How much of each window the plan's credits are paced by is left, as of `now`; nothing without a plan. */
export function UsageWindows(props: { summary: Summary; now: number }) {
  const rows = () => windowRows(props.summary, props.now);
  return (
    <Show when={rows().length}>
      <ul class="account-windows" data-testid="usage-windows">
        <For each={rows()}>
          {(row) => (
            <li data-window={row.id}>
              <span class="account-window-name">{t(row.name)}</span>
              <strong>{t("{percent}% left", { percent: row.leftPercent })}</strong>
              <span
                class="account-window-meter"
                role="meter"
                aria-label={t(row.name)}
                aria-valuemin="0"
                aria-valuemax="100"
                aria-valuenow={row.leftPercent}
                aria-valuetext={t("{percent}% left", { percent: row.leftPercent })}
                data-tone={row.leftPercent === 0 ? "out" : row.leftPercent <= 10 ? "low" : undefined}
              >
                <span style={{ width: row.leftPercent + "%" }} />
              </span>
              <span class="account-window-reset">{windowReset(row)}</span>
            </li>
          )}
        </For>
      </ul>
    </Show>
  );
}
