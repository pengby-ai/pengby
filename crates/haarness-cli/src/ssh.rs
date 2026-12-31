//! `pengby ssh`: Pengby on another computer, reached over SSH.
//!
//! One `ssh` finds the folder's server there or starts it (see [`remote`]); a second one keeps a port of this
//! computer leading to it. Both are the person's own OpenSSH with their own configuration, keys and known hosts.
//! With a terminal the terminal UI opens over the tunnel. With `--json` the command holds the tunnel for another
//! program, says on standard output how it goes, and ends when its standard input does, so a tunnel does not outlive
//! the program that asked for it.

mod client;
mod hosts;
mod remote;
mod target;

use crate::reconnect::{Backoff, Link as Attempt, Pacing};
use anyhow::{Result, anyhow, ensure};
use clap::Args;
use client::{READY, Ssh, last_line, refusal, shell_arguments, tunnel_arguments};
use remote::{Said, Server};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal as _, Write as _},
    net::{Ipv4Addr, TcpListener},
    path::Path,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use target::Target;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use uuid::Uuid;

/// Finding or starting the server there: the sign-in, then a first start on a slow disk.
const PREPARE_WAIT: Duration = Duration::from_secs(90);
/// The same when Pengby is downloaded there first.
const INSTALL_WAIT: Duration = Duration::from_secs(15 * 60);
const TUNNEL_WAIT: Duration = Duration::from_secs(45);
const ANSWER_WAIT: Duration = Duration::from_secs(15);
/// How often the server is asked whether it still runs. `ssh` itself notices a connection that is gone.
const HEALTH_EVERY: Duration = Duration::from_secs(10);
const HEALTH_AGAIN: Duration = Duration::from_secs(2);
/// Keys that worked and then do not (an agent that locked itself) are tried again, but not so often that the other
/// computer takes it for an attack.
const AUTH_AGAIN: Duration = Duration::from_secs(30);
/// More than the other computer has to say.
const MOST_OUTPUT: u64 = 1024 * 1024;

#[derive(Debug, Clone, Args)]
pub struct SshArgs {
    /// The computer: a Host from ~/.ssh/config, a host name, or user@host, with :port when it is not the usual one.
    /// --workspace is the folder there (default: your home folder on it).
    #[arg(required_unless_present = "hosts")]
    target: Option<String>,
    /// List the computers ~/.ssh/config names.
    #[arg(long, conflicts_with = "target")]
    hosts: bool,
    /// Install Pengby on that computer if it has none.
    #[arg(long, conflicts_with = "hosts")]
    install: bool,
    /// Print JSON. With a computer: keep the connection open without the terminal UI and print its state as lines of
    /// JSON, until standard input ends.
    #[arg(long)]
    json: bool,
}

impl SshArgs {
    /// Whether it opens a connection, which gives whoever runs it Pengby on that computer.
    pub(crate) const fn connects(&self) -> bool {
        !self.hosts
    }
}

/// The options of the command line that say what opens.
pub(crate) struct Launch<'a> {
    pub(crate) workspace: &'a Path,
    pub(crate) without_project_config: bool,
    pub(crate) approvals: Option<haarness_protocol::ApprovalMode>,
    pub(crate) thread: Option<Uuid>,
    pub(crate) continue_last: bool,
}

/// Why there is no connection, in the words a client goes by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Code {
    NotInstalled,
    Unreachable,
    Auth,
    HostKey,
    NoFolder,
    InvalidTarget,
    NoSsh,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Failure {
    code: Code,
    message: String,
}

impl Failure {
    fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn line(&self) -> Value {
        let mut line = json!({"state": "failed", "code": self.code, "message": self.message});
        if self.code == Code::NotInstalled {
            line["install"] = remote::install_command().into();
        }
        line
    }

