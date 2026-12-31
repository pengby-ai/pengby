//! Local servers that rest. A local (stdio) server is a process of its own,
//! and most of a day nobody calls it, so Pengby runs it only around the
//! times it is used: the first request starts it, and one left alone for a
//! while is stopped. What it offers stays known meanwhile, from its last run
//! or from the inventory kept on disk, so the model, the `@` menu and the
//! settings see the same server whether or not its process runs.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use haarness_core::ToolDefinition;
use haarness_protocol::McpConfigureRequest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};

use super::{Kind, WorkerCommand};

/// How long a local server runs unused before it rests.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a server about to rest may take to list what it has not listed
/// yet. One that takes longer rests all the same, and is started when
/// somebody asks for the list.
const LAST_LISTING: Duration = Duration::from_secs(5);
/// An inventory older than this is not used: the server starts once, so a
/// tool a newer version of it brought is found within a day.
const INVENTORY_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Inventories nobody read for this long are of servers since removed or
/// configured differently.
const FORGOTTEN_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A larger inventory is not kept on disk.
const INVENTORY_LIMIT: usize = 4 * 1024 * 1024;
/// Raised when what an inventory holds changes, so older ones are not read.
const INVENTORY_VERSION: u32 = 1;

/// How local servers run unless their own settings say otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalServers {
    /// Start them with Pengby and leave them running.
    pub keep_alive: bool,
    /// How long one that is not kept running may go unused before it is
    /// stopped. Zero never stops it.
    pub idle_timeout: Duration,
}

impl Default for LocalServers {
    fn default() -> Self {
        Self {
            keep_alive: false,
            idle_timeout: IDLE_TIMEOUT,
        }
    }
}

impl LocalServers {
    /// How the process of a server with `config` runs; `None` for a remote
    /// server, which has none.
    pub(super) fn lifetime(self, config: &McpConfigureRequest) -> Option<Lifetime> {
        (config.transport == "stdio").then(|| Lifetime {
            keep_alive: config
                .keep_alive
                .or(config.lazy.map(|lazy| !lazy))
                .unwrap_or(self.keep_alive),
            idle_after: Some(
                config
                    .idle_timeout_secs
                    .map_or(self.idle_timeout, Duration::from_secs),
            )
            .filter(|timeout| !timeout.is_zero()),
        })
    }
}

/// How one local server's process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Lifetime {
    pub keep_alive: bool,
    /// How long it may go unused before it rests; `None` for as long as it
    /// likes.
    idle_after: Option<Duration>,
}

impl Lifetime {
    /// Whether a server that is used as `activity` says has rested long
    /// enough to be stopped.
    pub fn over(self, activity: &Activity) -> bool {
        !self.keep_alive
            && self
                .idle_after
                .zip(activity.unused_for())
                .is_some_and(|(limit, unused)| unused >= limit)
    }
}

/// Take the settings that only say when a server runs out of `config`: with
/// others it is the same server, with the same tools.
pub(super) fn without_lifetime(config: &mut McpConfigureRequest) {
    config.keep_alive = None;
    config.lazy = None;
    config.idle_timeout_secs = None;
}

/// Give `config` the lifetime settings of `other`, the same server's.
pub(super) fn take_lifetime(config: &mut McpConfigureRequest, other: &McpConfigureRequest) {
    config.keep_alive = other.keep_alive;
    config.lazy = other.lazy;
    config.idle_timeout_secs = other.idle_timeout_secs;
}

/// What uses a server's connection now, and when something last did.
#[derive(Debug)]
pub(super) struct Activity {
    requests: AtomicUsize,
    used: parking_lot::Mutex<Instant>,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            requests: AtomicUsize::new(0),
            used: parking_lot::Mutex::new(Instant::now()),
        }
    }
}

impl Activity {
    /// A request on its way to the server, until the guard goes. Taken under
    /// the registry's lock with the connection it uses, so the server cannot
    /// be put to rest in between. One that does not `count` (a client drawing
    /// a menu) holds the server up but does not put its rest off.
    pub fn begin(self: &Arc<Self>, counts: bool) -> Using {
        self.requests.fetch_add(1, Ordering::AcqRel);
        Using {
            activity: Arc::clone(self),
            counts,
        }
    }
    /// The server just started: it was used now.
    pub fn touch(&self) {
        *self.used.lock() = Instant::now();
    }
    /// How long nothing used the server; `None` while something does.
    fn unused_for(&self) -> Option<Duration> {
        (self.requests.load(Ordering::Acquire) == 0).then(|| self.used.lock().elapsed())
    }
}

pub(super) struct Using {
    activity: Arc<Activity>,
    counts: bool,
}

