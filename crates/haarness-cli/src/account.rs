use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use haarness_account::{Client, Config};
use reqwest::Method;
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::io::{Read, Write};

#[derive(Args, Clone)]
pub struct LoginArgs {
    /// Sign in on a headless machine with a browser on another device.
    #[arg(long)]
    pub device: bool,
    /// Print the sign-in link without opening a browser.
    #[arg(long)]
    pub no_browser: bool,
    /// Print the sign-in link and the result as JSON lines.
    #[arg(long)]
    pub json: bool,
}
#[derive(Args)]
#[allow(clippy::struct_excessive_bools)] // independent CLI switches validated by clap
pub struct AccountArgs {
    /// Print JSON.
    #[arg(long)]
    pub json: bool,
    /// Switch the account used for Cloud models and workspaces.
    #[arg(long)]
    pub select: Option<String>,
    /// List the account’s Cloud routers.
    #[arg(long)]
    pub routers: bool,
    /// Choose the Cloud router used by native model requests.
    #[arg(long)]
    pub router: Option<String>,
    /// Private Desktop bridge: one request on stdin; no project configuration.
    #[arg(long, hide = true)]
    pub rpc: bool,
    /// Show the selected account's plan, credit balances and billing links.
    #[arg(long, conflicts_with_all = ["rpc", "watch_billing"])]
    pub billing: bool,
    /// Stream account billing snapshots as JSON lines for native clients.
    #[arg(long, hide = true, conflicts_with_all = ["rpc", "select"])]
    pub watch_billing: bool,
}
#[derive(Args)]
pub struct CloudArgs {
    #[command(subcommand)]
    pub command: CloudCommand,
}
#[derive(Subcommand)]
pub enum CloudCommand {
    /// Sign in to Pengby Cloud (the same as `pengby login`).
    Login(LoginArgs),
    /// Manage reusable cloud-agent templates.
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// Create, list, open and manage cloud workspaces, blank or from a cloud agent.
    // `session` is the command's name from before Cloud sessions became workspaces.
    #[command(alias = "session")]
    Workspace {
        #[command(subcommand)]
        command: WorkspaceCommand,
    },
}
#[derive(Subcommand)]
pub enum AgentCommand {
    /// List your cloud agents.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show one cloud agent.
    Show {
        /// Cloud agent id.
        id: String,
    },
    /// Create a cloud agent from a JSON file with its name, configuration and
    /// optional write-only environment values.
    Create {
        /// The agent's JSON file.
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// Replace a cloud agent's configuration from a JSON file with its
    /// version and the full updated configuration.
    Update {
        /// Cloud agent id.
        id: String,
        /// The agent's JSON file.
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// Delete a cloud agent.
    Delete {
        /// Cloud agent id.
        id: String,
    },
}
#[derive(Subcommand)]
pub enum WorkspaceCommand {
    /// List your cloud workspaces.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
        /// Only workspaces started from this cloud agent (its id).
        #[arg(long)]
        agent: Option<String>,
    },
    /// Create a cloud workspace: a blank one, or one from a cloud agent.
    Create {
        /// The workspace's title (the same as `--title`).
        #[arg(value_name = "TITLE", conflicts_with = "title")]
        name: Option<String>,
        /// Start from this cloud agent (its id).
        #[arg(long)]
        agent: Option<String>,
        /// The workspace's title.
        #[arg(long)]
        title: Option<String>,
        /// Git repository to clone into it.
        #[arg(long)]
        repo: Option<String>,
        /// JSON creation body with configuration and optional encrypted environment values.
        #[arg(long)]
        file: Option<std::path::PathBuf>,
        /// Create the workspace without starting it.
        #[arg(long)]
        stopped: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show one cloud workspace as JSON.
    Show {
        /// Cloud workspace id.
        id: String,
    },
    /// Rename a cloud workspace.
    Rename {
        /// Cloud workspace id.
        id: String,
        /// The new title.
        title: String,
    },
    /// Save configuration/environment while stopped. File must include the current version.
    Update {
        /// Cloud workspace id.
        id: String,
        /// JSON file with the current version and the new settings.
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// Capture saved settings in an inert template with a fresh deploy key.
    SaveAgent {
        /// Cloud workspace id.
        id: String,
        /// The new cloud agent's name.
        #[arg(long)]
        name: String,
        /// The workspace's current `version`; a workspace changed since is refused.
        #[arg(long)]
        version: i64,
        /// Copy the workspace's environment values into the agent as well.
        #[arg(long)]
        include_environment: bool,
    },
    /// Start a stopped workspace.
    Start {
        /// Cloud workspace id.
        id: String,
    },
    /// Stop a running workspace. Its files are kept.
    Stop {
        /// Cloud workspace id.
        id: String,
    },
    /// Delete a workspace with its files and chats, for good.
    Delete {
        /// Cloud workspace id.
        id: String,
    },
    /// Open a workspace in the terminal UI.
    Attach {
        /// Cloud workspace id.
        id: String,
    },
}
pub fn client() -> Result<Client> {
    Ok(Client::new(Config::from_env()?)?)
}
/// Signs in to Pengby Cloud. `usage`: this install's data folder and global
/// configuration folder, for the usage report that links the install to the
/// account right away (`usage_stats::after_sign_in`).
pub async fn login(args: &LoginArgs, usage: (&std::path::Path, &std::path::Path)) -> Result<()> {
    let client = client()?;
    let pending = client.begin_login(args.device).await?;
    if args.json {
        println!(
            "{}",
            json!({"type":"login","url":pending.url,"code":pending.code})
        );
        std::io::stdout().flush()?;
    } else {
        eprintln!("Sign in to Pengby:\n{}", pending.url);
        if let Some(code) = &pending.code {
            eprintln!("Code: {code}");
        }
    }
    if !args.no_browser {
        let _ = super::open_browser(&pending.url);
    }
    pending.finish().await?;
    // The report that links this install to the account goes out beside the
    // requests below; the sign-in never waits for it.
    let linking = tokio::spawn(crate::usage_stats::after_sign_in(
        usage.0.to_owned(),
        usage.1.to_owned(),
    ));
    let status = client.status().await?;
    if args.json {
        println!("{}", json!({"type":"complete","account":status}));
        std::io::stdout().flush()?;
    } else {
        let who = status
            .pointer("/user/email")
            .and_then(Value::as_str)
            .unwrap_or("your Pengby account");
        // Say what Cloud models are paid with now: a new account's free
        // starter credits, or nothing (say where to start, rather than after
        // a first prompt is refused).
        let summary =
            tokio::time::timeout(std::time::Duration::from_secs(5), client.billing_summary())
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|state| state.summary);
        println!("{}", signed_in_line(who, summary.as_ref()));
    }
    // Signed in; what is left of the report's few seconds passes before the
    // command returns (Desktop goes on at "complete").
    let _ = linking.await;
    Ok(())
}

/// What `pengby login` says once the browser comes back: what pays for Cloud
/// models now, and, when they are ready, what to run next.
fn signed_in_line(who: &str, summary: Option<&haarness_account::billing::Summary>) -> String {
    use haarness_account::billing::{NO_PLAN, display_credits};
    if let Some(credits) = summary
        .filter(|summary| summary.plan == NO_PLAN && summary.purchased_is_starter)
        .map(|summary| display_credits(&summary.purchased_credits))
        .filter(|credits| credits != "0")
    {
        return format!(
            "Signed in as {who}. Pengby Cloud is ready, with {credits} free starter credits. \
             {NEXT_STEP}"
        );
    }
    match summary.filter(|summary| summary.holds_no_credits()) {
        // Its starter credits spent: without a plan, more credits pay too.
        Some(summary) if summary.purchased_is_starter => format!(
            "Signed in as {who}. This account's free starter credits are used up: {} at {}",
            if summary.trial_available {
                "start the free trial, add credits or choose a plan"
            } else {
                "add credits or choose a plan"
            },
            summary.billing_url
        ),
        Some(summary) if summary.trial_available => format!(
            "Signed in as {who}. This account has no Pengby Cloud credits yet: start the free \
             trial or choose a plan at {}",
            summary.billing_url
        ),
        Some(summary) => format!(
            "Signed in as {who}. This account has no Pengby Cloud credits: choose a plan at {}",
            summary.billing_url
        ),
        None => format!("Signed in as {who}. Pengby Cloud is ready. {NEXT_STEP}"),
    }
}

/// After signing in, `pengby` in a project opens a chat on Pengby Cloud
/// with nothing more to set up.
const NEXT_STEP: &str = "Run pengby in a project folder to start.";
pub async fn account(args: &AccountArgs, paths: &super::Paths) -> Result<()> {
    let client = client()?;
    if args.watch_billing {
        let mut watcher = haarness_account::billing::watch(client);
        loop {
            let state = watcher.updates.borrow_and_update().clone();
            println!("{}", serde_json::to_string(&state)?);
            std::io::stdout().flush()?;
            if watcher.updates.changed().await.is_err() {
                break;
            }
        }
        return Ok(());
    }
    if args.rpc {
        let mut input = String::new();
        std::io::stdin()
            .take(64 * 1024)
            .read_to_string(&mut input)?;
        let input: Value = serde_json::from_str(&input)?;
        if haarness_core::process_tree::this_process_for_agent()
            && super::targets_live_registry(paths, false)
            && rpc_mutates_control_plane(&input)
        {
            bail!(
                "Only you can change Pengby account sign-in, active account, billing, privacy, or Remote Control access; this command runs for an agent. Run it yourself."
            );
        }
        let value = match input["action"].as_str() {
            // Signed out is an answer here, not a failure: Desktop shows no
            // computers until there is an account to list them from.
            Some("remote-hosts") if !client.config.signed_in() => {
                json!({"loggedIn":false,"items":[]})
            }
            Some("remote-hosts") => {
                super::remote_cloud::computers(&client, paths.config_dir()).await?
            }
            Some("remote-access") => remote_access(&client, paths, &input).await?,
            // A computer reachable through Cloud stays reachable only for the
            // account signed in on it.
            Some("logout") => {
                super::remote_cloud::stop_connectors(&client, paths, None).await?;
                rpc(&client, input).await?
            }
            Some("select") => {
                let status = rpc(&client, input).await?;
                let kept = status["selectedAccountId"].as_str();
                super::remote_cloud::stop_connectors(&client, paths, kept).await?;
                status
            }
            _ => rpc(&client, input).await?,
        };
        println!("{value}");
        return Ok(());
    }
    if (args.select.is_some() || args.router.is_some())
        && haarness_core::process_tree::this_process_for_agent()
        && super::targets_live_registry(paths, false)
    {
        bail!(
            "Only you can switch the active Pengby account or router; this command runs for an agent. Run it yourself."
        );
    }
    if let Some(id) = &args.select {
        client.select_account(id).await?;
    }
    if let Some(id) = &args.router {
        client.select_router(id).await?;
    }
    if args.routers {
        println!("{}", client.routers().await?);
        return Ok(());
    }
    if args.billing {
        let state = client.billing_summary().await?;
        if args.json {
            println!("{}", serde_json::to_string(&state)?);
        } else {
            println!("{}", state.lines().join("\n"));
        }
        return Ok(());
    }
    let status = client.status().await?;
    if args.json {
        println!("{status}");
    } else if status["loggedIn"] == true {
        println!(
            "Signed in as {}",
            status
                .pointer("/user/email")
                .and_then(Value::as_str)
                .unwrap_or("Pengby user")
        );
        if let Some(accounts) = status["accounts"].as_array() {
            for a in accounts {
                println!(
                    "{} {} ({})",
                    if a["id"] == status["selectedAccountId"] {
                        "*"
                    } else {
                        " "
                    },
                    a["name"].as_str().unwrap_or(""),
                    a["id"].as_str().unwrap_or("")
                );
            }
        }
    } else {
        println!("Not signed in. Run `pengby login` to use Cloud services.");
    }
    Ok(())
}
pub async fn logout(paths: &super::Paths) -> Result<()> {
    let client = client()?;
    let signed_in = client.config.signed_in();
    if signed_in && client.config.api_key().is_none() {
        super::remote_cloud::stop_connectors(&client, paths, None).await?;
    }
    client.logout().await?;
    println!(
        "{}",
        if signed_in {
            "Signed out of Pengby."
        } else {
            "You were not signed in to Pengby."
        }
    );
    Ok(())
}
/// Whether an `account --rpc` payload changes sign-in state, active account,
/// router selection, what the account pays for, who may serve its models, or
/// Remote Control access rather than reading status.
fn rpc_mutates_control_plane(input: &Value) -> bool {
    match input.get("action").and_then(Value::as_str) {
        Some(
            "login" | "cancel" | "logout" | "select" | "select-router" | "create-workspace"
            | "workspace-start" | "workspace-stop" | "checkout" | "billing-portal" | "extra-usage"
            | "update-privacy",
        ) => true,
        Some("remote-access") => ["change", "approvals"]
            .into_iter()
            .any(|field| input.get(field).is_some_and(Value::is_string)),
        _ => false,
    }
}

/// Desktop's remote access control: whether this computer can be reached
/// from Cloud (`change` absent), and turning that on, off, or back on when
/// Desktop starts (`restore`). Desktop names its chat home as `chatHome`,
/// the project that routes Cloud's requests. `approvals` instead takes this
/// computer out of Yolo, into `auto` or `review`, so access that Yolo holds
/// back goes on.
async fn remote_access(client: &Client, paths: &super::Paths, input: &Value) -> Result<Value> {
    use super::remote_cloud;
    let gateway = || {
        input["chatHome"]
            .as_str()
            .filter(|path| std::path::Path::new(path).is_absolute())
            .map(std::path::PathBuf::from)
            .context("Missing chat home folder")
    };
    if let Some(mode) = input.get("approvals").filter(|mode| mode.is_string()) {
        let mode = serde_json::from_value(mode.clone()).context("Choose Auto or Review")?;
        let access = remote_cloud::resume_host(client, paths, mode).await?;
        return Ok(serde_json::to_value(access)?);
    }
    let access = match input["change"].as_str() {
        None => remote_cloud::host_access(client, paths, input["check"] == true).await?,
        Some("on") => remote_cloud::enable_host(client, paths, &gateway()?).await?,
        Some("off") => remote_cloud::disable_host(client, paths).await?,
        Some("restore") => remote_cloud::restore_host(client, paths, &gateway()?).await?,
        Some(other) => bail!("Unknown remote access change {other}"),
    };
    Ok(serde_json::to_value(access)?)
}
fn id(input: &Value) -> Result<&str> {
    let id = input["id"].as_str().context("Missing resource id")?;
    uuid::Uuid::parse_str(id).context("Invalid resource id")?;
    Ok(id)
}

pub(super) async fn list_all(client: &Client, path: &str) -> Result<Value> {
    let mut items = Vec::new();
    let mut next = path.to_owned();
    let mut seen = std::collections::HashSet::new();
    loop {
        let page = client.request(Method::GET, &next, None).await?;
        items.extend(
            page["items"]
                .as_array()
                .context("Invalid Cloud list response")?
                .iter()
                .cloned(),
        );
        let Some(cursor) = page["nextCursor"].as_str() else {
            break;
        };
        // The Cloud API uses UUID cursors. Validate before adding one to an authenticated URL.
        uuid::Uuid::parse_str(cursor).context("Invalid Cloud pagination cursor")?;
        anyhow::ensure!(
            seen.insert(cursor.to_owned()),
            "Cloud pagination cursor repeated"
        );
        next = format!(
            "{path}{}cursor={cursor}",
            if path.contains('?') { '&' } else { '?' }
        );
    }
    Ok(json!({"items":items,"nextCursor":null}))
}
/// A plan's or a pack's code as Cloud's price list writes it ("pass_plus").
fn product_code(input: &Value, key: &str) -> Result<String> {
    input[key]
        .as_str()
        .filter(|code| {
            (1..=64).contains(&code.len())
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .map(str::to_owned)
        .context("Choose a plan or a credit pack")
}

/// The body of `POST /billing/checkout` for a plan, a credit pack or the
/// free trial, bought for `account` (Cloud's own choice when there is none).
fn checkout_request(input: &Value, account: Option<String>) -> Result<Value> {
    let mut body = match input["kind"].as_str() {
        Some("subscription") => {
            let interval = match input["interval"].as_str() {
                None | Some("month") => "month",
                Some("year") => "year",
                Some(_) => bail!("Plans are billed by the month or the year"),
            };
            let mut body = json!({
                "kind": "subscription",
                "planCode": product_code(input, "planCode")?,
                "interval": interval,
            });
            if !input["seats"].is_null() {
                let seats = input["seats"]
                    .as_u64()
                    .filter(|seats| (1..=10_000).contains(seats))
                    .context("Choose how many seats the plan has")?;
                body["seats"] = json!(seats);
            }
            body
        }
        Some("topup") => {
            json!({"kind": "topup", "topupCode": product_code(input, "topupCode")?})
        }
        Some("trial") => json!({"kind": "trial"}),
        _ => bail!("Choose what to buy"),
    };
    if let Some(account) = account {
        body["accountId"] = json!(account);
    }
    Ok(body)
}

/// Cloud never lets an API key buy, change a plan or set who serves the
/// account's models, whatever its scopes: say so before asking it.
fn needs_sign_in(client: &Client) -> Result<()> {
    anyhow::ensure!(
        client.config.api_key().is_none(),
        "An API key can't change billing or privacy settings. Unset PENGBY_API_KEY and sign in to Pengby, or change them on the web."
    );
    Ok(())
}

/// The `accountId` filter of a Cloud request about `account`; none leaves the
/// choice to Cloud.
fn account_query(account: Option<String>) -> String {
    account
        .map(|id| format!("?accountId={id}"))
        .unwrap_or_default()
}

/// The account a change to billing or privacy is for. A client showing one
/// account names it as `expectedAccountId`, and when another has become the
/// active one since (a switch, or a sign-in as somebody else in a terminal)
/// nothing is sent to Cloud. The change then names the account it was checked
/// against, so one more switch on the way cannot move it either. Without an
/// expectation it is the selected account, and Cloud's own choice when none is.
async fn assert_expected_account(client: &Client, input: &Value) -> Result<Option<String>> {
    let selected = client.config.selected_account();
    let expected = match &input["expectedAccountId"] {
        Value::Null => return Ok(selected),
        expected => expected
            .as_str()
            .filter(|id| uuid::Uuid::parse_str(id).is_ok())
            .context("Invalid expected account id")?,
    };
    let active = match selected {
        Some(saved) => saved,
        // A sign-in starts with nothing selected, so only Cloud can say whose
        // account is active now.
        None => {
            let status = client.status().await?;
            ["selectedAccountId", "defaultAccountId"]
                .into_iter()
                .find_map(|key| status[key].as_str())
                .unwrap_or_default()
                .to_owned()
        }
    };
    anyhow::ensure!(
        active == expected,
        "The active account changed. Refresh and try again."
    );
    Ok(Some(active))
}

/// `result`, with Cloud's word for a member whose role does not allow this
/// ("role builder is not sufficient (requires billing)") said as who can.
fn by_role(
    result: haarness_account::Result<Value>,
    who: &'static str,
) -> haarness_account::Result<Value> {
    result.map_err(|error| match error {
        haarness_account::Error::Api {
            status: 403,
            message,
        } if message.starts_with("role ") => haarness_account::Error::Api {
            status: 403,
            message: who.into(),
        },
        error => error,
    })
}
const BUYERS: &str = "Only the team's owner or a billing member can change its plan and credits.";
const PRIVACY_EDITORS: &str = "Only an owner or admin of the team can change these settings.";

pub async fn rpc(client: &Client, input: Value) -> Result<Value> {
    let action = input["action"].as_str().unwrap_or("status");
    let query = account_query(client.config.selected_account());
    Ok(match action {
        "status" => client.status().await?,
        "routers" => client.routers().await?,
        "select-router" => client.select_router(id(&input)?).await?,
        "billing-summary" => serde_json::to_value(client.billing_summary().await?)?,
        // Desktop opens another computer through Cloud's relay with the
        // current short-lived sign-in, and keeps it in memory only. It gets
        // one that stays valid at least five more minutes (so a connection
        // opened with it has time before Cloud ends it), and a token Cloud
        // refused comes back as `rejected` and is renewed first. Cloud mints
        // no short-lived credential from an API key, so with PENGBY_API_KEY
        // set this is the key itself, without an expiry.
        "remote-auth" => {
            let (token, expires) = client
                .bearer_until(
                    input["rejected"].as_str(),
                    chrono::Duration::minutes(5),
                )
                .await?;
            json!({"token":token,"apiUrl":client.config.api_url,"expiresAt":expires})
        }
        "logout" => {
            client.logout().await?;
            json!({"loggedIn":false})
        }
        "select" => {
            client.select_account(id(&input)?).await?;
            client.status().await?
        }
        "agents" | "workspaces" => {
            let resource = if action == "agents" {
                "cloud-agents"
            } else {
                "workspaces"
            };
            list_all(client, &format!("api/v1/{resource}{query}")).await?
        }
        "create-workspace" => {
            client
                .request(
                    Method::POST,
                    "api/v1/workspaces",
                    Some(json!({"accountId":client.config.selected_account(),"cloudAgentId":if input["id"].is_null() { None } else { Some(id(&input)?) },"title":input["name"],"configuration":input["configuration"]})),
                )
                .await?
        }
        "workspace" => {
            client
                .request(
                    Method::GET,
                    &format!("api/v1/workspaces/{}", id(&input)?),
                    None,
                )
                .await?
        }
        "workspace-attach" | "workspace-start" | "workspace-stop" => {
            let action = action.strip_prefix("workspace-").unwrap_or(action);
            client
                .request(
                    Method::POST,
                    &format!("api/v1/workspaces/{}/{action}", id(&input)?),
                    Some(json!({})),
                )
                .await?
        }
        "billing" => {
            client
                .request(Method::GET, &format!("api/v1/billing/wallet{query}"), None)
                .await?
        }
        "usage" => {
            client
                .request(Method::GET, &format!("api/v1/billing/usage{query}"), None)
                .await?
        }
        // The price list is public: Desktop shows it before anybody signs in.
        "plans" => client.public("api/v1/billing/plans").await?,
        // `request` names each purchase with an idempotency key of its own and
        // repeats it with a renewed sign-in, so a retry never buys twice.
        "checkout" => {
            needs_sign_in(client)?;
            let account = assert_expected_account(client, &input).await?;
            let body = checkout_request(&input, account)?;
            let session = by_role(
                client
                    .request(Method::POST, "api/v1/billing/checkout", Some(body))
                    .await,
                BUYERS,
            )?;
            let page = session["checkoutUrl"].as_str().unwrap_or_default();
            json!({"url": client.config.payment_page(page)?})
        }
        "billing-portal" => {
            needs_sign_in(client)?;
            let query = account_query(assert_expected_account(client, &input).await?);
            let session = by_role(
                client
                    .request(
                        Method::POST,
                        &format!("api/v1/billing/portal{query}"),
                        Some(json!({})),
                    )
                    .await,
                BUYERS,
            )
            .map_err(|error| match error {
                // Stripe knows an account from its first checkout on.
                haarness_account::Error::Api { status: 404, .. } => {
                    anyhow::anyhow!("There is nothing to manage yet: this account has not bought anything.")
                }
                error => error.into(),
            })?;
            let page = session["portalUrl"].as_str().unwrap_or_default();
            json!({"url": client.config.payment_page(page)?})
        }
        "extra-usage" => {
            needs_sign_in(client)?;
            let enabled = input["enabled"]
                .as_bool()
                .context("Say whether Extra usage is on")?;
            let query = account_query(assert_expected_account(client, &input).await?);
            by_role(
                client
                    .request(
                        Method::PATCH,
                        &format!("api/v1/billing/wallet{query}"),
                        Some(json!({"overageOptIn": enabled})),
                    )
                    .await,
                BUYERS,
            )?
        }
        "privacy" => {
            needs_sign_in(client)?;
            client
                .request(Method::GET, &format!("api/v1/account/privacy{query}"), None)
                .await?
        }
        "update-privacy" => {
            needs_sign_in(client)?;
            let mut change = json!({});
            match input["regionPolicy"].as_str() {
                Some(policy @ ("us_eu" | "global")) => change["regionPolicy"] = json!(policy),
                Some(_) => bail!("Choose Standard or Global"),
                None => {}
            }
            if let Some(allow) = input["allowTraining"].as_bool() {
                change["allowTraining"] = json!(allow);
            }
            if change == json!({}) {
                bail!("Choose a privacy setting to change");
            }
            let query = account_query(assert_expected_account(client, &input).await?);
            by_role(
                client
                    .request(
                        Method::PATCH,
                        &format!("api/v1/account/privacy{query}"),
                        Some(change),
                    )
                    .await,
                PRIVACY_EDITORS,
            )?
        }
        "web" => {
            let page = match input["page"].as_str() {
                Some("billing" | "topup") => "app/billing",
                Some("pass") => "pass",
                Some("privacy") => "app/settings/privacy",
                Some("terms") => "terms",
                Some("usage") => "app/billing/usage",
                Some("agents") => "app/agents",
                Some("workspaces") => "app/workspaces",
                // `trial`: the web's trial entry, Home with the trial button in
                // view, one press from the card step (Billing has it below the
                // fold).
                _ => "app",
            };
            {
                let base = client.config.web_origin()?;
                let mut url = base.join(&if input["page"] == "workspace-settings" { format!("app/workspaces/{}/settings", id(&input)?) } else {page.to_owned()})?;
                if input["page"] == "trial" {
                    url.query_pairs_mut().append_pair("trial", "start");
                }
                if matches!(input["page"].as_str(), Some("billing" | "topup" | "usage" | "trial" | "privacy")) {
                    if let Some(account) = client.config.selected_account() {
                        url.query_pairs_mut().append_pair("accountId", &account);
                    }
                }
                if input["page"] == "topup" { url.set_fragment(Some("top-up")); }
                json!({"url":url.to_string()})
            }
        }
        _ => bail!("Unknown account action"),
    })
}
/// `usage`: as for [`login`].
pub async fn cloud(args: &CloudArgs, usage: (&std::path::Path, &std::path::Path)) -> Result<()> {
    let client = client()?;
    match &args.command {
        CloudCommand::Login(args) => return login(args, usage).await,
        CloudCommand::Agent { command } => {
            let value = match command {
                AgentCommand::List { .. } => rpc(&client, json!({"action":"agents"})).await?,
                AgentCommand::Show { id: agent } => {
                    client
                        .request(
                            Method::GET,
                            &format!("api/v1/cloud-agents/{}", id(&json!({"id":agent}))?),
                            None,
                        )
                        .await?
                }
                AgentCommand::Create { file } => {
                    let mut value: Value =
                        serde_json::from_slice(&std::fs::read(file).context("Read agent JSON")?)?;
                    if value.get("accountId").is_none() {
                        value["accountId"] = json!(client.config.selected_account());
                    }
                    client
                        .request(Method::POST, "api/v1/cloud-agents", Some(value))
                        .await?
                }
                AgentCommand::Update { id: agent, file } => {
                    client
                        .request(
                            Method::PUT,
                            &format!("api/v1/cloud-agents/{}", id(&json!({"id":agent}))?),
                            Some(serde_json::from_slice(&std::fs::read(file)?)?),
                        )
                        .await?
                }
                AgentCommand::Delete { id: agent } => {
                    client
                        .request(
                            Method::DELETE,
                            &format!("api/v1/cloud-agents/{}", id(&json!({"id":agent}))?),
                            None,
                        )
                        .await?
                }
            };
            if matches!(command, AgentCommand::List { json: false }) {
                print_list(
                    &value,
                    "name",
                    false,
                    "No cloud agents yet. Save one from a workspace with `pengby cloud workspace save-agent`, or create one with `pengby cloud agent create --file agent.json`.",
                );
            } else {
                println!("{value}");
            }
        }
        CloudCommand::Workspace { command } => workspace(&client, command).await?,
    }
    Ok(())
}

async fn workspace(client: &Client, command: &WorkspaceCommand) -> Result<()> {
    let path = |workspace: &str| -> Result<String> {
        Ok(format!(
            "api/v1/workspaces/{}",
            id(&json!({"id":workspace}))?
        ))
    };
    match command {
        WorkspaceCommand::List {
            json: as_json,
            agent,
        } => {
            let mut path = format!(
                "api/v1/workspaces?accountId={}",
                client.config.selected_account().unwrap_or_default()
            );
            if let Some(agent) = agent {
                write!(path, "&cloudAgentId={}", id(&json!({"id":agent}))?)?;
            }
            // Omitting accountId selects the signed-in personal account.
            if client.config.selected_account().is_none() {
                path = path.replace("?accountId=", "?");
            }
            let value = list_all(client, &path).await?;
            if *as_json {
                println!("{value}");
            } else {
                print_list(
                    &value,
                    "title",
                    true,
                    &no_workspaces_hint(client.config.web_origin().ok()),
                );
            }
        }
        WorkspaceCommand::Create {
            name,
            agent,
            title,
            repo,
            file,
            stopped,
            json: as_json,
        } => {
            let mut body: Value = if let Some(file) = file {
                serde_json::from_slice(&std::fs::read(file)?)?
            } else {
                json!({})
            };
            if !body.is_object() {
                bail!("Workspace file must contain a JSON object");
            }
            if let Some(agent) = agent {
                body["cloudAgentId"] = json!(id(&json!({"id":agent}))?);
            }
            if let Some(title) = title.as_ref().or(name.as_ref()) {
                body["title"] = json!(title);
            }
            if let Some(url) = repo.as_deref().filter(|url| !url.is_empty()) {
                if !body["configuration"].is_object() {
                    body["configuration"] = json!({});
                }
                body["configuration"]["repository"] = json!({"kind":"git","url":url});
            }
            if *stopped {
                body["start"] = json!(false);
            }
            if body.get("accountId").is_none() {
                body["accountId"] = json!(client.config.selected_account());
            }
            let value = client
                .request(Method::POST, "api/v1/workspaces", Some(body))
                .await?;
            if *as_json {
                println!("{value}");
            } else {
                println!(
                    "Workspace {} created. Use `pengby cloud workspace list`, then `pengby cloud workspace attach <id>`.",
                    value["workspace"]["id"].as_str().unwrap_or("")
                );
            }
        }
        WorkspaceCommand::Show { id } => println!(
            "{}",
            rpc(client, json!({"action":"workspace","id":id})).await?
        ),
        WorkspaceCommand::Rename { id, title } => {
            println!(
                "{}",
                client
                    .request(Method::PATCH, &path(id)?, Some(json!({"title":title})))
                    .await?
            );
        }
        WorkspaceCommand::Update { id, file } => {
            let body: Value = serde_json::from_slice(&std::fs::read(file)?)?;
            println!(
                "{}",
                client
                    .request(Method::PATCH, &path(id)?, Some(body))
                    .await?
            );
        }
        WorkspaceCommand::SaveAgent {
            id,
            name,
            version,
            include_environment,
        } => {
            println!("{}", client.request(Method::POST, &format!("{}/save-agent", path(id)?), Some(json!({"name":name,"version":version,"includeEnvironment":include_environment}))).await?);
        }
        WorkspaceCommand::Start { id } | WorkspaceCommand::Stop { id } => {
            let action = if matches!(command, WorkspaceCommand::Start { .. }) {
                "start"
            } else {
                "stop"
            };
            rpc(
                client,
                json!({"action":format!("workspace-{action}"),"id":id}),
            )
            .await?;
            println!("Workspace {action} requested.");
        }
        WorkspaceCommand::Delete { id } => {
            client.request(Method::DELETE, &path(id)?, None).await?;
            println!("Workspace delete requested.");
        }
        WorkspaceCommand::Attach { id } => attach(client.clone(), id).await?,
    }
    Ok(())
}

async fn attach(client: Client, id: &str) -> Result<()> {
    super::require_terminal()?;
    let action = "workspace-attach";
    let value = rpc(&client, json!({"action":action,"id":id})).await?;
    let url = value["gatewayUrl"]
        .as_str()
        .context("Missing gateway URL")?;
    haarness_account::safe_url(url)?;
    let token = value["ticket"]
        .as_str()
        .context("Missing workspace ticket")?;
    let endpoint = std::sync::Arc::new(std::sync::RwLock::new(
        haarness_tui::api::EndpointCredentials::new(url, token),
    ));
    let shared = endpoint.clone();
    let id = id.to_owned();
    let renew = tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            if let Ok(v) = rpc(&client, json!({"action":action,"id":id})).await {
                if let (Some(url), Some(token)) = (v["gatewayUrl"].as_str(), v["ticket"].as_str()) {
                    if haarness_account::safe_url(url).is_ok() {
                        *shared
                            .write()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            haarness_tui::api::EndpointCredentials::new(url, token);
                    }
                }
            }
        }
    });
    let resolver = std::sync::Arc::new(move || {
        Some(
            endpoint
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
    });
    let result = haarness_tui::resume_attached_with_resolver(url, token, resolver).await;
    renew.abort();
    result?;
    Ok(())
}

/// Blank workspaces need no agent, and Home starts one from a prompt.
fn no_workspaces_hint(web_origin: Option<reqwest::Url>) -> String {
    let home = web_origin
        .and_then(|origin| origin.join("app").ok())
        .map(|home| format!(", or from Home at {home}"))
        .unwrap_or_default();
    format!("No cloud workspaces yet. Create one with `pengby cloud workspace create`{home}.")
}

fn print_list(value: &Value, label: &str, workspace: bool, empty: &str) {
    if let Some(items) = value["items"].as_array() {
        for item in items {
            println!(
                "{}  {}  {}",
                item["id"].as_str().unwrap_or(""),
                item[label].as_str().unwrap_or(""),
                if workspace {
                    item["observedState"].as_str().unwrap_or("")
                } else {
                    "template"
                }
            );
        }
        if items.is_empty() {
            println!("{empty}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// Signing in to a new account says what it needs before Cloud models
    /// answer; an account that can pay hears that Cloud is ready.
    #[test]
    fn signing_in_to_a_new_account_says_where_to_start() {
        let summary = |fields: Value| -> haarness_account::billing::Summary {
            let mut base = json!({
                "accountId": "a", "accountName": "Sam", "plan": "No plan", "subscriptionStatus": null,
                "accountStatus": "active", "includedCredits": "0.000000", "purchasedCredits": "0.000000",
                "heldCredits": "0", "cloudUnits": "0.00", "cloudUnitsHeld": "0.00", "cancelAtPeriodEnd": false,
                "overageOptIn": false, "billingUrl": "https://pengby.com/app/billing?accountId=a",
                "usageUrl": "https://pengby.com/app/billing/usage?accountId=a", "trialAvailable": true,
            });
            for (key, value) in fields.as_object().unwrap() {
                base[key] = value.clone();
            }
            serde_json::from_value(base).unwrap()
        };
        assert_eq!(
            signed_in_line("sam@example.com", Some(&summary(json!({})))),
            "Signed in as sam@example.com. This account has no Pengby Cloud credits yet: start \
             the free trial or choose a plan at https://pengby.com/app/billing?accountId=a"
        );
        assert_eq!(
            signed_in_line(
                "sam@example.com",
                Some(&summary(json!({"trialAvailable": false})))
            ),
            "Signed in as sam@example.com. This account has no Pengby Cloud credits: choose a \
             plan at https://pengby.com/app/billing?accountId=a"
        );
        // A person's own new account starts with free starter credits.
        assert_eq!(
            signed_in_line(
                "sam@example.com",
                Some(&summary(json!({
                    "purchasedCredits": "1000.000000", "purchasedIsStarter": true, "purchasedPays": true,
                })))
            ),
            "Signed in as sam@example.com. Pengby Cloud is ready, with 1,000 free starter \
             credits. Run pengby in a project folder to start."
        );
        for (trial, advice) in [
            (true, "start the free trial, add credits or choose a plan"),
            (false, "add credits or choose a plan"),
        ] {
            assert_eq!(
                signed_in_line(
                    "sam@example.com",
                    Some(&summary(
                        json!({"purchasedIsStarter": true, "trialAvailable": trial})
                    ))
                ),
                format!(
                    "Signed in as sam@example.com. This account's free starter credits are used \
                     up: {advice} at https://pengby.com/app/billing?accountId=a"
                )
            );
        }
        for ready in [
            Some(summary(
                json!({"plan": "pro", "includedCredits": "8000.000000"}),
            )),
            Some(summary(json!({
                "plan": "pro", "includedCredits": "8000.000000", "purchasedCredits": "1000.000000",
                "purchasedIsStarter": true,
            }))),
            None,
        ] {
            assert_eq!(
                signed_in_line("sam@example.com", ready.as_ref()),
                "Signed in as sam@example.com. Pengby Cloud is ready. Run pengby in a project \
                 folder to start."
            );
        }
    }

    /// Desktop's "Start free trial" opens the web's trial entry (Home, with
    /// the trial button in view and one press from the card step), for the
    /// account Desktop shows, as its Billing links do.
    #[tokio::test]
    async fn the_trial_link_opens_the_trial_entry_for_the_account_shown() {
        let dir =
            std::env::temp_dir().join(format!("haarness-trial-link-{}", uuid::Uuid::now_v7()));
        let config = Config::new("https://cloud.example.com", dir.clone(), "haarness-cli").unwrap();
        let client = Client::new(config.clone()).unwrap();
        let opened = || async {
            let value = rpc(&client, json!({"action":"web","page":"trial"}))
                .await
                .unwrap();
            let url = reqwest::Url::parse(value["url"].as_str().unwrap()).unwrap();
            (url.path().to_owned(), url.query().map(str::to_owned))
        };
        assert_eq!(opened().await, ("/app".into(), Some("trial=start".into())));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("account.json"),
            json!({"apiUrl": config.api_url, "accountId": "a"}).to_string(),
        )
        .unwrap();
        assert_eq!(
            opened().await,
            ("/app".into(), Some("trial=start&accountId=a".into()))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A Cloud that keeps what it was asked, with a client signed in to it
    /// that has `account` selected. Dropping it stops the server.
    struct Billing {
        client: Client,
        asked: std::sync::Arc<std::sync::Mutex<Vec<Asked>>>,
        server: tokio::task::JoinHandle<()>,
        dir: std::path::PathBuf,
    }
    #[derive(Clone, Debug)]
    struct Asked {
        what: String,
        body: Value,
        bearer: Option<String>,
        key: Option<String>,
    }
    impl Billing {
        /// Answers `status` and `reply` to every request.
        async fn answering(status: u16, reply: Value, account: Option<&str>) -> Self {
            Self::serving(account, move |_| (status, reply.clone())).await
        }
        /// Answers each request with the status and body `answer` has for it.
        async fn serving(
            account: Option<&str>,
            answer: impl Fn(&Asked) -> (u16, Value) + Send + Sync + 'static,
        ) -> Self {
            use axum::{Json, Router, extract::Request, http::StatusCode};
            let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = asked.clone();
            let answer = std::sync::Arc::new(answer);
            let app = Router::new().fallback(move |request: Request| {
                let (seen, answer) = (seen.clone(), answer.clone());
                async move {
                    let (parts, body) = request.into_parts();
                    let bytes = axum::body::to_bytes(body, 64 * 1024).await.unwrap();
                    let header = |name: &str| {
                        parts
                            .headers
                            .get(name)
                            .map(|value| value.to_str().unwrap().to_owned())
                    };
                    let asked = Asked {
                        what: format!("{} {}", parts.method, parts.uri),
                        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
                        bearer: header("authorization"),
                        key: header("idempotency-key"),
                    };
                    let (status, reply) = answer(&asked);
                    seen.lock().unwrap().push(asked);
                    (StatusCode::from_u16(status).unwrap(), Json(reply))
                }
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let dir =
                std::env::temp_dir().join(format!("haarness-billing-rpc-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir_all(&dir).unwrap();
            let config = Config::new(&url, dir.clone(), "haarness-cli").unwrap();
            haarness_account::credentials::save(
                &config.path(),
                &haarness_account::Credentials {
                    api_url: url.clone(),
                    access_token: "fixture-access".into(),
                    refresh_token: "fixture-refresh".into(),
                    access_expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
                },
            )
            .unwrap();
            if let Some(account) = account {
                std::fs::write(
                    dir.join("account.json"),
                    json!({"apiUrl": url, "accountId": account}).to_string(),
                )
                .unwrap();
            }
            Self {
                client: Client::new(config).unwrap(),
                asked,
                server,
                dir,
            }
        }
        async fn ask(&self, input: Value) -> Result<Value> {
            rpc(&self.client, input).await
        }
        fn last(&self) -> Asked {
            self.asked.lock().unwrap().last().unwrap().clone()
        }
        /// What was asked since this was last called.
        fn take(&self) -> Vec<Asked> {
            std::mem::take(&mut *self.asked.lock().unwrap())
        }
    }
    impl Drop for Billing {
        fn drop(&mut self) {
            self.server.abort();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
    const SESSION: &str = "https://checkout.stripe.com/c/pay/cs_test_a1#fidkdWxOYHwnPyd1";

    #[tokio::test]
    async fn a_checkout_is_for_the_account_shown_and_returns_stripes_page_whole() {
        let cloud =
            Billing::answering(200, json!({"checkoutUrl": SESSION}), Some("team-account")).await;
        for (input, body) in [
            (
                json!({"kind":"subscription","planCode":"pass_plus"}),
                json!({"kind":"subscription","planCode":"pass_plus","interval":"month"}),
            ),
            (
                json!({"kind":"subscription","planCode":"max","interval":"year"}),
                json!({"kind":"subscription","planCode":"max","interval":"year"}),
            ),
            (
                json!({"kind":"subscription","planCode":"pass_team","seats":3}),
                json!({"kind":"subscription","planCode":"pass_team","interval":"month","seats":3}),
            ),
            (
                json!({"kind":"topup","topupCode":"topup_10"}),
                json!({"kind":"topup","topupCode":"topup_10"}),
            ),
            (json!({"kind":"trial"}), json!({"kind":"trial"})),
        ] {
            let mut input = input;
            input["action"] = json!("checkout");
            let mut body = body;
            body["accountId"] = json!("team-account");
            // Stripe Checkout finds its session by the fragment.
            assert_eq!(cloud.ask(input).await.unwrap(), json!({"url": SESSION}));
            let asked = cloud.last();
            assert_eq!(asked.what, "POST /api/v1/billing/checkout");
            assert_eq!(asked.body, body);
            assert!(asked.bearer.is_some());
        }
        // Each purchase is one of its own.
        let keys: std::collections::HashSet<_> = cloud
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|asked| asked.key.clone().unwrap())
            .collect();
        assert_eq!(keys.len(), 5);

        let asked = cloud.asked.lock().unwrap().len();
        for input in [
            json!({"kind":"subscription"}),
            json!({"kind":"subscription","planCode":"../admin"}),
            json!({"kind":"subscription","planCode":"max","interval":"week"}),
            json!({"kind":"subscription","planCode":"pass_team","seats":0}),
            json!({"kind":"subscription","planCode":"pass_team","seats":"3"}),
            json!({"kind":"topup","topupCode":""}),
            json!({"kind":"payment_method"}),
            json!({}),
        ] {
            let mut input = input;
            input["action"] = json!("checkout");
            assert!(cloud.ask(input.clone()).await.is_err(), "{input}");
        }
        assert_eq!(cloud.asked.lock().unwrap().len(), asked);
    }

    /// Without a selection Cloud picks the person's own account.
    #[tokio::test]
    async fn billing_and_privacy_changes_name_the_selected_account_only_when_there_is_one() {
        let reply = json!({"checkoutUrl": SESSION, "portalUrl": "https://billing.stripe.com/p/session/1", "overageOptIn": true, "regionPolicy": "global", "allowTraining": false});
        for (account, query) in [(None, ""), (Some("a"), "?accountId=a")] {
            let cloud = Billing::answering(200, reply.clone(), account).await;
            for (input, what, body) in [
                (
                    json!({"action":"billing-portal"}),
                    format!("POST /api/v1/billing/portal{query}"),
                    json!({}),
                ),
                (
                    json!({"action":"extra-usage","enabled":true}),
                    format!("PATCH /api/v1/billing/wallet{query}"),
                    json!({"overageOptIn":true}),
                ),
                (
                    json!({"action":"privacy"}),
                    format!("GET /api/v1/account/privacy{query}"),
                    Value::Null,
                ),
                (
                    json!({"action":"update-privacy","regionPolicy":"global"}),
                    format!("PATCH /api/v1/account/privacy{query}"),
                    json!({"regionPolicy":"global"}),
                ),
                (
                    json!({"action":"update-privacy","allowTraining":false}),
                    format!("PATCH /api/v1/account/privacy{query}"),
                    json!({"allowTraining":false}),
                ),
            ] {
                let value = cloud.ask(input.clone()).await.unwrap();
                let asked = cloud.last();
                assert_eq!((asked.what, asked.body), (what, body), "{input}");
                if input["action"] == "billing-portal" {
                    assert_eq!(
                        value,
                        json!({"url": "https://billing.stripe.com/p/session/1"})
                    );
                } else {
                    assert_eq!(value, reply);
                }
            }
            cloud
                .ask(json!({"action":"checkout","kind":"trial"}))
                .await
                .unwrap();
            assert_eq!(
                cloud.last().body.get("accountId").is_some(),
                account.is_some()
            );
            let asked = cloud.asked.lock().unwrap().len();
            for input in [
                json!({"action":"extra-usage"}),
                json!({"action":"extra-usage","enabled":"yes"}),
                json!({"action":"update-privacy"}),
                json!({"action":"update-privacy","regionPolicy":"moon"}),
            ] {
                assert!(cloud.ask(input.clone()).await.is_err(), "{input}");
            }
            assert_eq!(cloud.asked.lock().unwrap().len(), asked);
        }
    }

    const MINE: &str = "00000000-0000-4000-8000-00000000d001";
    const OTHER: &str = "00000000-0000-4000-8000-00000000d002";

    /// Every change of what an account pays for or who serves its models, made
    /// for the account `expected`, with the request it becomes.
    fn changes_for(expected: &Value) -> Vec<(Value, &'static str)> {
        [
            (
                json!({"action":"checkout","kind":"subscription","planCode":"max","interval":"year"}),
                "POST /api/v1/billing/checkout",
            ),
            (
                json!({"action":"checkout","kind":"topup","topupCode":"topup_10"}),
                "POST /api/v1/billing/checkout",
            ),
            (
                json!({"action":"checkout","kind":"trial"}),
                "POST /api/v1/billing/checkout",
            ),
            (
                json!({"action":"billing-portal"}),
                "POST /api/v1/billing/portal",
            ),
            (
                json!({"action":"extra-usage","enabled":true}),
                "PATCH /api/v1/billing/wallet",
            ),
            (
                json!({"action":"update-privacy","allowTraining":true}),
                "PATCH /api/v1/account/privacy",
            ),
        ]
        .into_iter()
        .map(|(mut input, what)| {
            input["expectedAccountId"] = expected.clone();
            (input, what)
        })
        .collect()
    }

    /// Desktop shows one account while a terminal switches to another or signs
    /// in as somebody else: what is pressed there is for the account shown, or
    /// for none.
    #[tokio::test]
    async fn a_change_meant_for_an_account_no_longer_active_is_never_sent() {
        let serving = |saved: Option<&'static str>| {
            Billing::serving(saved, |asked| {
                let reply = if asked.what == "GET /api/v1/me" {
                    json!({"user":{}, "accounts":[{"id": MINE}], "defaultAccountId": MINE})
                } else {
                    json!({"checkoutUrl": SESSION, "portalUrl": "https://billing.stripe.com/p/session/1"})
                };
                (200, reply)
            })
        };
        // The account is the one selected here, or the one Cloud starts a
        // sign-in with, which takes a look at who is signed in.
        for (saved, looks) in [(Some(MINE), vec![]), (None, vec!["GET /api/v1/me"])] {
            let cloud = serving(saved).await;
            for (input, what) in changes_for(&json!(MINE)) {
                cloud.ask(input.clone()).await.unwrap();
                let mut asked = cloud.take();
                let change = asked.pop().unwrap();
                let before: Vec<_> = asked.iter().map(|asked| asked.what.as_str()).collect();
                assert_eq!(before, looks, "{input}");
                // It names the account it was checked against.
                if input["action"] == "checkout" {
                    assert_eq!(
                        (change.what.as_str(), &change.body["accountId"]),
                        (what, &json!(MINE))
                    );
                } else {
                    assert_eq!(change.what, format!("{what}?accountId={MINE}"));
                }
            }
            for (input, _) in changes_for(&json!(OTHER)) {
                assert_eq!(
                    cloud.ask(input.clone()).await.unwrap_err().to_string(),
                    "The active account changed. Refresh and try again."
                );
                let asked = cloud.take();
                let asked: Vec<_> = asked.iter().map(|asked| asked.what.as_str()).collect();
                assert_eq!(asked, looks, "{input}");
            }
            for expected in [json!("team-account"), json!(""), json!(7), json!([MINE])] {
                for (input, _) in changes_for(&expected) {
                    assert!(cloud.ask(input.clone()).await.is_err(), "{input}");
                }
            }
            assert!(cloud.take().is_empty());
        }
        // Signed out meanwhile.
        let cloud = serving(None).await;
        std::fs::remove_file(cloud.client.config.path()).unwrap();
        for (input, _) in changes_for(&json!(MINE)) {
            assert!(cloud.ask(input.clone()).await.is_err(), "{input}");
        }
        assert!(cloud.take().is_empty());
    }

    /// The sign-in may run out on the way to a purchase. The repeat is the
    /// same purchase to Cloud, by its key, and never a second one.
    #[tokio::test]
    async fn a_purchase_repeated_with_a_renewed_sign_in_keeps_its_key() {
        let cloud = Billing::serving(Some(MINE), |asked| {
            if asked.what == "POST /oauth/token" {
                let renewed =
                    json!({"access_token":"renewed","refresh_token":"next","expires_in":3600});
                return (200, renewed);
            }
            if asked.bearer.as_deref() == Some("Bearer renewed") {
                (200, json!({"checkoutUrl": SESSION}))
            } else {
                (
                    401,
                    json!({"error":{"code":"unauthorized","message":"Sign in again"}}),
                )
            }
        })
        .await;
        let page = cloud
            .ask(json!({"action":"checkout","kind":"topup","topupCode":"topup_10"}))
            .await
            .unwrap();
        assert_eq!(page, json!({"url": SESSION}));
        let asked = cloud.take();
        let what: Vec<_> = asked.iter().map(|asked| asked.what.as_str()).collect();
        assert_eq!(
            what,
            [
                "POST /api/v1/billing/checkout",
                "POST /oauth/token",
                "POST /api/v1/billing/checkout",
            ]
        );
        let (first, repeat) = (&asked[0], &asked[2]);
        assert_eq!(first.bearer.as_deref(), Some("Bearer fixture-access"));
        assert_eq!(repeat.bearer.as_deref(), Some("Bearer renewed"));
        assert!(first.key.as_ref().is_some_and(|key| !key.is_empty()));
        assert_eq!(first.key, repeat.key);
        assert_eq!(first.body, repeat.body);
    }

    #[tokio::test]
    async fn plans_are_read_without_a_sign_in() {
        let plans = json!({"plans":[{"code":"pass"}],"topups":[]});
        let cloud = Billing::answering(200, plans.clone(), None).await;
        std::fs::remove_file(cloud.client.config.path()).unwrap();
        assert_eq!(cloud.ask(json!({"action":"plans"})).await.unwrap(), plans);
        let asked = cloud.last();
        assert_eq!(asked.what, "GET /api/v1/billing/plans");
        assert!(asked.bearer.is_none());
    }

    #[tokio::test]
    async fn refused_billing_changes_say_who_can_make_them() {
        let refused = |message: &str| json!({"error":{"code":"x","message":message}});
        let change = || json!({"action":"extra-usage","enabled":true});
        let cloud = Billing::answering(
            403,
            refused("role admin is not sufficient (requires billing)"),
            None,
        )
        .await;
        for input in [
            change(),
            json!({"action":"checkout","kind":"trial"}),
            json!({"action":"billing-portal"}),
        ] {
            assert_eq!(cloud.ask(input).await.unwrap_err().to_string(), BUYERS);
        }
        let privacy = json!({"action":"update-privacy","allowTraining":true});
        assert_eq!(
            cloud.ask(privacy).await.unwrap_err().to_string(),
            PRIVACY_EDITORS
        );
        // Any other refusal keeps Cloud's own words.
        let cloud = Billing::answering(409, refused("already subscribed"), None).await;
        let error = cloud.ask(json!({"action":"checkout","kind":"trial"})).await;
        assert_eq!(error.unwrap_err().to_string(), "already subscribed");
        let cloud = Billing::answering(404, refused("stripe customer not found"), None).await;
        let error = cloud.ask(json!({"action":"billing-portal"})).await;
        assert!(
            error
                .unwrap_err()
                .to_string()
                .starts_with("There is nothing to manage yet")
        );

        // Cloud refuses an API key these whatever its scopes: it is not asked.
        let cloud = Billing::answering(200, json!({}), None).await;
        let config = cloud.client.config.clone();
        let keyed = Client::new(config.with_api_key("hck_fixture".into()).unwrap()).unwrap();
        for input in [
            change(),
            json!({"action":"checkout","kind":"trial"}),
            json!({"action":"billing-portal"}),
            json!({"action":"privacy"}),
            json!({"action":"update-privacy","allowTraining":true}),
        ] {
            let error = rpc(&keyed, input).await.unwrap_err().to_string();
            assert!(
                error.starts_with("An API key can't change billing"),
                "{error}"
            );
        }
        assert!(cloud.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_payment_page_elsewhere_is_never_handed_on() {
        for page in ["https://example.com/pay", "file:///etc/hosts", ""] {
            let reply = json!({"checkoutUrl": page, "portalUrl": page});
            let cloud = Billing::answering(200, reply, None).await;
            for input in [
                json!({"action":"checkout","kind":"trial"}),
                json!({"action":"billing-portal"}),
            ] {
                assert!(cloud.ask(input).await.is_err(), "{page}");
            }
        }
    }

    /// An agent's shell reads billing; only the person changes what is paid.
    #[test]
    fn buying_and_privacy_are_for_the_person_only() {
        for action in [
            "checkout",
            "billing-portal",
            "extra-usage",
            "update-privacy",
        ] {
            assert!(
                rpc_mutates_control_plane(&json!({"action": action})),
                "{action}"
            );
        }
        for action in ["plans", "privacy", "billing", "billing-summary", "usage"] {
            assert!(
                !rpc_mutates_control_plane(&json!({"action": action})),
                "{action}"
            );
        }
    }

    #[tokio::test]
    async fn cloud_lists_follow_pages_and_preserve_account_filters() {
        use axum::{Json, Router, extract::Query, routing::get};
        let cursor = uuid::Uuid::now_v7().to_string();
        let app = Router::new().route(
            "/api/v1/workspaces",
            get(
                move |Query(q): Query<std::collections::HashMap<String, String>>| {
                    let cursor = cursor.clone();
                    async move {
                        assert_eq!(q.get("accountId").map(String::as_str), Some("account"));
                        assert_eq!(q.get("cloudAgentId").map(String::as_str), Some("agent"));
                        Json(if let Some(value) = q.get("cursor") {
                            assert_eq!(value, &cursor);
                            json!({"items":[{"id":"second"}],"nextCursor":null})
                        } else {
                            json!({"items":[{"id":"first"}],"nextCursor":cursor})
                        })
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let dir =
            std::env::temp_dir().join(format!("haarness-cloud-pages-{}", uuid::Uuid::now_v7()));
        let config = Config::new(&url, dir.clone(), "haarness-cli").unwrap();
        haarness_account::credentials::save(
            &config.path(),
            &haarness_account::Credentials {
                api_url: url,
                access_token: "fixture-access".into(),
                refresh_token: "fixture-refresh".into(),
                access_expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            },
        )
        .unwrap();
        let result = list_all(
            &Client::new(config).unwrap(),
            "api/v1/workspaces?accountId=account&cloudAgentId=agent",
        )
        .await;
        server.abort();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(
            result.unwrap(),
            json!({"items":[{"id":"first"},{"id":"second"}],"nextCursor":null})
        );
    }
    #[tokio::test]
    async fn desktop_relay_sign_in_has_headroom_and_renews_a_refused_one() {
        use axum::{Json, Router, routing::post};
        let renewals = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = renewals.clone();
        let app = Router::new().route(
            "/oauth/token",
            post(move || {
                let count = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                async move {
                    Json(json!({"access_token":format!("renewed-{count}"),"refresh_token":format!("refresh-{count}"),"expires_in":600}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let dir =
            std::env::temp_dir().join(format!("haarness-relay-auth-{}", uuid::Uuid::now_v7()));
        let config = Config::new(&url, dir.clone(), "haarness-cli").unwrap();
        haarness_account::credentials::save(
            &config.path(),
            &haarness_account::Credentials {
                api_url: url.clone(),
                access_token: "fixture-access".into(),
                refresh_token: "fixture-refresh".into(),
                access_expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
            },
        )
        .unwrap();
        let config_path = config.path();
        let client = Client::new(config).unwrap();
        let current = rpc(&client, json!({"action":"remote-auth"})).await.unwrap();
        let renewed = rpc(
            &client,
            json!({"action":"remote-auth","rejected":"fixture-access"}),
        )
        .await
        .unwrap();
        assert_eq!(current["token"], "fixture-access");
        assert_eq!(current["apiUrl"], url);
        assert!(current["expiresAt"].as_str().is_some());
        assert_eq!(renewed["token"], "renewed-1");
        assert_eq!(renewals.load(std::sync::atomic::Ordering::SeqCst), 1);
        // One that would expire within five minutes is renewed before Desktop gets it.
        haarness_account::credentials::save(
            &config_path,
            &haarness_account::Credentials {
                api_url: url.clone(),
                access_token: "almost-expired".into(),
                refresh_token: "refresh-1".into(),
                access_expires_at: chrono::Utc::now() + chrono::Duration::minutes(3),
            },
        )
        .unwrap();
        let fresh = rpc(&client, json!({"action":"remote-auth"})).await.unwrap();
        assert_eq!(fresh["token"], "renewed-2");
        let expires: chrono::DateTime<chrono::Utc> =
            serde_json::from_value(fresh["expiresAt"].clone()).unwrap();
        assert!(expires > chrono::Utc::now() + chrono::Duration::minutes(9));
        server.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn cloud_workspace_commands_and_the_former_session_name() {
        let args = crate::Cli::try_parse_from([
            "haarness",
            "cloud",
            "workspace",
            "create",
            "--agent",
            "template-id",
            "--title",
            "Independent work",
            "--json",
        ])
        .unwrap();
        assert!(matches!(
            args.command,
            Some(crate::Command::Cloud(CloudArgs {
                command: CloudCommand::Workspace {
                    command: WorkspaceCommand::Create { json: true, .. }
                }
            }))
        ));
        assert!(crate::Cli::try_parse_from(["haarness", "cloud", "workspace", "create"]).is_ok());
        // The former workspace commands' title and repository still parse.
        assert!(matches!(
            crate::Cli::try_parse_from([
                "haarness",
                "cloud",
                "workspace",
                "create",
                "Parser fix",
                "--repo",
                "https://example.test/repo.git"
            ])
            .unwrap()
            .command,
            Some(crate::Command::Cloud(CloudArgs {
                command: CloudCommand::Workspace {
                    command: WorkspaceCommand::Create {
                        name: Some(_),
                        repo: Some(_),
                        ..
                    }
                }
            }))
        ));
        assert!(
            crate::Cli::try_parse_from([
                "haarness",
                "cloud",
                "workspace",
                "create",
                "--file",
                "workspace.json",
                "--stopped"
            ])
            .is_ok()
        );
        assert!(
            crate::Cli::try_parse_from([
                "haarness",
                "cloud",
                "workspace",
                "update",
                "workspace-id",
                "--file",
                "settings.json"
            ])
            .is_ok()
        );
        for command in [
            &["rename", "workspace-id", "New title"][..],
            &["delete", "workspace-id"],
            &["show", "workspace-id"],
            &["attach", "workspace-id"],
            &["list", "--agent", "template-id"],
        ] {
            let args = [&["haarness", "cloud", "workspace"][..], command].concat();
            assert!(crate::Cli::try_parse_from(args).is_ok(), "{command:?}");
        }
        assert!(
            crate::Cli::try_parse_from([
                "haarness",
                "cloud",
                "agent",
                "create",
                "--file",
                "agent.json"
            ])
            .is_ok()
        );
        // Scripts written before the rename keep working, and help no longer
        // offers the old name.
        assert!(matches!(
            crate::Cli::try_parse_from(["haarness", "cloud", "session", "list"])
                .unwrap()
                .command,
            Some(crate::Command::Cloud(CloudArgs {
                command: CloudCommand::Workspace {
                    command: WorkspaceCommand::List { .. }
                }
            }))
        ));
        let help = <crate::Cli as clap::CommandFactory>::command()
            .find_subcommand_mut("cloud")
            .unwrap()
            .render_help()
            .to_string();
        assert!(help.contains("workspace"));
        assert!(!help.to_lowercase().contains("session"), "{help}");
    }
    #[test]
    fn an_empty_workspace_list_points_at_creating_one() {
        assert_eq!(
            no_workspaces_hint(Some("https://cloud.example.test/".parse().unwrap())),
            "No cloud workspaces yet. Create one with `pengby cloud workspace create`, or from Home at https://cloud.example.test/app."
        );
        assert!(!no_workspaces_hint(None).contains("agent"));
    }
    #[test]
    fn identifiers_cannot_change_the_cloud_api_path() {
        assert!(id(&json!({"id":"../../api-keys"})).is_err());
        assert!(id(&json!({"id":uuid::Uuid::now_v7().to_string()})).is_ok());
    }
}