    /// Whether trying again by itself could help once a connection had worked.
    const fn passes(&self) -> bool {
        matches!(self.code, Code::Unreachable | Code::Auth | Code::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Step {
    Check,
    Install,
    Start,
    Tunnel,
}

/// How a connection goes.
enum Event<'a> {
    Connecting(Step),
    Connected(&'a Endpoint),
    Reconnecting { attempt: u32, message: &'a str },
}

/// Where the server is reached on this computer.
#[derive(Clone)]
struct Endpoint {
    url: String,
    token: String,
    workspace: String,
    version: String,
}

pub(crate) async fn run(args: &SshArgs, launch: Launch<'_>) -> Result<()> {
    if args.hosts {
        return print_hosts(args.json);
    }
    let said = args.target.as_deref().unwrap_or_default();
    let target = Target::parse(said).map_err(|message| Failure::new(Code::InvalidTarget, message));
    let connection = target.map(|target| Connection {
        target,
        request: request(args, &launch),
    });
    if args.json {
        return hold_for_client(connection).await;
    }
    let connection = connection.map_err(|failure| anyhow!(failure.message))?;
    open_terminal_ui(connection, &launch).await
}

fn request(args: &SshArgs, launch: &Launch<'_>) -> remote::Request {
    remote::Request {
        folder: launch.workspace.to_string_lossy().into_owned(),
        below_home: haarness_protocol::home_dir().and_then(|home| {
            let below = launch.workspace.strip_prefix(home).ok()?;
            Some(below.to_str()?.to_owned())
        }),
        install: args.install,
        without_project_config: launch.without_project_config,
    }
}

fn print_hosts(as_json: bool) -> Result<()> {
    let hosts = haarness_protocol::home_dir().map_or_else(Vec::new, |home| hosts::known(&home));
    if as_json {
        println!("{}", serde_json::to_string(&hosts)?);
    } else if hosts.is_empty() {
        println!("~/.ssh/config names no computers. Connect with `pengby ssh user@host`.");
    } else {
        for host in hosts {
            let place = host.hostname.unwrap_or_else(|| host.alias.clone());
            let user = host
                .user
                .map_or_else(String::new, |user| format!("{user}@"));
            let port = host
                .port
                .map_or_else(String::new, |port| format!(":{port}"));
            println!("{}\t{user}{place}{port}", host.alias);
        }
    }
    Ok(())
}

/// `--json`: the tunnel for as long as standard input stays open.
async fn hold_for_client(connection: Result<Connection, Failure>) -> Result<()> {
    let gone = tokio_util::sync::CancellationToken::new();
    let say = |line: Value| {
        let mut output = io::stdout().lock();
        // Nobody reads on: the program that asked is gone.
        if writeln!(output, "{line}")
            .and_then(|()| output.flush())
            .is_err()
        {
            gone.cancel();
        }
    };
    let connection = match connection {
        Ok(connection) => connection,
        Err(failure) => {
            say(failure.line());
            return Err(anyhow!(failure.message));
        }
    };
    let host = connection.target.said.clone();
    let tell = |event: Event<'_>| {
        say(match event {
            Event::Connecting(step) => json!({"state": "connecting", "step": step}),
            Event::Connected(endpoint) => json!({
                "state": "connected",
                "url": endpoint.url,
                "token": endpoint.token,
                "workspace": endpoint.workspace,
                "version": endpoint.version,
                "host": host,
            }),
            Event::Reconnecting { attempt, message } => {
                json!({"state": "reconnecting", "attempt": attempt, "message": message})
            }
        });
    };
    let held = async {
        let tunnel = match connection.open(None, &tell).await {
            Ok(tunnel) => tunnel,
            Err(failure) => return failure,
        };
        tell(Event::Connected(&tunnel.endpoint));
        connection.keep(tunnel, &tell).await
    };
    tokio::select! {
        failure = held => {
            say(failure.line());
            Err(anyhow!(failure.message))
        }
        () = stopped() => Ok(()),
        () = input_ended() => Ok(()),
        () = gone.cancelled() => Ok(()),
    }
}

/// The terminal UI on the other computer's server.
async fn open_terminal_ui(connection: Connection, launch: &Launch<'_>) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "`pengby ssh` opens the terminal UI, which needs a terminal. To use the connection from another program, add --json."
    );
    let host = connection.target.said.clone();
    let tell = |event: Event<'_>| {
        if let Event::Connecting(step) = event {
            match step {
                Step::Check => eprintln!("Connecting to {host}…"),
                Step::Install => eprintln!("Installing Pengby on {host}…"),
                Step::Start => eprintln!("Opening the folder…"),
                Step::Tunnel => {}
            }
        }
    };
    let tunnel = tokio::select! {
        opened = connection.open(None, &tell) => opened.map_err(|failure| anyhow!(failure.message))?,
        () = stopped() => return Ok(()),
    };
    let current = Arc::new(parking_lot::Mutex::new(tunnel.endpoint.clone()));
    let endpoint = tunnel.endpoint.clone();
    let keeper = tokio::spawn({
        let current = Arc::clone(&current);
        async move {
            // The terminal UI shows a lost connection itself; it follows a new token from here.
            connection
                .keep(tunnel, &|event: Event<'_>| match event {
                    Event::Connected(endpoint) => *current.lock() = endpoint.clone(),
                    Event::Reconnecting { attempt, message } => {
                        tracing::warn!(attempt, message, "the SSH connection was lost");
                    }
                    Event::Connecting(_) => {}
                })
                .await
        }
    });
    let shown = tokio::select! {
        shown = haarness_tui::run_attached_following(
            &endpoint.url,
            &endpoint.token,
            Arc::new(move || {
                let endpoint = current.lock();
                Some(haarness_tui::api::EndpointCredentials::new(
                    endpoint.url.clone(),
                    endpoint.token.clone(),
                ))
            }),
            launch.thread,
            launch.continue_last,
            launch.approvals,
        ) => shown,
        () = stopped() => Ok(()),
    };
    // Waited for, so the tunnel has ended when this command has.
    let given_up = keeper.is_finished();
    keeper.abort();
    if let Ok(failure) = keeper.await
        && given_up
    {
        eprintln!("pengby: {}", failure.message);
    }
    shown
}

