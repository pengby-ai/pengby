//! What can be known about the engines on this machine.
//!
//! [`Detector::statuses`] only looks at files and is cheap enough for every
//! start. [`Detector::probe`] starts the engine and asks it, which happens
//! when a person opens or refreshes its settings.

use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use chrono::Utc;
use haarness_core::{EngineChoice, EngineFit};
use haarness_protocol::{
    EngineAuthInfo, EngineAuthStatus, EngineInfo, EngineInstanceConfig, EngineProtocol,
    EngineQuotaWindow, EngineStatus, EngineSwitch, UsageBillingKind,
};
use parking_lot::Mutex;

use crate::{
    catalog::{self, CatalogEntry, SignInMark},
    choice::{self, Offer},
    driver::{self, Probed, parse_antigravity_usage},
    env,
    error::{HarnessError, HarnessResult},
    instance::EngineInstance,
    probe_sessions::ProbeSessions,
    supervisor::{ProcessObserver, Supervised},
};

/// How long a probe may take, whatever it still waits for.
pub const PROBE_LIMIT: Duration = Duration::from_secs(10);
/// How long what the files say is taken to still be so.
const LOOK_AGAIN: Duration = Duration::from_secs(15);
/// The most of a command's output that is read.
const OUTPUT_LIMIT: usize = 1024 * 1024;
/// A settings file past this size is not searched for a sign-in.
const MARK_LIMIT: u64 = 64 * 1024 * 1024;

/// The program `instance` runs, if it is on this machine.
pub fn find_program(instance: &EngineInstance) -> Option<PathBuf> {
    Search::new(instance).program()
}

/// Like [`find_program`], with what to do about a missing one.
pub fn require_program(instance: &EngineInstance) -> HarnessResult<PathBuf> {
    find_program(instance).ok_or_else(|| not_installed(instance))
}

fn not_installed(instance: &EngineInstance) -> HarnessError {
    let hint = match (instance.config.command.as_deref(), instance.entry) {
        (Some(command), _) => format!("Its command \"{command}\" was not found."),
        (None, Some(entry)) => entry.install_hint.to_owned(),
        (None, None) => "It has no command.".to_owned(),
    };
    HarnessError::NotInstalled {
        engine: instance.name.clone(),
        hint,
    }
}

/// Where to look for an engine's program.
struct Search<'a> {
    instance: &'a EngineInstance,
    named: Option<PathBuf>,
    folders: Vec<PathBuf>,
    home: Option<PathBuf>,
}

impl<'a> Search<'a> {
    fn new(instance: &'a EngineInstance) -> Self {
        let home = haarness_protocol::home_dir();
        let own_path = instance.config.env.as_ref().and_then(|env| env.get("PATH"));
        let path = own_path
            .map(Into::into)
            .or_else(|| std::env::var_os("PATH"));
        Self {
            instance,
            named: instance
                .entry
                .and_then(|entry| std::env::var_os(entry.env_override))
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
            folders: path
                .iter()
                .flat_map(std::env::split_paths)
                // One relative to the current folder would let a project
                // supply the program.
                .filter(|folder| folder.is_absolute())
                .chain(env::usual_folders(home.as_deref()))
                .collect(),
            home,
        }
    }

    fn program(&self) -> Option<PathBuf> {
        let command = self.instance.config.command.as_deref().map(str::trim);
        if let Some(command) = command.filter(|command| !command.is_empty()) {
            let path = env::expand_home(command, self.home.as_deref());
            if path.is_absolute() {
                return runnable(&path);
            }
            // A name is looked up; `./engine` depends on where Pengby runs.
            let is_name = path.components().count() == 1 && !command.starts_with('.');
            return is_name.then(|| self.in_folders(command, None)).flatten();
        }
        if let Some(named) = &self.named {
            return named.is_absolute().then(|| runnable(named)).flatten();
        }
        let entry = self.instance.entry?;
        entry
            .binary_candidates
            .iter()
            .find_map(|name| self.in_folders(name, Some(entry)))
    }

