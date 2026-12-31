//! Runs one program with its arguments as a list: nothing here goes through a shell of this computer. Every run has a
//! deadline, ends when the turn is stopped, and keeps a bounded part of what the program prints.

use crate::toolchain::Program;
use haarness_core::{CoreError, CoreResult};
use parking_lot::Mutex;
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio_util::sync::CancellationToken;

/// Which part of a long output is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// The start: a list or a picture, useless when cut.
    Head(usize),
    /// The end: a log.
    Tail(usize),
}

#[derive(Debug)]
pub struct Output {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Some of stdout was left out.
    pub cut: bool,
}

impl Output {
    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// What the program said went wrong, short enough for an error.
    #[must_use]
    pub fn complaint(&self) -> String {
        let said = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(bytes);
            let lines: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            lines[lines.len().saturating_sub(6)..].join(" ")
        };
        let mut words = said(&self.stderr);
        if words.is_empty() {
            words = said(&self.stdout);
        }
        if words.is_empty() {
            return "it gave no reason".into();
        }
        clip(&words, 600)
    }
}

/// `text` cut to `most` characters.
#[must_use]
pub fn clip(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    cut: bool,
}

async fn drain(mut from: impl AsyncRead + Unpin, keep: Keep, into: Arc<Mutex<Kept>>) {
    let mut chunk = vec![0; 64 * 1024];
    while let Ok(read) = from.read(&mut chunk).await {
        if read == 0 {
            break;
        }
        let mut kept = into.lock();
        match keep {
            Keep::Head(most) => {
                let room = most.saturating_sub(kept.bytes.len()).min(read);
                kept.cut |= room < read;
                kept.bytes.extend_from_slice(&chunk[..room]);
            }
            Keep::Tail(most) => {
                kept.bytes.extend_from_slice(&chunk[..read]);
                // Moved only once it holds twice as much, so a long log is not shifted for every chunk.
                if kept.bytes.len() > most.saturating_mul(2) {
                    let extra = kept.bytes.len() - most;
                    kept.bytes.drain(..extra);
                    kept.cut = true;
                }
            }
        }
    }
}

/// The command for `program`, without the credentials this server holds in its environment.
pub fn command(program: &Program, args: &[String]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(&program.path);
    haarness_protocol::process::without_window(command.as_std_mut());
    for name in haarness_core::private_env_names() {
        command.env_remove(name);
    }
    command
        .args(&program.lead)
        .args(args)
        .envs(program.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null());
    command
}

/// Runs `program` to its end and returns what it printed, whether it succeeded or not.
///
/// # Errors
/// When it does not start, is stopped with the turn, or takes longer than `deadline`.
pub async fn run(
    program: &Program,
    args: &[String],
    deadline: Duration,
    keep: Keep,
    cancel: &CancellationToken,
) -> CoreResult<Output> {
    let name = program
        .lead
        .first()
        .cloned()
        .or_else(|| {
            program
                .path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let mut child = command(program, args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| CoreError::Tool(format!("{name} could not be started: {error}.")))?;
    let stdout = Arc::new(Mutex::new(Kept::default()));
    let stderr = Arc::new(Mutex::new(Kept::default()));
    let mut readers = tokio::task::JoinSet::new();
    if let Some(from) = child.stdout.take() {
        readers.spawn(drain(from, keep, stdout.clone()));
    }
    if let Some(from) = child.stderr.take() {
        readers.spawn(drain(from, Keep::Tail(16 * 1024), stderr.clone()));
    }
    let status = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(CoreError::Cancelled),
        status = tokio::time::timeout(deadline, child.wait()) => match status {
            Ok(status) => status.map_err(|error| CoreError::Tool(format!("{name} failed: {error}.")))?,
            Err(_) => {
                let _ = child.start_kill();
                return Err(CoreError::Tool(format!(
                    "{name} did not finish within {} seconds and was stopped.",
                    deadline.as_secs()
                )));
            }
        },
    };
    // The pipes usually close with the program. The first `adb` call starts adb's own server, which can keep them
    // open for as long as it runs: what was printed is in after a moment either way.
    let _ = tokio::time::timeout(Duration::from_millis(500), async {
        while readers.join_next().await.is_some() {}
    })
    .await;
    readers.abort_all();
    let mut out = std::mem::take(&mut *stdout.lock());
    if let Keep::Tail(most) = keep
        && out.bytes.len() > most
    {
        let extra = out.bytes.len() - most;
        out.bytes.drain(..extra);
        out.cut = true;
    }
    let stderr = std::mem::take(&mut stderr.lock().bytes);
    Ok(Output {
        success: status.success(),
        stdout: out.bytes,
        stderr,
        cut: out.cut,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str) -> (Program, Vec<String>) {
        (
            Program::new("/bin/sh"),
            vec!["-c".into(), script.to_owned()],
        )
    }

    async fn go(script: &str, deadline: Duration, keep: Keep) -> CoreResult<Output> {
        let (program, args) = shell(script);
        run(&program, &args, deadline, keep, &CancellationToken::new()).await
    }

    #[tokio::test]
    async fn output_is_bounded_at_the_end_that_matters() {
        let script = "i=0; while [ $i -lt 2000 ]; do echo line-$i; i=$((i+1)); done";
        let head = go(script, Duration::from_secs(20), Keep::Head(100))
            .await
            .unwrap();
        assert!(head.success && head.cut);
        assert_eq!(head.stdout.len(), 100);
        assert!(head.text().starts_with("line-0\n"));
        let tail = go(script, Duration::from_secs(20), Keep::Tail(100))
            .await
            .unwrap();
        assert!(tail.cut && tail.stdout.len() == 100);
        assert!(tail.text().ends_with("line-1999\n"), "{}", tail.text());
    }

    #[tokio::test]
    async fn a_program_that_hangs_is_stopped_at_its_deadline() {
        let started = std::time::Instant::now();
        let error = go("sleep 30", Duration::from_millis(200), Keep::Head(100))
            .await
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(error.to_string().contains("did not finish"), "{error}");
    }

    #[tokio::test]
    async fn stopping_the_turn_stops_the_program() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (program, args) = shell("sleep 30");
        let result = run(
            &program,
            &args,
            Duration::from_secs(30),
            Keep::Head(10),
            &cancel,
        )
        .await;
        assert!(matches!(result, Err(CoreError::Cancelled)));
    }

    #[tokio::test]
    async fn a_helper_that_keeps_the_pipes_open_does_not_hold_the_call() {
        let started = std::time::Instant::now();
        let output = go(
            "echo ready; sleep 20 &",
            Duration::from_secs(15),
            Keep::Head(100),
        )
        .await
        .unwrap();
        assert_eq!(output.text(), "ready\n");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn a_failure_is_told_in_the_programs_own_words() {
        let output = go(
            "echo 'Unable to boot' >&2; exit 3",
            Duration::from_secs(5),
            Keep::Head(100),
        )
        .await
        .unwrap();
        assert!(!output.success);
        assert_eq!(output.complaint(), "Unable to boot");
        let silent = go("exit 1", Duration::from_secs(5), Keep::Head(100))
            .await
            .unwrap();
        assert_eq!(silent.complaint(), "it gave no reason");
        assert_eq!(clip("日本語", 2), "日本…");
    }
}
