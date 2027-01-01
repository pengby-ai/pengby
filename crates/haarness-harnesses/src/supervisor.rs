//! The processes engines run in, and the sessions kept warm between turns.
//!
//! Every engine leads a process group of its own, so stopping it stops what
//! it started. Its exit is waited for, never polled for.

use std::{
    collections::HashMap,
    hash::Hash,
    io,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use parking_lot::Mutex;
use process_wrap::tokio::{CommandWrap, KillOnDrop};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::ChildStdout,
    sync::{Notify, mpsc, watch},
};

use crate::{
    env::EnvPlan,
    error::{HarnessError, HarnessResult},
};

/// The most one message may hold, so an engine that never ends its line is
/// stopped before it fills memory.
const MESSAGE_LIMIT: usize = 64 * 1024 * 1024;
/// How much of what an engine wrote to standard error is kept to explain a
/// failure.
const STDERR_KEPT: usize = 8 * 1024;
/// How long an engine has to answer an interrupt before it is stopped.
pub const INTERRUPT_GRACE: Duration = Duration::from_secs(2);
/// How long a process has to end by itself after its input is closed.
const CLOSE_GRACE: Duration = Duration::from_millis(700);
/// How long it has after being asked to terminate.
const TERMINATE_GRACE: Duration = Duration::from_millis(1_500);
/// How long what an engine left behind has to end before it is killed.
#[cfg(unix)]
const STRAY_GRACE: Duration = Duration::from_millis(200);
/// How long an idle session stays open unless the server says otherwise.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(8 * 60);

/// Told about every process this crate starts and sees end, so the server
/// can refuse approvals that come from inside one.
pub trait ProcessObserver: Send + Sync {
    /// Called before the process has been sent anything.
    fn on_pid_spawned(&self, _pid: u32) {}
    fn on_pid_exited(&self, _pid: u32) {}
}

/// An observer for processes nobody else has to know about.
pub struct Unobserved;
impl ProcessObserver for Unobserved {}

/// A program to start.
#[derive(Debug, Clone)]
pub struct Launch {
    /// The engine's name, for messages.
    pub engine: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: EnvPlan,
}

/// A running engine process. Dropping the last handle stops it.
pub struct Supervised {
    engine: String,
    pid: u32,
    input: Mutex<Option<mpsc::UnboundedSender<String>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    /// Holds the exit code once the process has ended (`-1` for a signal).
    exit: watch::Receiver<Option<i32>>,
    signals: Arc<Signals>,
}

#[derive(Default)]
struct Signals {
    terminate: Notify,
    kill: Notify,
}