    fn in_folders(&self, name: &str, entry: Option<&CatalogEntry>) -> Option<PathBuf> {
        let shared = entry
            .and_then(|entry| entry.shared_name)
            .filter(|(shared, _)| *shared == name);
        self.folders
            .iter()
            .filter_map(|folder| runnable(&folder.join(name)))
            .find(|program| {
                shared.is_none_or(|(_, word)| {
                    dunce::canonicalize(program)
                        .is_ok_and(|real| real.to_string_lossy().to_lowercase().contains(word))
                })
            })
    }
}

/// `path` if it is a program, with the extension Windows programs have.
fn runnable(path: &Path) -> Option<PathBuf> {
    if cfg!(windows) && path.extension().is_none() {
        return ["exe", "cmd", "bat"]
            .iter()
            .map(|extension| path.with_extension(extension))
            .find(|path| path.is_file());
    }
    let about = path.metadata().ok()?;
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        about.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = true;
    (about.is_file() && executable).then(|| path.to_path_buf())
}

/// A sign-in as far as files and settings show it. That none is seen does
/// not mean there is none: a system keychain is not asked.
fn signed_in(instance: &EngineInstance, home: Option<&Path>) -> EngineAuthInfo {
    let methods = instance
        .entry
        .map_or_else(Vec::new, CatalogEntry::auth_methods);
    let Some(entry) = instance.entry else {
        return EngineAuthInfo::default();
    };
    let own_key = instance.config.env.as_ref().is_some_and(|env| {
        entry
            .account_env
            .iter()
            .any(|name| name.ends_with("_KEY") && env.get(*name).is_some_and(|key| !key.is_empty()))
    });
    let folder = instance.config.config_dir.as_deref().map(|folder| {
        let folder = env::expand_home(folder, home);
        match (entry.config_dir, home) {
            (catalog::ConfigDir::Argument { inside, .. }, Some(home)) if folder.is_relative() => {
                home.join(inside).join(folder)
            }
            _ => folder,
        }
    });
    let found = entry.sign_in_marks.iter().any(|mark| match &folder {
        Some(folder) => is_marked(&folder.join(mark.in_config_dir), mark),
        None => home.is_some_and(|home| is_marked(&home.join(mark.usual), mark)),
    });
    EngineAuthInfo {
        status: if own_key || found {
            EngineAuthStatus::Authenticated
        } else {
            EngineAuthStatus::Unknown
        },
        methods,
        plan: None,
        billing_kind: own_key.then_some(UsageBillingKind::ApiMetered),
    }
}

#[allow(clippy::zero_sized_map_values)]
fn is_marked(file: &Path, mark: &SignInMark) -> bool {
    let Some(key) = mark.key else {
        return file
            .metadata()
            .is_ok_and(|about| about.is_file() && about.len() > 0);
    };
    if file
        .metadata()
        .map_or(true, |about| about.len() > MARK_LIMIT)
    {
        return false;
    }
    // Only the names are kept; every value is passed over.
    std::fs::read(file)
        .ok()
        .and_then(|text| {
            serde_json::from_slice::<HashMap<String, serde::de::IgnoredAny>>(&text).ok()
        })
        .is_some_and(|settings| settings.contains_key(key))
}

/// A program file, so a version is asked for again once it was replaced.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Build {
    real: PathBuf,
    changed: Option<SystemTime>,
    size: u64,
}

impl Build {
    fn of(program: &Path) -> Option<Self> {
        let real = dunce::canonicalize(program).ok()?;
        let about = real.metadata().ok()?;
        Some(Self {
            changed: about.modified().ok(),
            size: about.len(),
            real,
        })
    }
}

#[derive(Debug, Clone)]
struct Seen {
    at: Instant,
    program: Option<PathBuf>,
    build: Option<Build>,
    auth: EngineAuthInfo,
}

type ProbeResult = Result<Arc<Probed>, String>;

fn offer<'a>(instance: &'a EngineInstance, probed: Option<&'a Probed>) -> Offer<'a> {
    Offer {
        engine: &instance.name,
        models: probed.map_or(&[], |probed| &probed.models),
        default_model: probed.and_then(|probed| probed.default_model.as_deref()),
        levels_guessed: probed.is_some_and(|probed| probed.levels_guessed),
        takes_unlisted: probed.is_some_and(|probed| probed.takes_unlisted),
    }
}

