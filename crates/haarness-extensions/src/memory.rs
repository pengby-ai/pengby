//! Extensions that keep notes of their own and tell chats what they know.
//!
//! An extension says so by exporting `memory` (see `api.ts`), and only the
//! global `extensions.json` chooses which are asked: a project's file can
//! neither add one, change its options nor switch it off, since what they
//! are asked with are the person's own words.
//!
//! Each runs in a process of its own, apart from the one its tools and hooks
//! run in, so a memory that hangs or dies takes nothing else with it. A turn
//! waits for all of them at most `timeout_ms`; one that is late, fails or
//! says too much costs the turn that wait and nothing more. The index it gave
//! last stands meanwhile, and it is started again, after a pause that grows
//! while it goes on failing.
use super::{Config, Entry, Process, bun, deadline, entrypoint, unpack, validate_name};
use anyhow::{Context as _, Result};
use async_trait::async_trait;
use haarness_core::{MemoryProvider, MemoryQuery, ProvidedMemory};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex as Lock, PoisonError},
    time::Duration,
};
use tokio::{sync::Mutex, time::Instant};

/// The turn's wait and the size of an answer stay inside these whatever the
/// file says: a turn cannot be told to wait for ever.
const TIMEOUT_MS: std::ops::RangeInclusive<u64> = 100..=30_000;
const MAX_BYTES: std::ops::RangeInclusive<usize> = 256..=64 * 1024;
/// How long a failing one is left alone, doubled with each failure in a row.
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(5 * 60);
/// Ends an answer that went past `max_bytes`.
const CUT: &str = "\n[The rest was left out: it is longer than memory extensions may add.]";

/// `memory` in the global `extensions.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryConfig {
    /// The installed extensions asked for memory, by name.
    pub providers: Vec<String>,
    /// The longest a turn waits for them all.
    pub timeout_ms: u64,
    /// The most each may add as its index, and again as what it recalls.
    pub max_bytes: usize,
}
impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            timeout_ms: 3_000,
            max_bytes: 8 * 1024,
        }
    }
}
impl MemoryConfig {
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The two things a memory may answer.
#[derive(Clone, Copy, Debug, Default)]
struct Answers {
    prompt: bool,
    recall: bool,
}

struct Running {
    process: Process,
    answers: Answers,
}

#[derive(Default)]
struct Slot {
    running: Option<Running>,
    failures: u32,
    /// Not started again before this.
    rest_until: Option<Instant>,
}

struct Provider {
    name: String,
    source: PathBuf,
    options: Value,
    workspace: PathBuf,
    log_stderr: bool,
    payload_max_bytes: usize,
    init_timeout_ms: u64,
    timeout: Duration,
    max_bytes: usize,
    slot: Mutex<Slot>,
    /// What it last gave as its index: what a turn is told while it cannot
    /// answer.
    index: Lock<String>,
}

impl Provider {
    /// Its process, started if it is not running.
    async fn start(&self) -> Result<Running> {
        let source = entrypoint(&self.source)?;
        let mut process = Process::spawn(&self.workspace, self.log_stderr, self.payload_max_bytes)?;
        let load = json!({"method":"load","source":source,"context":{"workspace":self.workspace,"extension":source,"options":self.options}});
        let manifest = tokio::select! {
            () = deadline(self.init_timeout_ms) => anyhow::bail!("its initialization timed out"),
            loaded = process.exchange(load) => unpack(loaded?)?,
        };
        let offers = |name: &str| {
            manifest["memory"]
                .as_array()
                .is_some_and(|offered| offered.iter().any(|one| one == name))
        };
        let answers = Answers {
            prompt: offers("prompt"),
            recall: offers("recall"),
        };
        anyhow::ensure!(
            answers.prompt || answers.recall,
            "it exports no memory.prompt or memory.recall"
        );
        Ok(Running { process, answers })
    }

    /// Ask it, starting it first when it is not running. Runs in a task of
    /// its own: a turn that stops waiting leaves it to finish, since a call
    /// given up halfway would leave the process answering the wrong one.
    async fn ask(self: Arc<Self>, query: MemoryQuery) -> String {
        let Ok(mut slot) = tokio::time::timeout(self.timeout, self.slot.lock()).await else {
            return String::new();
        };
        if slot.running.is_none() {
            if slot.rest_until.is_some_and(|until| Instant::now() < until) {
                return String::new();
            }
            match self.start().await {
                Ok(running) => slot.running = Some(running),
                Err(error) => {
                    self.failed(&mut slot, &error);
                    return String::new();
                }
            }
        }
        let Some(mut running) = slot.running.take() else {
            return String::new();
        };
        let answers = running.answers;
        let asked = async {
            if answers.prompt {
                match call(&mut running.process, "prompt", json!({})).await? {
                    Ok(index) => {
                        *self.index.lock().unwrap_or_else(PoisonError::into_inner) =
                            self.bounded(&index);
                    }
                    Err(error) => self.warn("prompt", &error),
                }
            }
            if !answers.recall || query.text.is_empty() {
                return anyhow::Ok(String::new());
            }
            let input = json!({"threadId":query.thread_id,"query":query.text});
            match call(&mut running.process, "recall", input).await? {
                Ok(recalled) => Ok(self.bounded(&recalled)),
                Err(error) => {
                    self.warn("recall", &error);
                    Ok(String::new())
                }
            }
        };
        match tokio::time::timeout(self.timeout, asked).await {
            Ok(Ok(recalled)) => {
                slot.running = Some(running);
                slot.failures = 0;
                recalled
            }
            // The process may still be answering: it goes with `running`.
            Ok(Err(error)) => {
                self.failed(&mut slot, &error);
                String::new()
            }
            Err(_) => {
                self.failed(
                    &mut slot,
                    &anyhow::anyhow!("no answer within {} ms", self.timeout.as_millis()),
                );
                String::new()
            }
        }
    }

