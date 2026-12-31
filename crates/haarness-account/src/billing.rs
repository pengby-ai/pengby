//! Account-owned billing snapshots for native clients. Credentials stay here;
//! renderers receive only balances. WebSocket events invalidate HTTP snapshots.
use crate::{Client, Error, Result};
use chrono::{DateTime, Utc};
use futures::{SinkExt, StreamExt};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tokio::{sync::watch, task::JoinHandle};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub logged_in: bool,
    pub summary: Option<Summary>,
    /// A retained snapshot is stale whenever an error is present.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub account_id: String,
    pub account_name: String,
    pub plan: String,
    pub subscription_status: Option<String>,
    pub account_status: String,
    /// Included AI credits left, counting what requests in flight hold: each holds its worst case and settles
    /// to far less, so the balance does not dip for the length of a reply.
    pub included_credits: String,
    /// Purchased credits left, counted as [`Summary::included_credits`] is. A new account's free starter credits
    /// are part of them ([`Summary::purchased_is_starter`]).
    pub purchased_credits: String,
    /// Credits requests in flight hold; part of the balances above.
    pub held_credits: String,
    pub cloud_units: String,
    pub cloud_units_held: String,
    pub resets_at: Option<String>,
    pub period_ends_at: Option<String>,
    pub cancel_at_period_end: bool,
    /// Extra usage is on: purchased credits pay once the included ones, or a window of them, are used up.
    pub overage_opt_in: bool,
    pub billing_url: String,
    pub usage_url: String,
    /// Seats on a per-seat (Team) plan; absent for a one-person plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seats: Option<i32>,
    /// `month` or `year` for a subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_interval: Option<String>,
    /// The current allowance comes from the one-time trial.
    #[serde(default)]
    pub trial: bool,
    /// The account can still start the one-time trial.
    #[serde(default)]
    pub trial_available: bool,
    /// A trial checkout saved a card that had already been used for a trial, so no trial started.
    #[serde(default)]
    pub trial_refused: bool,
    /// Purchased credits are on hold (a payment dispute) and pay for nothing until it is resolved.
    #[serde(default)]
    pub purchased_frozen: bool,
    /// Purchased credits pay for model requests now: Extra usage is on, or the account has no plan or trial (with no
    /// allowance to keep within, its credits are what pays). Never while they are on hold.
    #[serde(default)]
    pub purchased_pays: bool,
    /// The purchased balance is the free starter credits a new account gets, with nothing bought yet: it is
    /// named for what it is.
    #[serde(default)]
    pub purchased_is_starter: bool,
    #[serde(default)]
    pub auto_topup: bool,
    /// Why the last automatic top-up failed (they are then off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_topup_failure: Option<String>,
    /// Whole days the credits that can pay last at the last seven days' pace; absent without recent spend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_left: Option<u64>,
    /// The account has a plan or has held credits (purchased or starter ones), yet no AI credit can pay: nothing
    /// included is left and purchased credits cannot pay (none left, waiting for Extra usage on a plan, or on hold).
    #[serde(default)]
    pub out_of_credits: bool,
    /// How much of the included AI credits is used, by window. Absent without a plan or trial, and from a Cloud
    /// that does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_windows: Option<UsageWindows>,
}

/// The windows a plan's included AI credits are paced by. Purchased credits never count.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindows {
    /// Five hours from the first request on included credits. Absent on a plan without window caps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolling: Option<UsageWindow>,
    /// The week. Absent on a plan without window caps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekly: Option<UsageWindow>,
    /// The allowance period, whose limit is every credit it came with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly: Option<UsageWindow>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    /// Spent so far plus what requests in flight hold, in nanos, as Cloud counts it.
    pub used_nanos: String,
    pub limit_nanos: String,
    /// When the window starts over (RFC 3339).
    pub resets_at: String,
    /// What is left, 0 to 100. What requests in flight hold counts as left, as in [`Summary::included_credits`].
    pub left_percent: u8,
}

/// When a [`UsageWindow`] starts over, as its reader needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowReset {
    /// The five hours have not begun: the next request starts them.
    NextRequest,
    /// Under a day away: hours and minutes ("3h 12m", "45m"), rounded up so that nobody comes back early.
    In(String),
    /// The day ("Jan 4"), or Cloud's own text when it is no date.
    On(String),
}

/// One window of [`UsageWindows`], ready to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRow {
    /// Its English name, also its key in the interface dictionaries.
    pub name: &'static str,
    pub left_percent: u8,
    pub reset: WindowReset,
    /// It stops there instead of starting over: a trial's allowance, or one on a plan set to end.
    pub ends: bool,
}

impl UsageWindow {
    /// The wallet's `window`, of whose use `held` nanos are requests in flight. `None` when it lacks a limit or a
    /// reset, which would read as used up.
    fn parse(window: &Value, held: u128) -> Option<Self> {
        let limit = window["limit"]["nanos"].as_str()?.parse::<u128>().ok()?;
        let resets_at = window["resetsAt"].as_str()?.to_owned();
        let taken = nanos(window, "used");
        let used = taken.saturating_sub(held);
        // Rounded so that only a full window reads 0%.
        let left_percent = if used >= limit {
            0
        } else {
            100 - u8::try_from(used.saturating_mul(100) / limit).unwrap_or(100)
        };
        Some(Self {
            used_nanos: taken.to_string(),
            limit_nanos: limit.to_string(),
            resets_at,
            left_percent,
        })
    }

    /// Nothing is used or held.
    fn untouched(&self) -> bool {
        self.used_nanos.bytes().all(|digit| digit == b'0')
    }

    fn reset(&self, now: DateTime<Utc>) -> WindowReset {
        let Ok(at) = DateTime::parse_from_rfc3339(&self.resets_at) else {
            return WindowReset::On(self.resets_at.clone());
        };
        let away = at.signed_duration_since(now);
        if away >= chrono::Duration::days(1) {
            return WindowReset::On(at.format("%b %-d").to_string());
        }
        let minutes = (away.num_seconds().max(1) + 59) / 60;
        WindowReset::In(match (minutes / 60, minutes % 60) {
            (0, minutes) => format!("{minutes}m"),
            (hours, 0) => format!("{hours}h"),
            (hours, minutes) => format!("{hours}h {minutes}m"),
        })
    }
}