/// Whether what was learned of an engine set up as `one` holds for `other`:
/// which model it is to run, and who may use it, changes nothing about it.
fn same_program(one: &EngineInstanceConfig, other: &EngineInstanceConfig) -> bool {
    let about = |config: &EngineInstanceConfig| EngineInstanceConfig {
        enabled: None,
        direct: None,
        delegate: None,
        auto_delegate: None,
        name: None,
        model: None,
        effort: None,
        mode: None,
        host_mcp: None,
        ..config.clone()
    };
    about(one) == about(other)
}

/// Finds engines and remembers what it found.
#[derive(Default)]
pub struct Detector {
    seen: Mutex<HashMap<String, (EngineInstance, Seen)>>,
    versions: Mutex<HashMap<Build, String>>,
    /// The last probe of each engine, with the settings it ran with.
    probed: Mutex<HashMap<String, (EngineInstance, ProbeResult)>>,
    /// The sessions agents are probed in, one for each account.
    sessions: ProbeSessions,
}

impl Detector {
    pub fn new() -> Self {
        Self::default()
    }

    /// A detector that keeps in `file` which session each agent was probed
    /// in, to go back to it after a restart instead of opening another.
    pub fn keeping_sessions_in(file: PathBuf) -> Self {
        Self {
            sessions: ProbeSessions::in_file(file),
            ..Self::default()
        }
    }

    /// Forgets what the files said, for a refresh.
    pub fn look_again(&self) {
        self.seen.lock().clear();
    }

    fn look(&self, instance: &EngineInstance) -> Seen {
        if let Some((as_set_up, seen)) = self.seen.lock().get(&instance.id)
            && seen.at.elapsed() < LOOK_AGAIN
            && as_set_up.config == instance.config
        {
            return seen.clone();
        }
        let search = Search::new(instance);
        let program = search.program();
        let seen = Seen {
            at: Instant::now(),
            build: program.as_deref().and_then(Build::of),
            auth: signed_in(instance, search.home.as_deref()),
            program,
        };
        self.seen
            .lock()
            .insert(instance.id.clone(), (instance.clone(), seen.clone()));
        seen
    }

    fn version(&self, seen: &Seen) -> Option<String> {
        self.versions.lock().get(seen.build.as_ref()?).cloned()
    }

    /// Whether `instance` is on, going by its settings, its files and what it
    /// last said of its sign-in. Nothing is started to find out. Whatever
    /// offers, lists or starts an engine goes by this.
    pub fn switch(&self, instance: &EngineInstance) -> EngineSwitch {
        let seen = self.look(instance);
        let (auth, _) = self.learned(instance, &seen);
        instance.switch(seen.program.is_some(), auth.status)
    }

    /// Every engine's status from files alone; nothing is started. A version
    /// is there once [`Self::read_versions`] or a probe has read it.
    pub fn statuses(&self, instances: &[EngineInstance]) -> Vec<EngineStatus> {
        instances
            .iter()
            .map(|instance| {
                let seen = self.look(instance);
                let (auth, error) = self.learned(instance, &seen);
                EngineStatus {
                    id: instance.id.clone(),
                    available: seen.program.is_some(),
                    enabled: instance.switch(seen.program.is_some(), auth.status).enabled,
                    version: self.version(&seen),
                    auth,
                    checked_at: Utc::now(),
                    error,
                }
            })
            .collect()
    }

    /// The sign-in and error to show: the last probe's, while the settings
    /// are still those it ran with.
    fn learned(&self, instance: &EngineInstance, seen: &Seen) -> (EngineAuthInfo, Option<String>) {
        if seen.program.is_none() {
            return (seen.auth.clone(), Some(not_installed(instance).to_string()));
        }
        match self.last_probe(instance) {
            Some(Ok(probed)) => {
                let mut auth = probed.auth.clone();
                for method in &seen.auth.methods {
                    if auth.methods.iter().all(|known| known.id != method.id) {
                        auth.methods.push(method.clone());
                    }
                }
                (auth, None)
            }
            Some(Err(error)) => (seen.auth.clone(), Some(error)),
            None => (seen.auth.clone(), None),
        }
    }

