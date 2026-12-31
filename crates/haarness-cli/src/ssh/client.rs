//! The `ssh` program: how it is called, how its words for a failure read, and how it ends with this process.

use super::{Code, Failure, target::Target};
use haarness_protocol::brand;
use parking_lot::Mutex;
use std::{ffi::OsString, io, process::Stdio, sync::Arc, time::Duration};
use tokio::{io::AsyncReadExt as _, process::Command};

/// How long a computer may take to answer at all.
const CONNECT_SECONDS: u32 = 15;
/// What `ssh` said last is enough to tell why it ended.
const KEPT_WORDS: usize = 8 * 1024;
/// What the tunnel's `ssh` says once it is signed in and listens here.
pub(super) const READY: &str = "pengby-tunnel-ready";

/// `ssh`, or the program `PENGBY_SSH` names instead.
fn program() -> OsString {
    brand::env_os("PENGBY_SSH")
        .filter(|program| !program.is_empty())
        .unwrap_or_else(|| "ssh".into())
}

/// The options of every call. Nothing is asked, as nobody could answer, and a host key that is unknown or changed
/// refuses the connection as the person's own settings say. A shared connection (`ControlMaster`) is neither used
/// nor left behind: closing it is not up to one of its users.
fn options() -> Vec<String> {
    let mut options = vec!["-T".to_owned()];
    for option in [
        "BatchMode=yes",
        "ExitOnForwardFailure=yes",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        &format!("ConnectTimeout={CONNECT_SECONDS}"),
        "ControlMaster=no",
        "ControlPath=none",
        "RemoteCommand=none",
        "LogLevel=ERROR",
    ] {
        options.extend(["-o".to_owned(), option.to_owned()]);
    }
    options
}

/// Runs a script in `sh` there. Forwards of the person's own configuration stay out of it: a second one of the same
/// port would fail.
pub(super) fn shell_arguments(target: &Target) -> Vec<String> {
    let mut arguments = options();
    for option in ["ClearAllForwardings=yes", "PermitLocalCommand=no"] {
        arguments.extend(["-o".to_owned(), option.to_owned()]);
    }
    arguments.extend(target.arguments());
    arguments.push("sh".into());
    arguments
}

/// Leads port `local` of this computer to `remote` as seen from there.
///
/// `ssh` runs its local command once it is signed in and has the port, and leaves without it when another program
/// has the port. So the token is only ever sent to a port that is known to be the tunnel's.
pub(super) fn tunnel_arguments(target: &Target, local: u16, remote: &str) -> Vec<String> {
    let mut arguments = vec!["-N".to_owned()];
    arguments.extend(options());
    for option in [
        "PermitLocalCommand=yes",
        &format!("LocalCommand=echo {READY}"),
    ] {
        arguments.extend(["-o".to_owned(), option.to_owned()]);
    }
    arguments.extend(["-L".to_owned(), format!("127.0.0.1:{local}:{remote}")]);
    arguments.extend(target.arguments());
    arguments
}

/// A running `ssh`. Dropped, it ends, and what it started (a `ProxyCommand`, a `ProxyJump`) with it.
pub(super) struct Ssh {
    pub(super) child: tokio::process::Child,
    said: Arc<Mutex<String>>,
}

impl Ssh {
    pub(super) fn start(arguments: Vec<String>, input: Stdio) -> Result<Self, Failure> {
        let program = program();
        let mut command = Command::new(&program);
        command
            .args(arguments)
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // A group of its own: Ctrl+C in an editor the terminal UI opened is not meant for the tunnel.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn().map_err(|error| {
            let name = program.to_string_lossy();
            Failure::new(
                Code::NoSsh,
                if error.kind() == io::ErrorKind::NotFound {
                    format!("This computer has no “{name}” command. Install the OpenSSH client, then try again.")
                } else {
                    format!("“{name}” could not be started: {error}.")
                },
            )
        })?;
        let said = Arc::new(Mutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let said = Arc::clone(&said);
            tokio::spawn(async move {
                let mut bytes = [0; 4096];
                while let Ok(read) = stderr.read(&mut bytes).await {
                    if read == 0 {
                        break;
                    }
                    let mut said = said.lock();
                    said.push_str(&String::from_utf8_lossy(&bytes[..read]));
                    if said.len() > KEPT_WORDS {
                        let from = said.len() - KEPT_WORDS;
                        let from = (from..said.len()).find(|at| said.is_char_boundary(*at));
                        said.drain(..from.unwrap_or_default());
                    }
                }
            });
        }
        Ok(Self { child, said })
    }

    /// What it wrote to standard error. After it ended, the last of it may need a moment.
    pub(super) async fn words(&self) -> String {
        for _ in 0..20 {
            // The reader lets go of its end when there is no more.
            if Arc::strong_count(&self.said) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.said.lock().clone()
    }
}

impl Drop for Ssh {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.child.id().and_then(|id| i32::try_from(id).ok()) {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(group),
                nix::sys::signal::Signal::SIGTERM,
            );
        }
        // `kill_on_drop` ends it where it does not heed that.
    }
}