impl UsageWindows {
    /// The wallet's `usageWindows`. What requests in flight hold of the included credits is part of every window's
    /// use; it settles to far less, so it counts as left and the windows do not dip for the length of a reply.
    fn parse(wallet: &Value) -> Option<Self> {
        let windows = wallet.get("usageWindows")?;
        let held = wallet["buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|bucket| bucket["kind"] == "included_ai")
            .filter_map(|bucket| bucket["reserved"].as_str()?.parse::<u128>().ok())
            .sum();
        let window = |key: &str| UsageWindow::parse(&windows[key], held);
        let windows = Self {
            rolling: window("rolling"),
            weekly: window("weekly"),
            monthly: window("monthly"),
        };
        (windows != Self::default()).then_some(windows)
    }
}

impl WindowRow {
    /// "80% left · resets in 3h 12m".
    #[must_use]
    pub fn text(&self) -> String {
        let verb = if self.ends { "ends" } else { "resets" };
        let reset = match &self.reset {
            WindowReset::NextRequest => "starts with your next request".to_owned(),
            WindowReset::In(time) => format!("{verb} in {time}"),
            WindowReset::On(day) => format!("{verb} {day}"),
        };
        format!("{}% left · {reset}", self.left_percent)
    }
}

/// The plan code the trial's allowance carries.
pub const TRIAL_PLAN: &str = "trial";

/// The name a plan goes by, from the code Cloud gives it (`pass_plus` is "Pass Plus"). `None` for an account
/// without one. A plan newer than this client reads as its code's words.
#[must_use]
pub fn plan_display_name(plan: &str) -> Option<String> {
    let code = plan.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    Some(match code.as_str() {
        "" | "no_plan" | "noplan" | "none" | "free" => return None,
        TRIAL_PLAN => "Free trial".to_owned(),
        // Seats at the Pass's price, and the older plan with seats.
        "pass_team" | "team" => "Team".to_owned(),
        code => code
            .split('_')
            .filter(|word| !word.is_empty())
            .map(|word| {
                let mut letters = word.chars();
                letters.next().map_or_else(String::new, |first| {
                    first.to_uppercase().chain(letters).collect()
                })
            })
            .collect::<Vec<String>>()
            .join(" "),
    })
}

/// A credit is a tenth of a cent: a million nanos, of which a dollar has a billion.
const CREDITS_IN_A_CENT: u128 = 10;

/// [`Summary::plan`] for an account with no plan, trial or granted allowance.
pub const NO_PLAN: &str = "No plan";

impl Summary {
    /// The account holds no AI credits at all: no plan or trial, nothing included and nothing purchased (or its
    /// starter credits spent). Cloud models refuse every request until the trial, a plan or credits come in. A
    /// person's own new account starts with starter credits instead, so only an account Cloud gave none (a
    /// team's) starts here; an account with a plan or credits that cannot pay is [`Summary::out_of_credits`].
    #[must_use]
    pub fn holds_no_credits(&self) -> bool {
        let none = |credits: &str| credits.bytes().all(|byte| matches!(byte, b'0' | b'.'));
        self.plan == NO_PLAN && none(&self.included_credits) && none(&self.purchased_credits)
    }

    /// The windows the included credits are paced by, as they stand at `now`; empty without any.
    #[must_use]
    pub fn window_rows(&self, now: DateTime<Utc>) -> Vec<WindowRow> {
        let Some(windows) = &self.usage_windows else {
            return Vec::new();
        };
        [
            ("5-hour window", &windows.rolling),
            ("This week", &windows.weekly),
            ("This month", &windows.monthly),
        ]
        .into_iter()
        .filter_map(|(name, window)| {
            let window = window.as_ref()?;
            let (rolling, monthly) = (name == "5-hour window", name == "This month");
            Some(WindowRow {
                name,
                left_percent: window.left_percent,
                reset: if rolling && window.untouched() {
                    WindowReset::NextRequest
                } else {
                    window.reset(now)
                },
                ends: monthly && (self.trial || self.cancel_at_period_end),
            })
        })
        .collect()
    }

    /// Some AI credit of the account can pay for a request now: included credits, or purchased ones while they
    /// pay ([`Summary::purchased_pays`]: Extra usage on, or no plan) and are not on hold, on an active account. Less
    /// than a cent of them is nothing left: it covers no request worth starting a chat on.
    /// Without it every Cloud model refuses, so a new chat's automatic model comes from another connected
    /// provider instead.
    #[must_use]
    pub fn can_pay(&self) -> bool {
        let some = |credits: &str| {
            let whole = credits.split_once('.').map_or(credits, |(whole, _)| whole);
            whole
                .parse()
                .is_ok_and(|whole: u128| whole >= CREDITS_IN_A_CENT)
        };
        self.account_status == "active"
            && (some(&self.included_credits)
                || (self.purchased_pays && !self.purchased_frozen && some(&self.purchased_credits)))
    }
}

impl State {
    /// Whether Pengby Cloud models can be paid for, as far as this snapshot says: `false` only for a
    /// signed-in account whose summary says no credit can pay ([`Summary::can_pay`]). Signed out, or with
    /// billing still loading or unreadable, nothing is known and Cloud keeps its usual place.
    #[must_use]
    pub fn cloud_can_pay(&self) -> bool {
        !self.logged_in || self.summary.as_ref().is_none_or(Summary::can_pay)
    }
}

/// Exact nanos from a wallet amount (`{"nanos":"…"}`); 0 when absent.
fn nanos(value: &Value, key: &str) -> u128 {
    value[key]["nanos"]
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0)
}

/// Credits as the wallet writes them, from exact nanos.
fn credit_text(nanos: u128) -> String {
    format!("{}.{:06}", nanos / 1_000_000, nanos % 1_000_000)
}