    fn last_probe(&self, instance: &EngineInstance) -> Option<ProbeResult> {
        let probed = self.probed.lock();
        let (as_set_up, result) = probed.get(&instance.id)?;
        same_program(&as_set_up.config, &instance.config).then(|| result.clone())
    }

    /// The model `instance` runs when neither a chat nor its settings name
    /// one, as its last probe told.
    pub fn own_model(&self, instance: &EngineInstance) -> Option<String> {
        let probed = self.last_probe(instance)?.ok()?;
        probed.default_model.clone()
    }

    /// The model and effort `instance` runs with when `asked` ask for them
    /// before its settings do (see [`choice::settle`]), going by its last
    /// probe.
    pub fn settle(
        &self,
        instance: &EngineInstance,
        asked: &[EngineChoice],
    ) -> HarnessResult<EngineFit> {
        let probed = self.last_probe(instance).and_then(Result::ok);
        let config = &instance.config;
        let set = EngineChoice::new(config.model.as_deref(), config.effort.as_deref());
        choice::settle(offer(instance, probed.as_deref()), asked, &set)
    }

    /// `effort` as `instance` spells it, where one of its models takes it:
    /// one to go with whatever model runs.
    pub fn settle_effort(
        &self,
        instance: &EngineInstance,
        effort: &str,
    ) -> HarnessResult<EngineFit> {
        let probed = self.last_probe(instance).and_then(Result::ok);
        let effort = choice::any_effort(offer(instance, probed.as_deref()), effort)?;
        Ok(EngineFit {
            effort: Some(effort),
            ..EngineFit::default()
        })
    }

    /// Whether `instance` has told its models, as it is set up now.
    pub fn knows_models(&self, instance: &EngineInstance) -> bool {
        matches!(self.last_probe(instance), Some(Ok(probed)) if !probed.models.is_empty())
    }

    /// Asks the programs whose version is not known for it (`--version`),
    /// all at once. Programs a person described themselves are left alone:
    /// what they do with that argument is not known.
    pub async fn read_versions(
        &self,
        instances: &[EngineInstance],
        observer: &Arc<dyn ProcessObserver>,
    ) {
        let reads = instances.iter().map(|instance| async {
            let seen = self.look(instance);
            if let (Some(entry), Some(program), None) =
                (instance.entry, &seen.program, self.version(&seen))
            {
                self.read_version(instance, entry, program, &seen, observer)
                    .await;
            }
        });
        futures::future::join_all(reads).await;
    }

    async fn read_version(
        &self,
        instance: &EngineInstance,
        entry: &CatalogEntry,
        program: &Path,
        seen: &Seen,
        observer: &Arc<dyn ProcessObserver>,
    ) {
        let folder = std::env::temp_dir();
        let printed = output(instance, program, &folder, &["--version"], observer).await;
        let version = printed.ok().as_deref().and_then(version_in);
        if let (Some(version), Some(build)) = (version, &seen.build) {
            self.versions.lock().insert(build.clone(), version);
        } else {
            tracing::debug!(engine = entry.driver_id, "it did not say its version");
        }
    }