impl Drop for Using {
    fn drop(&mut self) {
        if self.counts {
            self.activity.touch();
        }
        self.activity.requests.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What a server that rests listed besides its tools; `None` for a list it
/// was not asked for or did not give.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Lists {
    resources: Option<Vec<Value>>,
    resource_templates: Option<Vec<Value>>,
    prompts: Option<Vec<Value>>,
}

impl Lists {
    pub fn get(&self, kind: Kind) -> Option<&Vec<Value>> {
        match kind {
            Kind::Resources => self.resources.as_ref(),
            Kind::ResourceTemplates => self.resource_templates.as_ref(),
            Kind::Prompts => self.prompts.as_ref(),
        }
    }

    /// Everything the server behind `worker` lists now, asked for just
    /// before it rests. It answers one without that kind at once.
    pub async fn ask(worker: &mpsc::Sender<WorkerCommand>) -> Self {
        let mut lists = Self::default();
        let _ = tokio::time::timeout(LAST_LISTING, async {
            lists.resources = listed(worker, |reply| WorkerCommand::Resources { reply }).await;
            lists.resource_templates =
                listed(worker, |reply| WorkerCommand::ResourceTemplates { reply }).await;
            lists.prompts = listed(worker, |reply| WorkerCommand::Prompts { reply }).await;
        })
        .await;
        lists
    }
}

async fn listed(
    worker: &mpsc::Sender<WorkerCommand>,
    command: impl FnOnce(oneshot::Sender<haarness_core::CoreResult<Vec<Value>>>) -> WorkerCommand,
) -> Option<Vec<Value>> {
    let (reply, answer) = oneshot::channel();
    worker.send(command(reply)).await.ok()?;
    answer.await.ok()?.ok()
}

/// What a server offered when it last ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Inventory {
    version: u32,
    /// The tools under the server's own names.
    pub tools: Vec<ToolDefinition>,
    /// The server's status line, which names the tools it left out.
    pub detail: Option<String>,
    pub app_tools: Option<u32>,
    /// Whether it declared resources.
    pub resources: bool,
    #[serde(default)]
    pub lists: Lists,
}

impl Inventory {
    pub fn new(
        tools: Vec<ToolDefinition>,
        detail: Option<String>,
        app_tools: Option<u32>,
        resources: bool,
        lists: Lists,
    ) -> Self {
        Self {
            version: INVENTORY_VERSION,
            tools,
            detail,
            app_tools,
            resources,
            lists,
        }
    }
}

/// Where the inventories of a project's local servers are kept: one file
/// each, named by a hash of what the server is started with and the folder it
/// runs in, so other settings, or another project, never read it.
#[derive(Debug, Clone)]
pub(super) struct Inventories {
    folder: PathBuf,
    project: Option<PathBuf>,
}

impl Inventories {
    pub fn new(folder: PathBuf, project: Option<PathBuf>) -> Self {
        Self { folder, project }
    }