struct Connection {
    target: Target,
    request: remote::Request,
}

/// A port of this computer that leads to the server. Dropped, it closes.
struct Tunnel {
    ssh: Ssh,
    local: u16,
    endpoint: Endpoint,
}

impl Connection {
    /// Finds or starts the server and leads a port here to it: `local`, or a free one.
    async fn open(
        &self,
        local: Option<u16>,
        tell: &(dyn Fn(Event<'_>) + Send + Sync),
    ) -> Result<Tunnel, Failure> {
        tell(Event::Connecting(Step::Check));
        let limit = if self.request.install {
            INSTALL_WAIT
        } else {
            PREPARE_WAIT
        };
        let server = tokio::time::timeout(limit, self.prepare(tell))
            .await
            .unwrap_or_else(|_| {
                Err(Failure::new(
                    Code::Unreachable,
                    format!(
                        "{} did not answer within {} seconds.",
                        self.target.said,
                        limit.as_secs()
                    ),
                ))
            })?;
        tell(Event::Connecting(Step::Tunnel));
        self.lead_to(&server, local).await
    }

    /// Runs the script there and reads what it says.
    async fn prepare(&self, tell: &(dyn Fn(Event<'_>) + Send + Sync)) -> Result<Server, Failure> {
        let mut ssh = Ssh::start(shell_arguments(&self.target), Stdio::piped())?;
        if let Some(mut input) = ssh.child.stdin.take() {
            // It may have ended already; its words say why.
            let _ = input
                .write_all(remote::script(&self.request).as_bytes())
                .await;
        }
        let output = ssh
            .child
            .stdout
            .take()
            .map(|output| output.take(MOST_OUTPUT));
        let mut lines = BufReader::new(output.ok_or_else(|| self.failed("it could not be read"))?);
        let mut last = None;
        let mut line = Vec::new();
        while lines
            .read_until(b'\n', &mut line)
            .await
            .is_ok_and(|read| read > 0)
        {
            match remote::read(&String::from_utf8_lossy(&line)) {
                Some(Said::Server(server)) => return Ok(server),
                Some(said) => {
                    match said {
                        Said::Installing => tell(Event::Connecting(Step::Install)),
                        Said::Starting => tell(Event::Connecting(Step::Start)),
                        _ => {}
                    }
                    last = Some(said);
                }
                None => {}
            }
            line.clear();
        }
        let status = ssh.child.wait().await.ok();
        let words = ssh.words().await;
        // 255 is `ssh`'s own: the connection, not what ran over it.
        let cut = status.and_then(|status| status.code()) == Some(255);
        let name = &self.target.said;
        Err(match last {
            Some(Said::NoFolder) => Failure::new(
                Code::NoFolder,
                format!(
                    "{name} has no folder {} that you can open.",
                    haarness_core::redact::log_text(&self.request.folder, 200)
                ),
            ),
            Some(Said::NotInstalled) => Failure::new(
                Code::NotInstalled,
                format!(
                    "Pengby is not installed on {name}. Install it there with `{}`, or connect with --install to have it done for you.",
                    remote::install_command()
                ),
            ),
            Some(Said::NoCurl) => self.failed(
                "Pengby could not be installed there, as the installer needs curl. Install curl first",
            ),
            Some(Said::InstallFailed) => {
                self.failed(&format!("Pengby could not be installed there: {}", last_line(&words)))
            }
            Some(_) if !cut => {
                self.failed(&format!("Pengby could not open the folder there: {}", last_line(&words)))
            }
            None if !cut => self.failed(&format!(
                "it did not run a command for Pengby, which needs macOS or Linux with a shell there: {}",
                last_line(&words)
            )),
            _ => refusal(&self.target, &words),
        })
    }

    fn failed(&self, what: &str) -> Failure {
        let what = what.trim_end_matches([':', ' ', '.']);
        Failure::new(Code::Failed, format!("{}: {what}.", self.target.said))
    }

    async fn lead_to(&self, server: &Server, local: Option<u16>) -> Result<Tunnel, Failure> {
        let address = server
            .address()
            .ok_or_else(|| self.failed("its Pengby server gave an address that cannot be used"))?;
        let mut tries = 0;
        let (ssh, local) = loop {
            tries += 1;
            let port = match local {
                Some(port) => port,
                None => free_port().map_err(|error| {
                    self.failed(&format!("no free port on this computer ({error})"))
                })?,
            };
            match self.listen(port, &address).await {
                Ok(ssh) => break (ssh, port),
                // Another program took the port in between.
                Err(failure)
                    if local.is_none()
                        && tries < 3
                        && failure.message.contains("Address already in use") => {}
                Err(failure) => return Err(failure),
            }
        };
        let url = format!("http://127.0.0.1:{local}");
        let info = self.ask(&url, &server.token, &ssh).await?;
        if let Some(reason) = crate::server_compatibility_error(&info) {
            return Err(self.failed(&format!(
                "Pengby {} there does not work with Pengby {} here ({reason}). Run `pengby upgrade` on the older one",
                info.version,
                env!("CARGO_PKG_VERSION")
            )));
        }
        Ok(Tunnel {
            ssh,
            local,
            endpoint: Endpoint {
                url,
                token: server.token.clone(),
                workspace: info.workspace.unwrap_or_else(|| server.workspace.clone()),
                version: info.version,
            },
        })
    }

    /// Starts the tunnel and waits until it has the port.
    async fn listen(&self, port: u16, address: &str) -> Result<Ssh, Failure> {
        let mut ssh = Ssh::start(tunnel_arguments(&self.target, port, address), Stdio::null())?;
        let ready = async {
            let Some(output) = ssh.child.stdout.take() else {
                return false;
            };
            let mut lines = BufReader::new(output.take(MOST_OUTPUT));
            let mut line = Vec::new();
            while lines
                .read_until(b'\n', &mut line)
                .await
                .is_ok_and(|read| read > 0)
            {
                if line.trim_ascii() == READY.as_bytes() {
                    return true;
                }
                line.clear();
            }
            false
        };
        match tokio::time::timeout(TUNNEL_WAIT, ready).await {
            Ok(true) => Ok(ssh),
            Ok(false) => Err(refusal(&self.target, &ssh.words().await)),
            Err(_) => Err(Failure::new(
                Code::Unreachable,
                format!("The tunnel to {} did not open in time.", self.target.said),
            )),
        }
    }

    /// Asks the server over the tunnel what it is.
    async fn ask(
        &self,
        url: &str,
        token: &str,
        ssh: &Ssh,
    ) -> Result<haarness_protocol::ServerInfo, Failure> {
        let client = haarness_tui::api::ApiClient::new(url, token)
            .map_err(|error| self.failed(&format!("{error:#}")))?;
        let error = match tokio::time::timeout(ANSWER_WAIT, client.info()).await {
            Ok(Ok(info)) => return Ok(info),
            Ok(Err(error)) => error,
            Err(_) => anyhow!("it did not answer in time"),
        };
        if haarness_tui::api::refusal_status(&error) == Some(reqwest::StatusCode::UNAUTHORIZED) {
            return Err(self.failed(
                "the folder's Pengby server there asks for a password. Stop it with `pengby serve --stop` in that folder, then connect again",
            ));
        }
        if ssh.words().await.contains("administratively prohibited") {
            return Err(self.failed(
                "it does not allow SSH tunnels. Its SSH server needs `AllowTcpForwarding yes` (or `local`)",
            ));
        }
        tracing::debug!(%error, "the server did not answer over the tunnel");
        Err(self.failed("its Pengby server did not answer over the tunnel"))
    }

    /// Keeps the connection: when it is lost, the server is found or started again and the same port leads to it.
    /// Returns what no further attempt could change.
    async fn keep(&self, mut tunnel: Tunnel, tell: &(dyn Fn(Event<'_>) + Send + Sync)) -> Failure {
        loop {
            let mut message = self.lost(&mut tunnel).await;
            let local = tunnel.local;
            drop(tunnel);
            let mut backoff = Backoff::new(Pacing::default());
            // The first attempt comes at once: a server that was replaced is there already.
            let mut wait = Duration::ZERO;
            let mut attempt = 0;
            tunnel = loop {
                attempt += 1;
                tell(Event::Reconnecting {
                    attempt,
                    message: &message,
                });
                tokio::time::sleep(wait).await;
                match self.open(Some(local), &|_| {}).await {
                    Ok(tunnel) => break tunnel,
                    Err(failure) if failure.passes() => {
                        wait = backoff.wait(Attempt::Failed);
                        if failure.code == Code::Auth {
                            wait = wait.max(AUTH_AGAIN);
                        }
                        message = failure.message;
                    }
                    Err(failure) => return failure,
                }
            };
            tell(Event::Connected(&tunnel.endpoint));
        }
    }

    /// Waits until `tunnel` leads nowhere any more, and says why.
    async fn lost(&self, tunnel: &mut Tunnel) -> String {
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap_or_default();
        let health = format!("{}/healthz", tunnel.endpoint.url);
        let server_gone = async {
            let mut missed = 0;
            loop {
                tokio::time::sleep(if missed == 0 {
                    HEALTH_EVERY
                } else {
                    HEALTH_AGAIN
                })
                .await;
                let answer = http.get(&health).timeout(ANSWER_WAIT).send().await;
                missed = match answer {
                    Ok(answer) if answer.status().is_success() => 0,
                    // Slow is not gone: `ssh` tells when the computer is.
                    Err(error) if error.is_timeout() => missed,
                    _ => missed + 1,
                };
                if missed == 2 {
                    return;
                }
            }
        };
        tokio::select! {
            _ = tunnel.ssh.child.wait() => {}
            () = server_gone => return format!("The Pengby server on {} stopped.", self.target.said),
        }
        refusal(&self.target, &tunnel.ssh.words().await).message
    }
}

fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

/// Returns once this command is told to stop.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut terminate), Ok(mut hangup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// Returns once standard input ends. A thread of its own reads it: one of the runtime's would keep the command from
/// ending until then.
async fn input_ended() {
    let (ended, wait) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        let _ = ended.send(());
    });
    let _ = wait.await;
}

#[cfg(test)]
mod tests {
    use super::{Code, Failure};

    #[test]
    fn a_failure_names_the_install_line_only_where_it_helps() {
        assert_eq!(
            Failure::new(Code::NotInstalled, "No Pengby.").line(),
            serde_json::json!({
                "state": "failed",
                "code": "not-installed",
                "message": "No Pengby.",
                "install": "curl -fsSL https://pengby.com/install.sh | sh -s -- --no-desktop",
            })
        );
        for (code, name) in [
            (Code::Unreachable, "unreachable"),
            (Code::Auth, "auth"),
            (Code::HostKey, "host-key"),
            (Code::NoFolder, "no-folder"),
            (Code::InvalidTarget, "invalid-target"),
            (Code::NoSsh, "no-ssh"),
            (Code::Failed, "failed"),
        ] {
            let line = Failure::new(code, "Why.").line();
            assert_eq!(line["code"], name);
            assert!(line.get("install").is_none());
        }
    }
}