    /// Everything known about `instance` without starting it.
    pub fn info(&self, instance: &EngineInstance) -> EngineInfo {
        let seen = self.look(instance);
        let (auth, error) = self.learned(instance, &seen);
        let switch = instance.switch(seen.program.is_some(), auth.status);
        let probed = self.last_probe(instance).and_then(Result::ok);
        let probed = probed.as_deref();
        let entry = instance.entry;
        let known_modes = || {
            let modes = entry.map_or(&[][..], |entry| entry.default_modes);
            modes.iter().map(catalog::Mode::option).collect()
        };
        EngineInfo {
            id: instance.id.clone(),
            driver_id: instance.driver_id().to_owned(),
            name: instance.name.clone(),
            description: entry
                .map_or("An engine you added.", |entry| entry.description)
                .into(),
            protocol: instance.protocol,
            builtin: entry.is_some(),
            available: seen.program.is_some(),
            enabled: switch.enabled,
            auto_enabled: switch.auto_enabled,
            auto_delegate: instance.config.takes_work_unasked(switch),
            direct_enabled: instance.config.runs_chats(switch),
            delegate_enabled: instance.config.takes_delegated_work(switch),
            host_mcp: instance.config.offers_host_tools(),
            aliases: instance.names(),
            config_dir: instance.config.config_dir.clone(),
            removable: instance.removable(),
            binary: seen
                .program
                .as_ref()
                .map(|program| program.display().to_string())
                .or_else(|| instance.config.command.clone())
                .or_else(|| entry.map(|entry| entry.binary_candidates[0].to_owned())),
            version: self
                .version(&seen)
                .or_else(|| probed.and_then(|probed| probed.version.clone())),
            install_hint: entry.map(|entry| entry.install_hint.to_owned()),
            sandbox_description: entry
                .map_or(catalog::ASKS_PENGBY, |entry| entry.sandbox_description)
                .into(),
            continuation_group: instance.continuation_group(),
            auth_status: auth.status,
            auth_methods: auth.methods,
            capabilities: probed
                .and_then(|probed| probed.capabilities.clone())
                .unwrap_or_else(|| instance.capabilities()),
            models: probed
                .map(|probed| probed.models.clone())
                .unwrap_or_default(),
            model: instance.config.model.clone(),
            effort: instance.config.effort.clone(),
            default_model: instance
                .config
                .model
                .clone()
                .or_else(|| probed.and_then(|probed| probed.default_model.clone())),
            modes: probed
                .map(|probed| probed.modes.clone())
                .filter(|modes| !modes.is_empty())
                .unwrap_or_else(known_modes),
            default_mode: instance
                .config
                .mode
                .clone()
                .or_else(|| probed.and_then(|probed| probed.default_mode.clone())),
            quotas: probed
                .map(|probed| probed.quotas.clone())
                .unwrap_or_default(),
            error,
        }
    }

    /// Starts `instance` and asks for its version, sign-in, models, modes
    /// and limits. It is given no task, and works in an empty folder. What
    /// has not come after [`PROBE_LIMIT`] is left out.
    pub async fn probe(
        &self,
        instance: &EngineInstance,
        observer: &Arc<dyn ProcessObserver>,
    ) -> EngineInfo {
        self.seen.lock().remove(&instance.id);
        let seen = self.look(instance);
        let result = match &seen.program {
            None => Err(not_installed(instance)),
            Some(program) => {
                let version = async {
                    if let (Some(entry), None) = (instance.entry, self.version(&seen)) {
                        self.read_version(instance, entry, program, &seen, observer)
                            .await;
                    }
                };
                let asked = ask(instance, program, observer, &self.sessions);
                tokio::join!(asked, version).0
            }
        };
        let result = result.map(Arc::new).map_err(|error| error.to_string());
        self.probed
            .lock()
            .insert(instance.id.clone(), (instance.clone(), result));
        self.info(instance)
    }
}

async fn ask(
    instance: &EngineInstance,
    program: &Path,
    observer: &Arc<dyn ProcessObserver>,
    sessions: &ProbeSessions,
) -> HarnessResult<Probed> {
    let folder = tempfile::Builder::new()
        .prefix("pengby-engine-")
        .tempdir()
        .map_err(|error| HarnessError::Start {
            engine: instance.name.clone(),
            detail: error.to_string(),
        })?;
    let cwd = dunce::canonicalize(folder.path()).unwrap_or_else(|_| folder.path().to_path_buf());
    let asked = async {
        let observer = observer.clone();
        // Whatever is still running when the time is up is dropped, which
        // stops its process group.
        let asked = tokio::time::timeout(PROBE_LIMIT, async {
            match instance.protocol {
                EngineProtocol::ClaudeStream => {
                    driver::probe_claude(instance, program, &cwd, observer).await
                }
                EngineProtocol::CodexAppServer => {
                    driver::probe_codex(instance, program, &cwd, observer).await
                }
                EngineProtocol::Acp => {
                    driver::probe_acp(instance, program, &cwd, observer, sessions).await
                }
                EngineProtocol::PiRpc => driver::probe_pi(instance, program, &cwd, observer).await,
            }
        });
        asked.await.unwrap_or_else(|_| {
            Err(HarnessError::Timeout {
                engine: instance.name.clone(),
                waiting_for: "its models and sign-in",
            })
        })
    };
    let (probed, quotas) =
        tokio::join!(asked, antigravity_quotas(instance, program, &cwd, observer));
    let mut probed = probed?;
    if !quotas.is_empty() {
        probed.quotas = quotas;
    }
    Ok(probed)
}