/// AI balances in nanos: each counts what requests in flight hold, as [`Summary::included_credits`] says.
#[derive(Debug, Default, PartialEq)]
struct Balances {
    included: u128,
    purchased: u128,
    purchased_frozen: bool,
}

/// [`Balances`] from the wallet's buckets (`available` + `reserved` of every current bucket of a kind), or from
/// its totals, which leave holds out, when it lists none.
fn balances(wallet: &Value) -> Balances {
    let Some(buckets) = wallet["buckets"].as_array().filter(|b| !b.is_empty()) else {
        return Balances {
            included: nanos(wallet, "includedAi"),
            purchased: nanos(wallet, "purchased"),
            purchased_frozen: false,
        };
    };
    let amount = |bucket: &Value, key: &str| -> u128 {
        bucket[key]
            .as_str()
            .and_then(|text| text.parse().ok())
            .unwrap_or(0)
    };
    let mut out = Balances::default();
    for bucket in buckets {
        let total = amount(bucket, "available") + amount(bucket, "reserved");
        let frozen = bucket["frozen"].as_bool().unwrap_or(false);
        match bucket["kind"].as_str() {
            Some("included_ai") if !frozen => out.included += total,
            Some("purchased") => {
                out.purchased += total;
                out.purchased_frozen |= frozen && total > 0;
            }
            _ => {}
        }
    }
    out
}

/// Whether purchased credits pay for model requests now, as the wallet says. An older Cloud does not say; it let
/// them pay only with Extra usage on and never while on hold.
fn purchased_pays(wallet: &Value, balance: &Balances) -> bool {
    wallet["purchasedPays"].as_bool().unwrap_or_else(|| {
        wallet["overageOptIn"].as_bool().unwrap_or(false) && !balance.purchased_frozen
    })
}

/// Days the credits that can pay last at the pace of `spent_7_days` nanos a week; purchased ones count while they
/// pay ([`Summary::purchased_pays`]).
pub fn days_left(
    included: u128,
    purchased: u128,
    purchased_pays: bool,
    spent_7_days: u128,
) -> Option<u64> {
    if spent_7_days == 0 {
        return None;
    }
    let left = included + if purchased_pays { purchased } else { 0 };
    u64::try_from(left * 7 / spent_7_days).ok()
}

/// How long the credits last at this pace, in whole days (see [`days_left`]).
fn forecast(days: u64) -> String {
    match days {
        0 => "less than a day left at this pace".into(),
        1 => "about 1 day left at this pace".into(),
        days => format!("about {days} days left at this pace"),
    }
}

/// Human-readable credits without floating-point rounding or loss of precision.
/// JSON snapshots retain the exact decimal string.
pub fn display_credits(value: &str) -> String {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return "—".into();
    }
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let mut grouped = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let display_fraction = fraction[..fraction.len().min(2)].trim_end_matches('0');
    if whole == "0" && display_fraction.is_empty() && fraction.bytes().any(|b| b != b'0') {
        return "<0.01".into();
    }
    if !display_fraction.is_empty() {
        grouped.push('.');
        grouped.push_str(display_fraction);
    }
    grouped
}

impl State {
    pub fn lines(&self) -> Vec<String> {
        if !self.logged_in {
            return vec!["Sign in with `pengby login` to see your plan and credits.".into()];
        }
        let mut lines = Vec::new();
        if let Some(error) = &self.error {
            lines.push(format!("Billing unavailable: {error}"));
            if self.summary.is_some() {
                lines.push("Last known balances (may be out of date)".into());
            }
        }
        if let Some(s) = &self.summary {
            let mut plan = format!(
                "Plan             {}",
                plan_display_name(&s.plan).unwrap_or_else(|| NO_PLAN.into())
            );
            match &s.subscription_status {
                Some(status) => plan.push_str(&format!(" · {status}")),
                // The trial's name already says what it is.
                None if s.trial => {}
                None => plan.push_str(" · no subscription"),
            }
            if s.billing_interval.as_deref() == Some("year") {
                plan.push_str(" · yearly");
            }
            if let Some(seats) = s.seats {
                plan.push_str(&format!(" · {seats} seats"));
            }
            lines.extend([
                format!("Account          {}", s.account_name),
                plan,
                format!("Billing status   {}", s.account_status),
                String::new(),
                format!(
                    "Included AI      {} credits available",
                    display_credits(&s.included_credits)
                ),
            ]);
            lines.extend(
                s.window_rows(Utc::now())
                    .iter()
                    .map(|row| format!("{:<17}{}", row.name, row.text())),
            );
            lines.extend([
                format!(
                    "{}{} credits {}",
                    if s.purchased_is_starter {
                        "Starter credits  "
                    } else {
                        "Purchased        "
                    },
                    display_credits(&s.purchased_credits),
                    if s.purchased_frozen {
                        "on hold"
                    } else {
                        "available"
                    }
                ),
                format!(
                    "Reserved         {} credits in use",
                    display_credits(&s.held_credits)
                ),
                format!(
                    "Cloud compute    {} units available ({} reserved)",
                    s.cloud_units, s.cloud_units_held
                ),
                format!(
                    "Extra usage      {}",
                    if s.overage_opt_in {
                        "enabled"
                    } else {
                        "disabled"
                    }
                ),
            ]);
            lines.push(format!(
                "Auto top-up      {}",
                match (&s.auto_topup_failure, s.auto_topup) {
                    (Some(reason), _) => format!("off · the last charge failed: {reason}"),
                    (None, true) => "on".into(),
                    (None, false) => "off".into(),
                }
            ));
            if s.out_of_credits {
                lines.push(
                    // Without a plan, credits pay whatever Extra usage says.
                    if s.plan == NO_PLAN {
                        if s.trial_available {
                            "Out of credits   start the free trial, add credits or choose a plan"
                        } else {
                            "Out of credits   add credits or choose a plan"
                        }
                    } else if s.overage_opt_in {
                        "Out of credits   add credits to keep working"
                    } else if display_credits(&s.purchased_credits) != "0" && !s.purchased_frozen {
                        "Out of credits   turn on Extra usage so purchased credits pay"
                    } else {
                        "Out of credits   add credits and turn on Extra usage to keep working"
                    }
                    .into(),
                );
            } else if let Some(days) = s.days_left {
                lines.push(format!("Forecast         {}", forecast(days)));
            }
            if let Some(at) = &s.resets_at {
                // A trial's allowance, or one on a plan set to end, stops there instead of refilling.
                if s.trial || s.cancel_at_period_end {
                    lines.push(format!("Allowance ends   {at}"));
                } else {
                    lines.push(format!("Allowance reset  {at}"));
                }
            }
            if let Some(at) = &s.period_ends_at {
                lines.push(format!(
                    "{}  {at}",
                    if s.cancel_at_period_end {
                        "Plan ends      "
                    } else {
                        "Plan renews    "
                    }
                ));
            }
            if s.trial_refused {
                lines.push(
                    "Free trial       not started · that card was already used for a trial".into(),
                );
            }
            if s.trial_available {
                lines.push(format!(
                    "Free trial       available · start it at {}",
                    s.billing_url
                ));
            }
            lines.extend([
                String::new(),
                format!("Manage billing   {}", s.billing_url),
                format!("Usage            {}", s.usage_url),
                "TUI: /billing open · /billing topup · /billing usage".into(),
            ]);
        } else if self.error.is_none() {
            lines.push("Loading Cloud billing…".into());
        }
        lines
    }
}