    fn failed(&self, slot: &mut Slot, error: &anyhow::Error) {
        let pause = FIRST_PAUSE
            .saturating_mul(2_u32.saturating_pow(slot.failures))
            .min(LONGEST_PAUSE);
        slot.failures = slot.failures.saturating_add(1);
        slot.rest_until = Some(Instant::now() + pause);
        tracing::warn!(
            extension = self.name,
            error = %format!("{error:#}"),
            again_in_seconds = pause.as_secs(),
            "a memory extension stopped; chats go on without it"
        );
    }

    fn warn(&self, hook: &str, error: &anyhow::Error) {
        tracing::warn!(extension = self.name, hook, %error, "a memory extension failed");
    }

    /// `text` as a turn may be told it: no control characters, and no longer
    /// than `max_bytes`.
    fn bounded(&self, text: &str) -> String {
        let text: String = text
            .trim()
            .chars()
            .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
            .collect();
        if text.len() <= self.max_bytes {
            return text;
        }
        let mut kept = self.max_bytes.saturating_sub(CUT.len());
        while !text.is_char_boundary(kept) {
            kept -= 1;
        }
        format!("{}{CUT}", &text[..kept])
    }

    fn index(&self) -> String {
        self.index
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// One call. The outer error is the process's, which cannot go on; the inner
/// one is the extension's own, thrown and done with.
async fn call(process: &mut Process, name: &str, input: Value) -> Result<Result<String>> {
    let reply = process
        .exchange(json!({"method":"memory","name":name,"input":input}))
        .await?;
    Ok(unpack(reply).and_then(|value| {
        value
            .as_str()
            .map(str::to_owned)
            .context("the answer is not text")
    }))
}

/// The extensions chosen for memory.
pub struct ExtensionMemory {
    providers: Vec<Arc<Provider>>,
    timeout: Duration,
}

impl ExtensionMemory {
    /// The memory extensions `config`, the global `extensions.json`, chooses;
    /// none when it chooses none, or none that is installed and on. They
    /// start at once, in the background, so the first turn finds them ready.
    #[must_use]
    pub fn new(config: &Config, workspace: &Path) -> Option<Arc<Self>> {
        if !config.enabled || config.memory.providers.is_empty() {
            return None;
        }
        if let Err(error) = bun() {
            tracing::warn!(%error, "memory extensions cannot run");
            return None;
        }
        let timeout = Duration::from_millis(
            config
                .memory
                .timeout_ms
                .clamp(*TIMEOUT_MS.start(), *TIMEOUT_MS.end()),
        );
        let mut providers: Vec<Arc<Provider>> = Vec::new();
        for name in &config.memory.providers {
            if providers.iter().any(|provider| provider.name == *name) {
                continue;
            }
            let Some(entry) = chosen(config, name) else {
                tracing::warn!(
                    extension = name,
                    "extensions.json chooses a memory extension that is not installed or is off"
                );
                continue;
            };
            providers.push(Arc::new(Provider {
                name: name.clone(),
                source: entry.source.clone(),
                options: entry.options.clone(),
                workspace: workspace.to_path_buf(),
                log_stderr: config.log_stderr,
                payload_max_bytes: config.payload_max_bytes.clamp(1, usize::MAX - 1),
                init_timeout_ms: config.init_timeout_ms.unwrap_or(config.timeout_ms),
                timeout,
                max_bytes: config
                    .memory
                    .max_bytes
                    .clamp(*MAX_BYTES.start(), *MAX_BYTES.end()),
                slot: Mutex::default(),
                index: Lock::default(),
            }));
        }
        if providers.is_empty() {
            return None;
        }
        for provider in &providers {
            let provider = provider.clone();
            tokio::spawn(async move {
                let mut slot = provider.slot.lock().await;
                if slot.running.is_none() {
                    match provider.start().await {
                        Ok(running) => slot.running = Some(running),
                        Err(error) => provider.failed(&mut slot, &error),
                    }
                }
            });
        }
        Some(Arc::new(Self { providers, timeout }))
    }

    /// The names of those asked.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.providers
            .iter()
            .map(|provider| provider.name.clone())
            .collect()
    }
}

/// The installed extension `name` names in `config`, if it is on.
fn chosen<'a>(config: &'a Config, name: &str) -> Option<&'a Entry> {
    validate_name(name).ok()?;
    config
        .entries
        .iter()
        .find(|entry| entry.enabled && entry.name.as_deref() == Some(name))
}

#[async_trait]
impl MemoryProvider for ExtensionMemory {
    async fn for_turn(&self, query: &MemoryQuery) -> ProvidedMemory {
        let until = Instant::now() + self.timeout;
        let asked: Vec<_> = self
            .providers
            .iter()
            .map(|provider| tokio::spawn(provider.clone().ask(query.clone())))
            .collect();
        let mut provided = ProvidedMemory::default();
        for (provider, asked) in self.providers.iter().zip(asked) {
            let recalled = match tokio::time::timeout_at(until, asked).await {
                Ok(Ok(recalled)) => recalled,
                Ok(Err(_)) | Err(_) => String::new(),
            };
            add(&mut provided.index, &provider.name, &provider.index());
            add(&mut provided.recalled, &provider.name, &recalled);
        }
        provided
    }
}

/// Add what `name` said to `all`, under its name.
fn add(all: &mut String, name: &str, said: &str) {
    if said.is_empty() {
        return;
    }
    if !all.is_empty() {
        all.push_str("\n\n");
    }
    all.push_str(name);
    all.push_str(":\n");
    all.push_str(said);
}