/// Antigravity tells its limits through a command only, and only those of
/// its usual account.
async fn antigravity_quotas(
    instance: &EngineInstance,
    program: &Path,
    cwd: &Path,
    observer: &Arc<dyn ProcessObserver>,
) -> Vec<EngineQuotaWindow> {
    if instance.driver_id() != "antigravity" || instance.config.config_dir.is_some() {
        return Vec::new();
    }
    match output(instance, program, cwd, &["usage"], observer).await {
        Ok(printed) => parse_antigravity_usage(&printed),
        Err(error) => {
            tracing::debug!(%error, "Antigravity did not tell its limits");
            Vec::new()
        }
    }
}

/// Runs `program` with just `args` and returns what it prints.
async fn output(
    instance: &EngineInstance,
    program: &Path,
    cwd: &Path,
    args: &[&str],
    observer: &Arc<dyn ProcessObserver>,
) -> HarnessResult<String> {
    let mut launch = instance.launch(program.to_path_buf(), cwd, [])?;
    launch.args = args.iter().map(|arg| (*arg).to_owned()).collect();
    let (process, messages) = Supervised::spawn(&launch, observer.clone())?;
    process.close_input();
    let run = async {
        let printed = messages.text(OUTPUT_LIMIT).await;
        (process.exited().await, printed)
    };
    match tokio::time::timeout(PROBE_LIMIT, run).await {
        Ok((0, printed)) => Ok(printed),
        Ok(_) => Err(process.exited_error()),
        Err(_) => {
            process.terminate().await;
            Err(HarnessError::Timeout {
                engine: instance.name.clone(),
                waiting_for: "a command",
            })
        }
    }
}

/// The first word in `printed` that reads like a version.
fn version_in(printed: &str) -> Option<String> {
    printed
        .split(|character: char| character.is_whitespace() || matches!(character, '(' | ')' | ','))
        .map(|word| word.strip_prefix('v').unwrap_or(word))
        .find(|word| {
            word.len() <= 64
                && word.starts_with(|first: char| first.is_ascii_digit())
                && word.contains('.')
                && word.chars().all(|character| {
                    character.is_ascii_alphanumeric() || ".-+_".contains(character)
                })
        })
        .map(ToOwned::to_owned)
}