impl Client {
    pub async fn billing_summary(&self) -> Result<State> {
        let me = self.status().await?;
        if me["loggedIn"] != true {
            return Ok(State::default());
        }
        let account = me["selectedAccountId"]
            .as_str()
            .ok_or_else(|| Error::Other("Account unavailable".into()))?;
        // Validate the identifier before placing it in any URL.
        let id = account
            .parse::<uuid::Uuid>()
            .map_err(|_| Error::Other("Invalid account identifier".into()))?;
        let query = format!("?accountId={id}");
        let wallet_path = format!("api/v1/billing/wallet{query}");
        let wallet = self.request(Method::GET, &wallet_path, None);
        let subscription = async {
            match self
                .request(
                    Method::GET,
                    &format!("api/v1/billing/subscription{query}"),
                    None,
                )
                .await
            {
                Err(Error::Api { status: 404, .. }) => Ok(Value::Null),
                result => result,
            }
        };
        // An account without a subscription can still hold an allowance: the trial or a granted plan.
        let entitlements = async {
            match self
                .request(
                    Method::GET,
                    &format!("api/v1/billing/entitlements{query}"),
                    None,
                )
                .await
            {
                Err(Error::Api { status: 404, .. }) => Ok(Value::Null),
                result => result,
            }
        };
        let (wallet, subscription, entitlements) =
            tokio::try_join!(wallet, subscription, entitlements)?;

        let text = |v: &Value, key: &str| v[key].as_str().map(str::to_owned);
        let plan_code = text(&subscription, "planCode").or_else(|| text(&entitlements, "planCode"));
        let overage = wallet["overageOptIn"].as_bool().unwrap_or(false);
        let balance = balances(&wallet);
        let purchased_pays = purchased_pays(&wallet, &balance);
        let purchased_is_starter = wallet["purchasedIsStarter"].as_bool().unwrap_or(false);
        let seats = subscription["seats"]
            .as_i64()
            .or_else(|| entitlements["seats"].as_i64())
            .and_then(|seats| i32::try_from(seats).ok())
            .filter(|seats| *seats > 1);
        let credits = |key: &str| -> Result<String> {
            wallet[key]["credits"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| Error::Other("Cloud returned an invalid credit balance".into()))
        };
        // The totals stay required: a wallet without them is not one this client understands.
        credits("includedAi")?;
        credits("purchased")?;
        let base = self.config.web_origin()?;
        let web = |path: &str| -> Result<String> {
            let mut url = base.join(path).map_err(|e| Error::Config(e.to_string()))?;
            url.query_pairs_mut().append_pair("accountId", account);
            Ok(url.to_string())
        };
        Ok(State {
            logged_in: true,
            error: None,
            summary: Some(Summary {
                account_id: account.into(),
                account_name: me["accounts"]
                    .as_array()
                    .and_then(|accounts| accounts.iter().find(|a| a["id"] == account))
                    .and_then(|a| a["name"].as_str())
                    .unwrap_or(account)
                    .into(),
                trial: plan_code.as_deref() == Some(TRIAL_PLAN) && subscription.is_null(),
                // Spent starter credits ran out as much as bought ones do.
                out_of_credits: (plan_code.is_some()
                    || balance.purchased > 0
                    || purchased_is_starter)
                    && balance.included + if purchased_pays { balance.purchased } else { 0 } == 0,
                plan: plan_code.unwrap_or_else(|| NO_PLAN.into()),
                subscription_status: text(&subscription, "status"),
                account_status: text(&wallet, "status")
                    .ok_or_else(|| Error::Other("Missing billing status".into()))?,
                included_credits: credit_text(balance.included),
                purchased_credits: credit_text(balance.purchased),
                held_credits: credits("heldReserve")?,
                cloud_units: units(&wallet, "cloudUnitSecondsAvailable")?,
                cloud_units_held: units(&wallet, "cloudUnitSecondsReserved")?,
                resets_at: text(&wallet, "resetsAt"),
                period_ends_at: text(&subscription, "currentPeriodEnd"),
                cancel_at_period_end: subscription["cancelAtPeriodEnd"].as_bool().unwrap_or(false),
                overage_opt_in: overage,
                billing_url: web("app/billing")?,
                usage_url: web("app/billing/usage")?,
                seats,
                billing_interval: text(&subscription, "billingInterval"),
                trial_available: wallet["trialAvailable"].as_bool().unwrap_or(false),
                trial_refused: wallet["trialRefused"].as_bool().unwrap_or(false),
                purchased_frozen: balance.purchased_frozen,
                purchased_pays,
                purchased_is_starter,
                auto_topup: wallet["autoTopup"]["enabled"].as_bool().unwrap_or(false),
                auto_topup_failure: text(&wallet["autoTopup"], "failure"),
                days_left: days_left(
                    balance.included,
                    balance.purchased,
                    purchased_pays,
                    nanos(&wallet, "aiSpendLast7Days"),
                ),
                usage_windows: UsageWindows::parse(&wallet),
            }),
        })
    }
}