    fn path(&self, identity: &[u8; 32]) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(identity);
        if let Some(project) = &self.project {
            hash.update(project.as_os_str().as_encoded_bytes());
        }
        self.folder.join(format!("{:x}.json", hash.finalize()))
    }

    /// The inventory of the server with `identity`, unless there is none from
    /// the last day or it cannot be read.
    pub fn load(&self, identity: &[u8; 32]) -> Option<Inventory> {
        let path = self.path(identity);
        let saved = std::fs::metadata(&path).ok()?.modified().ok()?;
        // One dated in the future (the clock was set back) is not trusted.
        let age = SystemTime::now().duration_since(saved).ok()?;
        if age >= INVENTORY_AGE {
            return None;
        }
        let inventory: Inventory = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
        (inventory.version == INVENTORY_VERSION).then_some(inventory)
    }

    /// Keep `inventory` for the next start of Pengby. A failure costs only
    /// that start: the server is then asked again.
    pub fn save(&self, identity: &[u8; 32], inventory: &Inventory) {
        let path = self.path(identity);
        if let Err(error) = self.write(&path, inventory) {
            tracing::debug!(%error, "an MCP server's inventory was not saved");
        }
    }

    fn write(&self, path: &Path, inventory: &Inventory) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(inventory)?;
        if bytes.len() > INVENTORY_LIMIT {
            return Err(std::io::Error::other("it is too large"));
        }
        std::fs::create_dir_all(&self.folder)?;
        self.forget_old();
        // Written aside and moved, so another Pengby never reads half.
        let part = path.with_extension(format!("{}.part", uuid::Uuid::now_v7()));
        let written = private_file(&part)
            .and_then(|mut file| std::io::Write::write_all(&mut file, &bytes))
            .and_then(|()| std::fs::rename(&part, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        written
    }

    fn forget_old(&self) {
        let Ok(files) = std::fs::read_dir(&self.folder) else {
            return;
        };
        for file in files.flatten() {
            let old = file
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|saved| SystemTime::now().duration_since(saved).ok())
                .is_some_and(|age| age >= FORGOTTEN_AFTER);
            if old {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}

/// A new file only its owner reads: a server's descriptions are its own.
fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn local(settings: Value) -> McpConfigureRequest {
        let mut config = json!({"transport":"stdio","command":"server"});
        for (key, value) in settings.as_object().unwrap() {
            config[key] = value.clone();
        }
        serde_json::from_value(config).unwrap()
    }

    #[test]
    fn a_server_s_own_settings_win_over_the_general_ones() {
        let resting = LocalServers::default();
        let kept = LocalServers {
            keep_alive: true,
            ..resting
        };
        let keeps = |general: LocalServers, settings: Value| {
            general.lifetime(&local(settings)).unwrap().keep_alive
        };
        assert!(!keeps(resting, json!({})));
        assert!(keeps(kept, json!({})));
        assert!(keeps(resting, json!({"keepAlive":true})));
        assert!(keeps(resting, json!({"keep_alive":true,"lazy":true})));
        assert!(keeps(resting, json!({"lazy":false})));
        assert!(!keeps(kept, json!({"lazy":true})));
        assert!(!keeps(kept, json!({"keepAlive":false})));

        let idle = |settings: Value| resting.lifetime(&local(settings)).unwrap().idle_after;
        assert_eq!(idle(json!({})), Some(Duration::from_secs(300)));
        assert_eq!(
            idle(json!({"idle_timeout_secs":20})),
            Some(Duration::from_secs(20))
        );
        assert_eq!(idle(json!({"idleTimeoutSecs":0})), None);

        let mut remote = local(json!({"keepAlive":true}));
        remote.transport = "streamable_http".into();
        assert_eq!(resting.lifetime(&remote), None);
    }

    #[test]
    fn a_server_in_use_or_kept_running_is_never_over() {
        let over = |settings: Value, activity: &Activity| {
            LocalServers {
                keep_alive: false,
                idle_timeout: Duration::from_nanos(1),
            }
            .lifetime(&local(settings))
            .unwrap()
            .over(activity)
        };
        let activity = Arc::new(Activity::default());
        std::thread::sleep(Duration::from_millis(2));
        assert!(over(json!({}), &activity));
        assert!(!over(json!({"keepAlive":true}), &activity));
        assert!(!over(json!({"idleTimeoutSecs":0}), &activity));
        assert!(!over(json!({"idleTimeoutSecs":60}), &activity));
        let first = activity.begin(true);
        let second = activity.begin(false);
        assert!(!over(json!({}), &activity));
        drop(first);
        assert!(!over(json!({}), &activity));
        drop(second);
        std::thread::sleep(Duration::from_millis(2));
        assert!(over(json!({}), &activity));
    }

    #[test]
    fn an_inventory_is_read_back_only_for_the_same_server_and_project() {
        let root = std::env::temp_dir().join(format!("haarness-mcp-inv-{}", uuid::Uuid::now_v7()));
        let kept = Inventories::new(root.clone(), Some("/projects/one".into()));
        let inventory = Inventory::new(
            vec![ToolDefinition {
                name: "read".into(),
                description: "Reads".into(),
                input_schema: json!({"type":"object"}),
            }],
            Some("1 tools discovered".into()),
            Some(1),
            true,
            Lists {
                prompts: Some(vec![json!({"name":"review"})]),
                ..Lists::default()
            },
        );
        assert_eq!(kept.load(&[1; 32]), None);
        kept.save(&[1; 32], &inventory);
        assert_eq!(kept.load(&[1; 32]).as_ref(), Some(&inventory));
        assert_eq!(kept.load(&[2; 32]), None);
        let other = Inventories::new(root.clone(), Some("/projects/two".into()));
        assert_eq!(other.load(&[1; 32]), None);

        // One of yesterday is asked for again, and a damaged one is not read.
        let path = kept.path(&[1; 32]);
        let yesterday = SystemTime::now() - INVENTORY_AGE;
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(yesterday)
            .unwrap();
        assert_eq!(kept.load(&[1; 32]), None);
        std::fs::write(&path, "{\"version\":1,").unwrap();
        assert_eq!(kept.load(&[1; 32]), None);

        // Those nobody used for a month go when another is saved.
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() - FORGOTTEN_AFTER)
            .unwrap();
        kept.save(&[3; 32], &inventory);
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }
}