/// Whether a program with this name is on `PATH` or in a usual folder.
pub(crate) fn has_tool(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(OsStr::new(&path))
        .filter(|folder| folder.is_absolute())
        .chain(env::usual_folders(haarness_protocol::home_dir().as_deref()))
        .any(|folder| runnable(&folder.join(name)).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_protocol::EngineInstanceConfig;

    fn engine(id: &str, json: &str) -> EngineInstance {
        let config: EngineInstanceConfig = serde_json::from_str(json).unwrap();
        EngineInstance::new(id, config).unwrap()
    }

    #[test]
    fn versions_are_read_from_what_programs_say() {
        for (printed, version) in [
            ("2.1.358 (Claude Code)\n", Some("2.1.358")),
            ("codex-cli 0.177.3", Some("0.177.3")),
            ("1.6.5\n", Some("1.6.5")),
            (
                "tool v3.0.0-beta.2+x86, built 2026",
                Some("3.0.0-beta.2+x86"),
            ),
            ("no version here. Really", None),
            ("", None),
        ] {
            assert_eq!(version_in(printed).as_deref(), version, "{printed}");
        }
    }

    #[cfg(unix)]
    fn program(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\necho 'engine 4.5.6'\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn programs_are_found_by_path_name_and_never_beside_the_project() {
        let folder = tempfile::tempdir().unwrap();
        let bin = folder.path().join("bin");
        program(&bin.join("mine"));
        program(&bin.join("agent"));
        std::fs::write(bin.join("notes"), "not a program").unwrap();
        let path = bin.display();
        let find = |id: &str, command: &str, path: &str| {
            let json = serde_json::json!({"command": command, "env": {"PATH": path}});
            find_program(&engine(id, &json.to_string()))
        };
        let there = path.to_string();
        assert_eq!(find("x", "mine", &there), Some(bin.join("mine")));
        assert_eq!(
            find("x", &format!("{path}/mine"), ""),
            Some(bin.join("mine"))
        );
        assert_eq!(find("x", &format!("{path}/notes"), ""), None);
        assert_eq!(find("x", "./mine", &there), None);
        assert_eq!(find("x", "bin/mine", &there), None);
        assert_eq!(find("x", "mine", "bin:."), None);
        // Some other program called `agent` is not Cursor's.
        let json = serde_json::json!({"env": {"PATH": there}}).to_string();
        let cursor = engine("cursor", &json);
        assert_ne!(find_program(&cursor), Some(bin.join("agent")));
        let real = folder.path().join("cursor-agent-files/agent");
        program(&real);
        std::fs::remove_file(bin.join("agent")).unwrap();
        std::os::unix::fs::symlink(&real, bin.join("agent")).unwrap();
        if !has_tool("cursor-agent") {
            assert_eq!(find_program(&cursor), Some(bin.join("agent")));
        }
        let missing = require_program(&engine("x", r#"{"command": "/nowhere/x"}"#));
        assert!(missing.unwrap_err().to_string().contains("/nowhere/x"));
    }

    #[test]
    fn a_sign_in_is_seen_by_its_mark_and_never_ruled_out() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let status = |instance: &EngineInstance| signed_in(instance, Some(home)).status;
        let claude = engine("claude-code", "{}");
        assert_eq!(status(&claude), EngineAuthStatus::Unknown);
        std::fs::write(home.join(".claude.json"), r#"{"projects": {}}"#).unwrap();
        assert_eq!(status(&claude), EngineAuthStatus::Unknown);
        std::fs::write(home.join(".claude.json"), r#"{"oauthAccount": {"x": 1}}"#).unwrap();
        assert_eq!(status(&claude), EngineAuthStatus::Authenticated);

        // Another account has marks of its own.
        let work = engine(
            "work",
            r#"{"driver": "codex", "configDir": "~/.codex-work"}"#,
        );
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), "{}").unwrap();
        assert_eq!(
            status(&engine("codex", "{}")),
            EngineAuthStatus::Authenticated
        );
        assert_eq!(status(&work), EngineAuthStatus::Unknown);
        std::fs::create_dir_all(home.join(".codex-work")).unwrap();
        std::fs::write(home.join(".codex-work/auth.json"), "{}").unwrap();
        assert_eq!(status(&work), EngineAuthStatus::Authenticated);
        std::fs::create_dir_all(home.join(".gemini/work")).unwrap();
        std::fs::write(home.join(".gemini/work/antigravity-oauth-token"), "t").unwrap();
        let google = engine("g", r#"{"driver": "antigravity", "configDir": "work"}"#);
        assert_eq!(status(&google), EngineAuthStatus::Authenticated);

        let key = engine(
            "k",
            r#"{"driver": "codex", "env": {"OPENAI_API_KEY": "k"}}"#,
        );
        let auth = signed_in(&key, None);
        assert_eq!(auth.billing_kind, Some(UsageBillingKind::ApiMetered));
        assert!(!auth.methods.is_empty());
    }

    /// The whole rule, by files alone: what the person set, else whether an
    /// engine that comes with Pengby is here and signed in.
    #[cfg(unix)]
    #[test]
    fn a_known_engine_found_signed_in_is_on_until_the_person_says_otherwise() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        program(&path("engine"));
        for account in ["signed-in", "signed-out"] {
            std::fs::create_dir(path(account)).unwrap();
        }
        std::fs::write(path("signed-in/auth.json"), "{}").unwrap();
        let settings = |program: &str, account: &str, enabled: Option<bool>| {
            serde_json::json!({
                "command": path(program), "configDir": path(account), "enabled": enabled,
            })
        };
        let detector = Detector::new();
        let look = |id: &str, settings: &serde_json::Value| {
            let instance = engine(id, &settings.to_string());
            let info = detector.info(&instance);
            // Every way to ask gives the same answer, and none starts it.
            let switch = detector.switch(&instance);
            let status = detector.statuses(std::slice::from_ref(&instance)).remove(0);
            assert_eq!(
                (info.enabled, info.auto_enabled),
                (switch.enabled, switch.auto_enabled)
            );
            assert_eq!(status.enabled, switch.enabled);
            assert_eq!(info.direct_enabled, switch.enabled);
            assert_eq!(info.delegate_enabled, switch.enabled);
            assert!(!info.auto_delegate && info.version.is_none(), "{id}");
            (info.enabled, info.auto_enabled)
        };
        let (on, off, by_itself) = (true, false, true);
        for (program, account, enabled, expected) in [
            ("engine", "signed-in", None, (on, by_itself)),
            ("engine", "signed-out", None, (off, !by_itself)),
            ("not-here", "signed-in", None, (off, !by_itself)),
            ("engine", "signed-in", Some(false), (off, !by_itself)),
            ("engine", "signed-in", Some(true), (on, !by_itself)),
            ("engine", "signed-out", Some(true), (on, !by_itself)),
        ] {
            let found = look("codex", &settings(program, account, enabled));
            assert_eq!(found, expected, "{program}, {account}, {enabled:?}");
        }

        // Another account of a known engine, and a program of the person's
        // own (as the registry's are), are theirs to turn on.
        let mut second = settings("engine", "signed-in", None);
        second["driver"] = "codex".into();
        assert_eq!(look("codex-work", &second), (off, !by_itself));
        let mine = serde_json::json!({"command": path("engine"), "protocol": "acp"});
        assert_eq!(look("mine", &mine), (off, !by_itself));
    }

    #[test]
    fn looking_at_every_engine_starts_nothing_and_is_quick() {
        let all: Vec<_> = EngineInstance::all(&std::collections::BTreeMap::new())
            .into_iter()
            .map(|(_, instance)| instance.unwrap())
            .collect();
        let detector = Detector::new();
        detector.statuses(&all);
        let again = Instant::now();
        let statuses = detector.statuses(&all);
        assert!(again.elapsed() < Duration::from_millis(50));
        assert_eq!(statuses.len(), all.len());
        for status in statuses {
            assert!(status.version.is_none());
            assert_eq!(status.available, status.error.is_none(), "{}", status.id);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_version_is_read_once_until_the_program_changes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("codex");
        program(&path);
        let codex = engine(
            "codex",
            &serde_json::json!({"command": path, "enabled": true}).to_string(),
        );
        let all = [codex];
        let detector = Detector::new();
        let observer: Arc<dyn ProcessObserver> = Arc::new(crate::supervisor::Unobserved);
        assert_eq!(detector.statuses(&all)[0].version, None);
        detector.read_versions(&all, &observer).await;
        assert_eq!(detector.statuses(&all)[0].version.as_deref(), Some("4.5.6"));
        assert_eq!(detector.info(&all[0]).version.as_deref(), Some("4.5.6"));
        std::fs::write(&path, "#!/bin/sh\necho 'a newer engine 4.6.0'\n").unwrap();
        detector.look_again();
        assert_eq!(detector.statuses(&all)[0].version, None);
        detector.read_versions(&all, &observer).await;
        assert_eq!(detector.statuses(&all)[0].version.as_deref(), Some("4.6.0"));
    }

    #[tokio::test]
    async fn a_probe_of_a_missing_engine_says_how_to_get_it() {
        let gone = engine("codex", r#"{"command": "/nowhere/codex"}"#);
        let detector = Detector::new();
        let observer: Arc<dyn ProcessObserver> = Arc::new(crate::supervisor::Unobserved);
        let info = detector.probe(&gone, &observer).await;
        assert!(!info.available);
        assert!(info.error.unwrap().contains("/nowhere/codex"));
        assert!(!info.modes.is_empty());
    }
}