fn units(value: &Value, key: &str) -> Result<String> {
    let seconds = value[key]
        .as_i64()
        .ok_or_else(|| Error::Other("Missing Cloud compute balance".into()))?;
    Ok(format!("{:.2}", seconds as f64 / 3600.0))
}

struct Task(JoinHandle<()>);
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub struct Watcher {
    pub updates: watch::Receiver<State>,
    _task: Task,
}

/// Watch local account changes even while offline, so a switched account never
/// inherits another account's balance. Dropping this handle cancels all workers.
pub fn watch(client: Client) -> Watcher {
    let (sender, updates) = watch::channel(State::default());
    let task = tokio::spawn(async move {
        let mut identity = None;
        let mut worker = None;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            let current = (client.config.signed_in(), client.config.selected_account());
            if identity.as_ref() == Some(&current) {
                continue;
            }
            identity = Some(current.clone());
            drop(worker.take());
            sender.send_replace(State {
                logged_in: current.0,
                ..State::default()
            });
            if current.0 {
                let client = client.clone();
                let sender = sender.clone();
                worker = Some(Task(tokio::spawn(async move {
                    snapshots(client, sender).await;
                })));
            }
        }
    });
    Watcher {
        updates,
        _task: Task(task),
    }
}

async fn snapshots(client: Client, sender: watch::Sender<State>) {
    let (hints, mut receiver) = watch::channel(false);
    // The events stream follows the account the balances are for: signing in as someone else without
    // signing out first keeps the selection, so only the snapshot shows the account changed.
    let mut socket: Option<(String, Task)> = None;
    loop {
        receiver.borrow_and_update();
        match client.billing_summary().await {
            Ok(state) => {
                if let Some(summary) = &state.summary
                    && socket
                        .as_ref()
                        .is_none_or(|(account, _)| *account != summary.account_id)
                {
                    let client = client.clone();
                    let hints = hints.clone();
                    let account = summary.account_id.clone();
                    socket = Some((
                        account.clone(),
                        Task(tokio::spawn(async move {
                            events(client, account, hints).await;
                        })),
                    ));
                }
                sender.send_if_modified(|old| {
                    if *old == state {
                        false
                    } else {
                        *old = state;
                        true
                    }
                });
            }
            Err(error) => {
                sender.send_modify(|state| {
                    if matches!(error, Error::NotLoggedIn) {
                        *state = State::default();
                    } else {
                        state.error = Some(error.to_string());
                    }
                });
            }
        }
        // Old servers and connection failures still converge; healthy streams
        // reconcile once a minute to cover dropped notifications.
        let interval = if *receiver.borrow() { 60 } else { 30 };
        tokio::select! {
            _ = receiver.changed() => { tokio::time::sleep(Duration::from_millis(150)).await; },
            () = tokio::time::sleep(Duration::from_secs(interval)) => {},
        }
    }
}

async fn events(client: Client, account: String, sender: watch::Sender<bool>) {
    let mut rejected = None;
    let mut retry = 0_u32;
    loop {
        let connected = connection(&client, &account, &sender, &mut rejected).await;
        sender.send_replace(false);
        if connected {
            retry = 0;
        }
        tokio::time::sleep(Duration::from_secs((1_u64 << retry.min(5)).min(30))).await;
        retry = retry.saturating_add(1);
    }
}

fn relevant(event: &Value, account: &str) -> bool {
    matches!(event["type"].as_str(), Some("ready" | "resync_required"))
        || (event["type"] == "entity.changed"
            && event["entity"] == "billing"
            && event["accountId"] == account)
}