/// Why `ssh` ended, from what it said. Its messages are English on every system.
pub(super) fn refusal(target: &Target, said: &str) -> Failure {
    let name = &target.said;
    let command = target.command();
    let any = |texts: &[&str]| texts.iter().any(|text| said.contains(text));
    if any(&["HOST IDENTIFICATION HAS CHANGED"]) {
        return Failure::new(
            Code::HostKey,
            format!(
                "The host key of {name} is not the one this computer knows, so Pengby did not connect. If that is expected, as after a reinstall, remove the old key with `ssh-keygen -R {}`, then run `{command}` once in a terminal and check the new one.",
                target.known_as()
            ),
        );
    }
    if any(&["Host key verification failed", "host key is known for"]) {
        return Failure::new(
            Code::HostKey,
            format!(
                "This computer does not know the host key of {name} yet. Run `{command}` once in a terminal, check the key it shows, then connect again."
            ),
        );
    }
    if any(&[
        "Permission denied",
        "Too many authentication failures",
        "No supported authentication methods",
        "Authentication failed",
    ]) {
        return Failure::new(
            Code::Auth,
            format!(
                "{name} did not accept an SSH key from this computer, and Pengby cannot type a password. Load your key with `ssh-add`, or copy it there with `{}`, until `{command}` signs in without asking.",
                command.replacen("ssh", "ssh-copy-id", 1)
            ),
        );
    }
    let reason = last_line(said);
    if any(&[
        "Could not resolve hostname",
        "Connection refused",
        "timed out",
        "No route to host",
        "Network is unreachable",
        "Host is down",
        "Connection closed by",
        "Connection reset",
        "closed by remote host",
        "kex_exchange_identification",
        "Broken pipe",
        "not responding",
    ]) || reason.is_empty()
    {
        return Failure::new(
            Code::Unreachable,
            if reason.is_empty() {
                format!("The connection to {name} ended.")
            } else {
                format!("{name} cannot be reached: {reason}")
            },
        );
    }
    Failure::new(
        Code::Failed,
        format!("SSH could not connect to {name}: {reason}"),
    )
}

/// The line of a program's words that says why it failed, without anything secret in it.
pub(super) fn last_line(said: &str) -> String {
    let lines = || said.lines().map(str::trim).filter(|line| !line.is_empty());
    let line = lines()
        .find_map(|line| line.strip_prefix("Error: "))
        .or_else(|| lines().next_back())
        .unwrap_or_default();
    let line = line.strip_prefix("ssh: ").unwrap_or(line);
    haarness_core::redact::log_text(line, 400)
}

#[cfg(test)]
mod tests {
    use super::{Code, Target, last_line, refusal, shell_arguments, tunnel_arguments};

    const SHARED: &str = "-T -o BatchMode=yes -o ExitOnForwardFailure=yes -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -o ConnectTimeout=15 -o ControlMaster=no -o ControlPath=none -o RemoteCommand=none -o LogLevel=ERROR";

    #[test]
    fn each_call_is_a_list_of_arguments_that_ends_with_the_computer() {
        let target = Target::parse("me@build-box:2222").unwrap();
        assert_eq!(
            tunnel_arguments(&target, 5001, "127.0.0.1:4096").join(" "),
            format!(
                "-N {SHARED} -o PermitLocalCommand=yes -o LocalCommand=echo pengby-tunnel-ready -L 127.0.0.1:5001:127.0.0.1:4096 -p 2222 -- me@build-box"
            )
        );
        assert_eq!(
            shell_arguments(&target).join(" "),
            format!(
                "{SHARED} -o ClearAllForwardings=yes -o PermitLocalCommand=no -p 2222 -- me@build-box sh"
            )
        );
    }

    #[test]
    fn what_ssh_says_is_told_apart_and_answered() {
        let target = Target::parse("me@dev").unwrap();
        for (said, code, has) in [
            (
                "me@dev: Permission denied (publickey,password).\n",
                Code::Auth,
                "ssh-copy-id me@dev",
            ),
            (
                "No ED25519 host key is known for dev and you have requested strict checking.\nHost key verification failed.\n",
                Code::HostKey,
                "Run `ssh me@dev` once",
            ),
            (
                "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key verification failed.\n",
                Code::HostKey,
                "ssh-keygen -R dev",
            ),
            (
                "ssh: Could not resolve hostname dev: nodename nor servname provided, or not known\n",
                Code::Unreachable,
                "me@dev cannot be reached: Could not resolve hostname",
            ),
            (
                "ssh: connect to host dev port 22: Connection refused\n",
                Code::Unreachable,
                "Connection refused",
            ),
            ("", Code::Unreachable, "ended"),
            (
                "/home/me/.ssh/config: line 3: Bad configuration option: nope\n",
                Code::Failed,
                "Bad configuration option",
            ),
        ] {
            let failure = refusal(&target, said);
            assert_eq!(failure.code, code, "{said}");
            assert!(failure.message.contains(has), "{}", failure.message);
        }
    }

    #[test]
    fn a_reason_is_one_line_without_secrets() {
        assert_eq!(
            last_line("noise\nError: the folder is locked\n\nCaused by:\n  a file\n"),
            "the folder is locked"
        );
        assert!(
            !last_line("Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345").contains("uvwxyz")
        );
    }
}