impl Supervised {
    /// Starts `launch` and returns it with the messages it writes.
    pub fn spawn(
        launch: &Launch,
        observer: Arc<dyn ProcessObserver>,
    ) -> HarnessResult<(Arc<Self>, Messages<ChildStdout>)> {
        let failed = |error: io::Error| HarnessError::Start {
            engine: launch.engine.clone(),
            detail: error.to_string(),
        };
        let mut command = tokio::process::Command::new(&launch.program);
        command
            .args(&launch.args)
            .current_dir(dunce::simplified(&launch.cwd))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        launch.env.apply(&mut command);
        #[cfg(unix)]
        command.process_group(0);
        let mut command = CommandWrap::from(command);
        command.wrap(KillOnDrop);
        #[cfg(windows)]
        {
            // First: the job sets creation flags of its own and adds these to
            // them only when they came before it.
            let mut hidden = process_wrap::tokio::CreationFlags(Default::default());
            hidden.0.0 = haarness_protocol::process::CREATE_NO_WINDOW;
            command.wrap(hidden);
            command.wrap(process_wrap::tokio::JobObject);
        }
        let mut child = command.spawn().map_err(failed)?;
        let pid = child
            .id()
            .ok_or_else(|| failed(io::Error::other("it ended at once")))?;
        // Stopped by the next server should this one die first, and never
        // allowed to answer its own approval requests.
        let recorded = haarness_core::process_groups::recorded(Some(pid));
        observer.on_pid_spawned(pid);
        let missing = || failed(io::Error::other("its input or output is not connected"));
        let mut stdin = child.stdin().take().ok_or_else(missing)?;
        let stdout = child.stdout().take().ok_or_else(missing)?;
        let stderr_pipe = child.stderr().take().ok_or_else(missing)?;

        let (input, mut lines) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let reading = tokio::spawn(keep_tail(stderr_pipe, stderr.clone()));

        let signals = Arc::new(Signals::default());
        let (exited, exit) = watch::channel(None);
        let waiting = signals.clone();
        tokio::spawn(async move {
            let code = loop {
                tokio::select! {
                    status = child.wait() => break status.ok().and_then(|status| status.code()).unwrap_or(-1),
                    () = waiting.terminate.notified() => {
                        #[cfg(unix)]
                        signal_group(pid, nix::sys::signal::Signal::SIGTERM);
                    }
                    () = waiting.kill.notified() => {
                        #[cfg(unix)]
                        signal_group(pid, nix::sys::signal::Signal::SIGKILL);
                        let _ = child.start_kill();
                    }
                }
            };
            // What it left running goes with it. The group's id stays taken
            // for as long as anything is left in it.
            #[cfg(unix)]
            signal_group(pid, nix::sys::signal::Signal::SIGKILL);
            // Its last words explain why it ended.
            let _ = tokio::time::timeout(Duration::from_millis(200), reading).await;
            drop(recorded);
            observer.on_pid_exited(pid);
            let _ = exited.send(Some(code));
        });
        Ok((
            Arc::new(Self {
                engine: launch.engine.clone(),
                pid,
                input: Mutex::new(Some(input)),
                stderr,
                exit,
                signals,
            }),
            Messages::new(stdout),
        ))
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn engine(&self) -> &str {
        &self.engine
    }

    pub fn is_running(&self) -> bool {
        self.exit.borrow().is_none()
    }

    /// Queues one message. Messages arrive in the order they are sent.
    pub fn send(&self, message: &serde_json::Value) -> HarnessResult<()> {
        // serde_json escapes line ends inside strings, so this is one line.
        let line = format!("{message}\n");
        let sent = self
            .input
            .lock()
            .as_ref()
            .is_some_and(|input| input.send(line).is_ok());
        if sent && self.is_running() {
            Ok(())
        } else {
            Err(self.exited_error())
        }
    }

    /// Lets the process see the end of its input, which asks most engines to
    /// finish and exit.
    pub fn close_input(&self) {
        self.input.lock().take();
    }

    pub async fn exited(&self) -> i32 {
        let mut exit = self.exit.clone();
        match exit.wait_for(Option::is_some).await {
            Ok(code) => code.unwrap_or(-1),
            Err(_) => -1,
        }
    }

    /// Stops the process and everything in its group, giving it a moment to
    /// end by itself first.
    pub async fn shutdown(&self) {
        let strays = self.strays().await;
        self.close_input();
        if tokio::time::timeout(CLOSE_GRACE, self.exited())
            .await
            .is_err()
        {
            self.stop_group().await;
        }
        strays.end().await;
    }

    /// Stops the process and everything it started now.
    pub async fn terminate(&self) {
        let strays = self.strays().await;
        self.stop_group().await;
        strays.end().await;
    }

    /// What it runs outside its own group, asked while it runs: once it has
    /// ended, nothing says any more that it started them.
    async fn strays(&self) -> Strays {
        #[cfg(unix)]
        if self.is_running() {
            let pid = self.pid;
            let below = move || haarness_core::process_tree::groups_below(pid);
            return Strays(tokio::task::spawn_blocking(below).await.unwrap_or_default());
        }
        Strays::default()
    }

    async fn stop_group(&self) {
        self.signals.terminate.notify_one();
        if cfg!(unix)
            && tokio::time::timeout(TERMINATE_GRACE, self.exited())
                .await
                .is_ok()
        {
            return;
        }
        self.signals.kill.notify_one();
        self.exited().await;
    }

    /// Why requests to this process fail now, with what it last wrote to
    /// standard error.
    pub fn exited_error(&self) -> HarnessError {
        let written = String::from_utf8_lossy(&self.stderr.lock()).into_owned();
        let written = haarness_core::redact::text(written.trim());
        let detail = if written.is_empty() {
            match *self.exit.borrow() {
                Some(code) if code >= 0 => format!(" (exit code {code})"),
                _ => String::new(),
            }
        } else {
            format!(": {written}")
        };
        HarnessError::Exited {
            engine: self.engine.clone(),
            detail,
        }
    }
}

impl Drop for Supervised {
    fn drop(&mut self) {
        if self.is_running() {
            // The task that waits may be gone with its runtime, so this ends
            // it all by itself.
            #[cfg(unix)]
            {
                let strays = Strays(haarness_core::process_tree::groups_below(self.pid));
                signal_group(self.pid, nix::sys::signal::Signal::SIGKILL);
                strays.signal(nix::sys::signal::Signal::SIGKILL);
            }
            self.signals.kill.notify_one();
        }
    }
}

#[cfg(unix)]
fn signal_group(leader: u32, signal: nix::sys::signal::Signal) {
    if let Ok(group) = i32::try_from(leader)
        && group > 1
    {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(group), signal);
    }
}