async fn connection(
    client: &Client,
    account: &str,
    sender: &watch::Sender<bool>,
    rejected: &mut Option<String>,
) -> bool {
    let Ok(bearer) = client.bearer(rejected.take().as_deref()).await else {
        return false;
    };
    let Ok(mut url) = client.endpoint("api/v1/events") else {
        return false;
    };
    url.query_pairs_mut().append_pair("accountId", account);
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    if url.set_scheme(scheme).is_err() {
        return false;
    }
    let Ok(mut request) = url.as_str().into_client_request() else {
        return false;
    };
    let Ok(auth) = format!("Bearer {bearer}").parse() else {
        return false;
    };
    request.headers_mut().insert("authorization", auth);
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(64 * 1024))
        .max_frame_size(Some(64 * 1024));
    let mut socket = match tokio::time::timeout(
        Duration::from_secs(5),
        crate::websocket::connect(request, Some(config)),
    )
    .await
    {
        Ok(Ok((socket, _))) => socket,
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response)))
            if response.status() == reqwest::StatusCode::UNAUTHORIZED =>
        {
            *rejected = Some(bearer);
            return false;
        }
        _ => return false,
    };
    let mut ready = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(45), socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                let Ok(event) = serde_json::from_str::<Value>(&text) else {
                    return ready;
                };
                if event["type"] == "ready" {
                    ready = true;
                }
                if ready && relevant(&event, account) {
                    sender.send_replace(true);
                }
            }
            Ok(Some(Ok(Message::Ping(bytes)))) => {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(5), socket.send(Message::Pong(bytes)))
                        .await,
                    Ok(Ok(()))
                ) {
                    return ready;
                }
            }
            Ok(Some(Ok(Message::Pong(_)))) => {}
            Ok(Some(Ok(Message::Close(Some(frame))))) if u16::from(frame.code) == 4401 => {
                *rejected = Some(bearer);
                return ready;
            }
            _ => return ready,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Balances, Summary, UsageWindows, balances, forecast, plan_display_name, purchased_pays,
    };
    use serde_json::json;

    #[test]
    fn balances_count_what_replies_in_flight_hold() {
        // 904 credits, 404 of them held by a reply; the wallet's totals leave the hold out.
        let wallet = json!({
            "includedAi": {"credits": "500.000000", "nanos": "500000000"},
            "purchased": {"credits": "2.000000", "nanos": "2000000"},
            "buckets": [
                {"kind": "included_ai", "available": "500000000", "reserved": "404000000", "frozen": false},
                {"kind": "included_cloud", "available": "7200", "reserved": "0", "frozen": false},
                {"kind": "purchased", "available": "2000000", "reserved": "1000000", "frozen": true},
            ],
        });
        assert_eq!(
            balances(&wallet),
            Balances {
                included: 904_000_000,
                purchased: 3_000_000,
                purchased_frozen: true,
            }
        );
        // Without buckets the totals are all there is.
        let wallet = json!({
            "includedAi": {"credits": "500.000000", "nanos": "500000000"},
            "purchased": {"credits": "0", "nanos": "0"},
        });
        assert_eq!(balances(&wallet).included, 500_000_000);
    }

    /// A new account holds nothing; the trial, a plan, or a credit of any
    /// size (even one held by a reply in flight) is something.
    #[test]
    fn a_new_account_holds_no_credits() {
        let summary = |fields: serde_json::Value| -> super::Summary {
            let mut base = json!({
                "accountId": "a", "accountName": "Sam", "plan": "No plan", "subscriptionStatus": null,
                "accountStatus": "active", "includedCredits": "0.000000", "purchasedCredits": "0.000000",
                "heldCredits": "0", "cloudUnits": "0.00", "cloudUnitsHeld": "0.00", "cancelAtPeriodEnd": false,
                "overageOptIn": false, "billingUrl": "https://pengby.com/app/billing",
                "usageUrl": "https://pengby.com/app/billing/usage", "trialAvailable": true,
            });
            for (key, value) in fields.as_object().unwrap() {
                base[key] = value.clone();
            }
            serde_json::from_value(base).unwrap()
        };
        assert!(summary(json!({})).holds_no_credits());
        assert!(
            !summary(json!({"plan": "trial", "trial": true, "includedCredits": "2000.000000"}))
                .holds_no_credits()
        );
        assert!(!summary(json!({"plan": "pro", "includedCredits": "0.000000"})).holds_no_credits());
        assert!(!summary(json!({"purchasedCredits": "0.000001"})).holds_no_credits());
        assert!(!summary(json!({"includedCredits": "0.500000"})).holds_no_credits());
    }

    /// Paying takes a credit that can pay now: included ones, or purchased
    /// ones while they pay (Extra usage on, or no plan) and are not on hold.
    #[test]
    fn an_account_pays_with_a_credit_that_can_pay_now() {
        let summary = |fields: serde_json::Value| -> super::Summary {
            let mut base = json!({
                "accountId": "a", "accountName": "Sam", "plan": "No plan", "subscriptionStatus": null,
                "accountStatus": "active", "includedCredits": "0.000000", "purchasedCredits": "0.000000",
                "heldCredits": "0", "cloudUnits": "0.00", "cloudUnitsHeld": "0.00", "cancelAtPeriodEnd": false,
                "overageOptIn": false, "billingUrl": "https://pengby.com/app/billing",
                "usageUrl": "https://pengby.com/app/billing/usage",
            });
            for (key, value) in fields.as_object().unwrap() {
                base[key] = value.clone();
            }
            serde_json::from_value(base).unwrap()
        };
        assert!(!summary(json!({})).can_pay());
        assert!(
            summary(json!({"plan": "trial", "trial": true, "includedCredits": "2000.000000"}))
                .can_pay()
        );
        assert!(!summary(json!({"plan": "pro", "includedCredits": "0.000000"})).can_pay());
        assert!(
            !summary(json!({"purchasedCredits": "5.900000", "purchasedPays": true})).can_pay(),
            "what is left once credits run out, under a cent"
        );
        assert!(summary(json!({"purchasedCredits": "10.000000", "purchasedPays": true})).can_pay());
        assert!(
            !summary(json!({"plan": "pro", "purchasedCredits": "20.000000"})).can_pay(),
            "on a plan with Extra usage off"
        );
        assert!(
            summary(json!({"purchasedCredits": "20.000000", "purchasedPays": true})).can_pay(),
            "no plan: purchased (or starter) credits pay without Extra usage"
        );
        assert!(
            summary(json!({"plan": "pro", "purchasedCredits": "20.000000", "overageOptIn": true, "purchasedPays": true}))
                .can_pay()
        );
        assert!(
            !summary(json!({"purchasedCredits": "20.000000", "purchasedPays": true, "purchasedFrozen": true}))
                .can_pay()
        );
        assert!(
            !summary(json!({"includedCredits": "5.000000", "accountStatus": "suspended"}))
                .can_pay()
        );

        let state = |summary: Option<super::Summary>| super::State {
            logged_in: true,
            summary,
            error: None,
        };
        assert!(!state(Some(summary(json!({})))).cloud_can_pay());
        assert!(state(None).cloud_can_pay(), "billing still loading");
        assert!(super::State::default().cloud_can_pay(), "signed out");
    }

    /// The wallet says whether purchased credits pay; a Cloud that does not
    /// say lets them pay only with Extra usage on and not on hold.
    #[test]
    fn purchased_credits_pay_as_the_wallet_says() {
        let frozen = Balances {
            purchased_frozen: true,
            ..Balances::default()
        };
        let free = Balances::default();
        for (wallet, balance, pays) in [
            (
                json!({"purchasedPays": true, "overageOptIn": false}),
                &free,
                true,
            ),
            (
                json!({"purchasedPays": false, "overageOptIn": true}),
                &free,
                false,
            ),
            (json!({"overageOptIn": true}), &free, true),
            (json!({"overageOptIn": true}), &frozen, false),
            (json!({"overageOptIn": false}), &free, false),
            (json!({}), &free, false),
        ] {
            assert_eq!(purchased_pays(&wallet, balance), pays, "{wallet}");
        }
    }

    /// Spent starter credits read as out of credits, and an account without
    /// a plan is never told to turn on Extra usage.
    #[test]
    fn starter_credits_are_named_and_no_plan_is_not_told_about_extra_usage() {
        let state = |fields: serde_json::Value| -> super::State {
            let mut base = json!({
                "accountId": "a", "accountName": "Sam", "plan": "No plan", "subscriptionStatus": null,
                "accountStatus": "active", "includedCredits": "0.000000", "purchasedCredits": "1000.000000",
                "heldCredits": "0", "cloudUnits": "0.00", "cloudUnitsHeld": "0.00", "cancelAtPeriodEnd": false,
                "overageOptIn": false, "billingUrl": "https://pengby.com/app/billing",
                "usageUrl": "https://pengby.com/app/billing/usage", "trialAvailable": true,
                "purchasedPays": true, "purchasedIsStarter": true,
            });
            for (key, value) in fields.as_object().unwrap() {
                base[key] = value.clone();
            }
            super::State {
                logged_in: true,
                summary: Some(serde_json::from_value(base).unwrap()),
                error: None,
            }
        };
        let lines = state(json!({})).lines();
        assert!(
            lines.contains(&"Starter credits  1,000 credits available".to_owned()),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.starts_with("Purchased")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.starts_with("Out of credits")),
            "{lines:?}"
        );
        let lines = state(json!({"purchasedIsStarter": false})).lines();
        assert!(
            lines.contains(&"Purchased        1,000 credits available".to_owned()),
            "{lines:?}"
        );
        for (fields, advice) in [
            (
                json!({"purchasedCredits": "0.000000", "outOfCredits": true}),
                "Out of credits   start the free trial, add credits or choose a plan",
            ),
            (
                json!({"purchasedCredits": "0.000000", "outOfCredits": true, "trialAvailable": false}),
                "Out of credits   add credits or choose a plan",
            ),
            (
                json!({"plan": "pro", "outOfCredits": true, "purchasedPays": false, "purchasedIsStarter": false}),
                "Out of credits   turn on Extra usage so purchased credits pay",
            ),
        ] {
            let lines = state(fields).lines();
            assert!(lines.contains(&advice.to_owned()), "{lines:?}");
        }
    }

    #[test]
    fn plans_go_by_their_names_and_never_by_their_codes() {
        for (code, name) in [
            ("pass", Some("Pass")),
            ("pass_plus", Some("Pass Plus")),
            ("pass_team", Some("Team")),
            ("max", Some("Max")),
            ("pro", Some("Pro")),
            ("ultra", Some("Ultra")),
            ("team", Some("Team")),
            ("trial", Some("Free trial")),
            (" Pass_Plus ", Some("Pass Plus")),
            // One this client does not know yet.
            ("studio_large", Some("Studio Large")),
            ("", None),
            ("  ", None),
            ("No plan", None),
            ("no_plan", None),
            ("none", None),
            ("free", None),
        ] {
            assert_eq!(plan_display_name(code).as_deref(), name, "{code:?}");
        }
    }

    /// 50 credits a five hours, 100 a week and 1,000 a month, of which
    /// `used` nanos are spent or held in each.
    fn wallet_with(used: [&str; 3], reserved: &str) -> serde_json::Value {
        let window = |used: &str, limit: &str, resets: &str| {
            json!({"status": "active", "percent": 0, "used": {"nanos": used, "credits": "0"},
                "limit": {"nanos": limit, "credits": "0"}, "resetsAt": resets})
        };
        json!({
            "buckets": [
                {"kind": "included_ai", "available": "1", "reserved": reserved},
                {"kind": "purchased", "available": "1", "reserved": "7000000"},
            ],
            "usageWindows": {
                "rolling": window(used[0], "50000000", "2027-01-01T15:11:01Z"),
                "weekly": window(used[1], "100000000", "2027-01-04T00:00:00Z"),
                "monthly": window(used[2], "1000000000", "2027-01-20T09:30:00Z"),
            },
        })
    }

    #[test]
    fn usage_windows_leave_out_what_requests_in_flight_hold() {
        let left = |wallet: &serde_json::Value| {
            let windows = UsageWindows::parse(wallet).unwrap();
            [windows.rolling, windows.weekly, windows.monthly]
                .map(|window| window.unwrap().left_percent)
        };
        let used = ["30000000", "55000000", "120000000"];
        assert_eq!(left(&wallet_with(used, "0")), [40, 45, 88]);
        // 20 credits of it are a reply's worst case: what is spent stands.
        // What purchased credits hold is no part of a window.
        let holding = wallet_with(used, "20000000");
        assert_eq!(left(&holding), [80, 65, 90]);
        // The figure itself stays the wallet's.
        let windows = UsageWindows::parse(&holding).unwrap();
        assert_eq!(windows.rolling.as_ref().unwrap().used_nanos, "30000000");
        assert_eq!(windows.rolling.as_ref().unwrap().limit_nanos, "50000000");
        // More held than used, a sliver left, exactly full, and past it.
        assert_eq!(
            left(&wallet_with(
                ["10000000", "119999999", "1020000000"],
                "20000000"
            )),
            [100, 1, 0]
        );
        assert_eq!(left(&wallet_with(["90000000"; 3], "0")), [0, 10, 91]);

        // No plan, an older Cloud, or nothing readable: no windows, rather
        // than ones that read as used up.
        for wallet in [
            json!({}),
            json!({"usageWindows": null}),
            json!({"usageWindows": {"rolling": {"used": {"nanos": "1"}}}}),
        ] {
            assert_eq!(UsageWindows::parse(&wallet), None, "{wallet}");
        }
        // A plan without window caps has its month alone.
        let mut wallet = wallet_with(used, "0");
        for key in ["rolling", "weekly"] {
            wallet["usageWindows"].as_object_mut().unwrap().remove(key);
        }
        let windows = UsageWindows::parse(&wallet).unwrap();
        assert!(windows.rolling.is_none() && windows.weekly.is_none());
        assert_eq!(windows.monthly.unwrap().left_percent, 88);
    }

    fn on_a_plan(plan: &str, wallet: &serde_json::Value) -> Summary {
        let mut summary: Summary = serde_json::from_value(json!({
            "accountId": "a", "accountName": "Sam", "plan": plan, "subscriptionStatus": "active",
            "accountStatus": "active", "includedCredits": "42000.000000", "purchasedCredits": "0.000000",
            "heldCredits": "0", "cloudUnits": "0.00", "cloudUnitsHeld": "0.00", "cancelAtPeriodEnd": false,
            "overageOptIn": false, "billingUrl": "https://pengby.com/app/billing",
            "usageUrl": "https://pengby.com/app/billing/usage",
        }))
        .unwrap();
        summary.usage_windows = UsageWindows::parse(wallet);
        summary
    }

    #[test]
    fn window_rows_say_what_is_left_and_when_it_starts_over() {
        let now = "2027-01-01T12:00:00Z".parse().unwrap();
        let rows = |summary: &Summary| {
            summary
                .window_rows(now)
                .iter()
                .map(|row| format!("{}: {}", row.name, row.text()))
                .collect::<Vec<_>>()
        };
        let used = ["30000000", "55000000", "120000000"];
        let mut summary = on_a_plan("pass_plus", &wallet_with(used, "20000000"));
        assert_eq!(
            rows(&summary),
            [
                "5-hour window: 80% left · resets in 3h 12m",
                "This week: 65% left · resets Jan 4",
                "This month: 90% left · resets Jan 20",
            ]
        );
        // The plan's last month ends; the shorter windows still start over.
        summary.cancel_at_period_end = true;
        assert_eq!(rows(&summary)[1], "This week: 65% left · resets Jan 4");
        assert_eq!(rows(&summary)[2], "This month: 90% left · ends Jan 20");
        // Nothing used: the five hours have not begun. Held by a first
        // request in flight, they have, with everything left.
        let summary = on_a_plan("pass", &wallet_with(["0"; 3], "0"));
        assert_eq!(
            rows(&summary)[0],
            "5-hour window: 100% left · starts with your next request"
        );
        assert_eq!(rows(&summary)[1], "This week: 100% left · resets Jan 4");
        let summary = on_a_plan("pass", &wallet_with(["20000000"; 3], "20000000"));
        assert_eq!(
            rows(&summary)[0],
            "5-hour window: 100% left · resets in 3h 12m"
        );
        // Minutes, whole hours, and a snapshot older than the reset.
        for (at, words) in [
            ("2027-01-01T12:44:01Z", "resets in 45m"),
            ("2027-01-01T14:00:00Z", "resets in 2h"),
            ("2027-01-01T11:00:00Z", "resets in 1m"),
            ("soon", "resets soon"),
        ] {
            let mut wallet = wallet_with(used, "0");
            wallet["usageWindows"]["rolling"]["resetsAt"] = at.into();
            let summary = on_a_plan("pass", &wallet);
            assert_eq!(
                rows(&summary)[0],
                format!("5-hour window: 40% left · {words}")
            );
        }
        // What Desktop reads of a snapshot, and reads back.
        let written = serde_json::to_value(&summary).unwrap();
        assert_eq!(written["usageWindows"]["weekly"]["leftPercent"], 100);
        assert_eq!(serde_json::from_value::<Summary>(written).unwrap(), summary);
    }

    #[test]
    fn the_account_command_names_the_plan_its_windows_and_extra_usage() {
        let lines = |summary: Summary| {
            super::State {
                logged_in: true,
                summary: Some(summary),
                error: None,
            }
            .lines()
        };
        let mut wallet = wallet_with(["30000000", "55000000", "120000000"], "20000000");
        let in_an_hour = chrono::Utc::now() + chrono::Duration::minutes(60);
        wallet["usageWindows"]["rolling"]["resetsAt"] = in_an_hour.to_rfc3339().into();
        wallet["usageWindows"]["weekly"]["resetsAt"] = "2999-01-04T00:00:00Z".into();
        wallet["usageWindows"]["monthly"]["resetsAt"] = "2999-01-20T00:00:00Z".into();
        let mut summary = on_a_plan("pass_plus", &wallet);
        let shown = lines(summary.clone());
        for line in [
            "Plan             Pass Plus · active",
            "5-hour window    80% left · resets in 1h",
            "This week        65% left · resets Jan 4",
            "This month       90% left · resets Jan 20",
            "Extra usage      disabled",
        ] {
            assert!(shown.contains(&line.to_owned()), "{line}: {shown:#?}");
        }
        assert!(
            !shown
                .iter()
                .any(|line| line.contains('_') || line.contains("verage")),
            "{shown:#?}"
        );
        summary.overage_opt_in = true;
        summary.usage_windows = None;
        let shown = lines(summary);
        assert!(shown.contains(&"Extra usage      enabled".to_owned()));
        assert!(!shown.iter().any(|line| line.contains("% left")));

        let mut trial = on_a_plan("trial", &json!({}));
        (trial.trial, trial.subscription_status) = (true, None);
        assert!(lines(trial).contains(&"Plan             Free trial".to_owned()));
        let mut none = on_a_plan("No plan", &json!({}));
        none.subscription_status = None;
        assert!(lines(none).contains(&"Plan             No plan · no subscription".to_owned()));
    }

    #[test]
    fn the_forecast_counts_whole_days() {
        assert_eq!(forecast(0), "less than a day left at this pace");
        assert_eq!(forecast(1), "about 1 day left at this pace");
        assert_eq!(forecast(6), "about 6 days left at this pace");
    }
}