/// The process groups an engine started for its commands and tools. Most
/// engines end them on their way out. One that is killed does not, and
/// nothing else would.
#[derive(Default)]
struct Strays(#[cfg(unix)] Vec<i32>);

impl Strays {
    /// Ends what is left of them once the engine is gone.
    async fn end(self) {
        #[cfg(unix)]
        if self.signal(nix::sys::signal::Signal::SIGTERM) {
            tokio::time::sleep(STRAY_GRACE).await;
            self.signal(nix::sys::signal::Signal::SIGKILL);
        }
    }

    /// Whether any of them was still there to be told.
    #[cfg(unix)]
    fn signal(&self, signal: nix::sys::signal::Signal) -> bool {
        self.0.iter().fold(false, |told, leader| {
            let group = nix::unistd::Pid::from_raw(*leader);
            nix::sys::signal::killpg(group, signal).is_ok() || told
        })
    }
}

async fn keep_tail(mut pipe: impl AsyncRead + Unpin, kept: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0_u8; 4096];
    while let Ok(read @ 1..) = pipe.read(&mut chunk).await {
        let mut kept = kept.lock();
        kept.extend_from_slice(&chunk[..read]);
        if kept.len() > STDERR_KEPT {
            let excess = kept.len() - STDERR_KEPT;
            kept.drain(..excess);
        }
    }
}

/// The JSON messages a process writes, one to a line. Only a line feed ends
/// a line: the other separators Unicode has are allowed inside JSON text.
pub struct Messages<R> {
    reader: BufReader<R>,
    limit: usize,
}

impl<R: AsyncRead + Unpin> Messages<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
            limit: MESSAGE_LIMIT,
        }
    }

    /// The next message; none once the output ends, fails, or goes past the
    /// size limit. Lines that are not JSON objects are skipped: some
    /// programs greet on standard output.
    pub async fn next(&mut self) -> Option<serde_json::Value> {
        loop {
            let line = self.line().await?;
            match serde_json::from_slice(&line) {
                Ok(value @ serde_json::Value::Object(_)) => return Some(value),
                _ if line.trim_ascii().is_empty() => {}
                _ => tracing::debug!(bytes = line.len(), "skipped a line that is no message"),
            }
        }
    }

    /// Everything written until the output ends, up to `limit` bytes, for a
    /// command that prints and exits.
    pub(crate) async fn text(self, limit: usize) -> String {
        let mut text = Vec::new();
        let mut reader = self.reader.take(limit as u64);
        let _ = reader.read_to_end(&mut text).await;
        String::from_utf8_lossy(&text).into_owned()
    }

    async fn line(&mut self) -> Option<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let available = self.reader.fill_buf().await.ok()?;
            if available.is_empty() {
                return (!line.is_empty()).then_some(line);
            }
            let end = available.iter().position(|byte| *byte == b'\n');
            let taken = end.unwrap_or(available.len());
            if line.len() + taken > self.limit {
                tracing::warn!("an engine's message is past the size limit");
                return None;
            }
            line.extend_from_slice(&available[..taken]);
            self.reader.consume(taken + usize::from(end.is_some()));
            if end.is_some() {
                return Some(line);
            }
        }
    }
}

/// What a [`WarmPool`] keeps.
#[async_trait]
pub trait Warm: Send + Sync + 'static {
    /// Whether it can still be used.
    fn is_usable(&self) -> bool;
    async fn close(&self);
}

/// Sessions kept open between a chat's turns, so the next message does not
/// wait for the engine to start. Each is closed after an idle spell.
pub struct WarmPool<K, S: ?Sized> {
    idle: Arc<Mutex<HashMap<K, Idle<S>>>>,
    idle_timeout: Duration,
    generation: AtomicU64,
    closed: AtomicBool,
}

struct Idle<S: ?Sized> {
    session: Arc<S>,
    generation: u64,
    timer: tokio::task::JoinHandle<()>,
}

impl<K, S> Default for WarmPool<K, S>
where
    K: Clone + Eq + Hash + Send + 'static,
    S: Warm + ?Sized,
{
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_TIMEOUT)
    }
}

impl<K, S> WarmPool<K, S>
where
    K: Clone + Eq + Hash + Send + 'static,
    S: Warm + ?Sized,
{
    pub fn new(idle_timeout: Duration) -> Self {
        Self {
            idle: Arc::default(),
            idle_timeout,
            generation: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    /// Takes `key`'s session out for a turn; none when there is none, or it
    /// ended meanwhile.
    pub fn take(&self, key: &K) -> Option<Arc<S>> {
        let idle = self.idle.lock().remove(key)?;
        idle.timer.abort();
        idle.session.is_usable().then_some(idle.session)
    }

    /// Keeps `session` for `key`'s next turn. A session already kept there
    /// is closed, as is this one when the pool has shut down.
    pub async fn put(&self, key: K, session: Arc<S>) {
        if !session.is_usable() {
            return;
        }
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let replaced = {
            let mut idle = self.idle.lock();
            // Read under the lock, so a shutdown either sees this session or
            // is seen here.
            if self.closed.load(Ordering::Acquire) {
                Some(session)
            } else {
                let timer = tokio::spawn(expire(
                    self.idle.clone(),
                    key.clone(),
                    generation,
                    self.idle_timeout,
                ));
                idle.insert(
                    key,
                    Idle {
                        session,
                        generation,
                        timer,
                    },
                )
                .map(|old| {
                    old.timer.abort();
                    old.session
                })
            }
        };
        if let Some(session) = replaced {
            session.close().await;
        }
    }

    /// Closes `key`'s session, if it has one.
    pub async fn evict(&self, key: &K) {
        let idle = self.idle.lock().remove(key);
        if let Some(idle) = idle {
            idle.timer.abort();
            idle.session.close().await;
        }
    }

    /// Closes every session, and any put here later.
    pub async fn shutdown_all(&self) {
        let all: Vec<_> = {
            let mut idle = self.idle.lock();
            self.closed.store(true, Ordering::Release);
            idle.drain().map(|(_, idle)| idle).collect()
        };
        futures::future::join_all(all.into_iter().map(|idle| async move {
            idle.timer.abort();
            idle.session.close().await;
        }))
        .await;
    }

    pub fn len(&self) -> usize {
        self.idle.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

async fn expire<K, S>(
    idle: Arc<Mutex<HashMap<K, Idle<S>>>>,
    key: K,
    generation: u64,
    after: Duration,
) where
    K: Eq + Hash,
    S: Warm + ?Sized,
{
    tokio::time::sleep(after).await;
    let expired = {
        let mut idle = idle.lock();
        idle.get(&key)
            .is_some_and(|idle| idle.generation == generation)
            .then(|| idle.remove(&key))
            .flatten()
    };
    if let Some(expired) = expired {
        expired.session.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn messages_end_at_line_feeds_only() {
        let written = "hello there\r\n{\"text\":\"a\u{2028}b\"}\r\n\n[1]\n{\"last\":true}";
        let mut messages = Messages::new(written.as_bytes());
        assert_eq!(messages.next().await.unwrap()["text"], "a\u{2028}b");
        assert_eq!(messages.next().await.unwrap()["last"], true);
        assert!(messages.next().await.is_none());
    }

    #[tokio::test]
    async fn a_message_past_the_limit_ends_the_stream() {
        let written = format!("{{\"text\":\"{}\"}}\n{{}}\n", "x".repeat(100));
        let mut messages = Messages::new(written.as_bytes());
        messages.limit = 50;
        assert!(messages.next().await.is_none());
    }

    #[derive(Default)]
    struct Fake {
        closed: AtomicBool,
        broken: AtomicBool,
    }

    #[async_trait]
    impl Warm for Fake {
        fn is_usable(&self) -> bool {
            !self.closed.load(Ordering::Relaxed) && !self.broken.load(Ordering::Relaxed)
        }
        async fn close(&self) {
            self.closed.store(true, Ordering::Relaxed);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_session_closes_after_its_spell_and_a_used_one_does_not() {
        let pool = WarmPool::new(Duration::from_secs(480));
        let session = Arc::new(Fake::default());
        pool.put("chat", session.clone()).await;
        tokio::time::sleep(Duration::from_secs(479)).await;
        // Used just in time: the first timer no longer counts.
        assert!(pool.take(&"chat").is_some());
        pool.put("chat", session.clone()).await;
        tokio::time::sleep(Duration::from_secs(479)).await;
        assert!(session.is_usable());
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!session.is_usable());
        assert!(pool.is_empty());
    }

    #[tokio::test]
    async fn a_pool_hands_out_only_sessions_that_work() {
        let pool = WarmPool::default();
        let first = Arc::new(Fake::default());
        let second = Arc::new(Fake::default());
        pool.put(1, first.clone()).await;
        pool.put(1, second.clone()).await;
        assert!(!first.is_usable(), "the replaced session is closed");
        second.broken.store(true, Ordering::Relaxed);
        assert!(pool.take(&1).is_none());
        assert!(pool.take(&1).is_none());
    }

    #[tokio::test]
    async fn shutting_down_closes_every_session_and_later_ones() {
        let pool = WarmPool::default();
        let sessions: Vec<_> = (0..3).map(|_| Arc::new(Fake::default())).collect();
        for (key, session) in sessions.iter().enumerate().take(2) {
            pool.put(key, session.clone()).await;
        }
        pool.evict(&0).await;
        assert!(!sessions[0].is_usable() && sessions[1].is_usable());
        pool.shutdown_all().await;
        pool.put(2, sessions[2].clone()).await;
        assert!(sessions.iter().all(|session| !session.is_usable()));
        assert!(pool.is_empty());
    }
}
