//! Other coding agents installed on this computer, as the runtime and the
//! `/v1/engines` routes use them: what is set up, the sessions kept open for
//! chats, and the settings behind both.

mod delegate;
mod routes;

use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddr,
    path::Path,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use haarness_core::{
    CoreError, CoreResult, EngineChoice, EngineFit, EventBus, ExternalApproval,
    ExternalApprovalAnswer, ExternalEngine, ExternalEnginePort, ExternalEvent, ExternalInput,
    ExternalQuestion, ExternalQuestions, ExternalSessionSetup, ExternalStop, ExternalTurn,
    ExternalTurnControl, ExternalTurnHost, ExternalUsage, ThreadRepository, process_tree,
};
use haarness_harnesses::{
    ApprovalDecision, ApprovalOutcome, ApprovalRequest, EngineInstance, HarnessError, HarnessEvent,
    HarnessHost, HarnessSession, HarnessUsage, ImageInput, QuestionReply, QuestionRequest, Resume,
    SessionOptions, TurnEvents, TurnInput,
    choice::is_default,
    detect::Detector,
    normalize::{ErrorKind, PlanStepStatus, StopReason, host_tool},
    open_session,
    policy::{BoundaryPolicy, Verdict},
    registry::Registry,
    supervisor::{ProcessObserver, Warm, WarmPool},
};
use haarness_protocol::{
    ApprovalMode, CreateEngineRequest, EngineInfo, EngineInstanceConfig, EngineProtocol,
    EngineRegistryResponse, InstallRegistryEngineRequest, InstallRegistryEngineResponse, ThreadId,
    TodoEntry, UpdateEngineRequest,
};
use parking_lot::{Mutex, RwLock};
use tokio::sync::{OwnedMutexGuard, mpsc};
use tokio_util::sync::CancellationToken;

pub use delegate::DelegateTool;
pub(crate) use routes::{EnginesApi, handoff_routes, routes};

use crate::host_mcp::{HostBridge, HostMcpSessionLease, TurnSeat};

/// How long a list of engines waits for the versions of those not asked yet.
const VERSION_WAIT: Duration = Duration::from_secs(4);
/// How long an engine's last probe answers for another one.
const PROBE_KEEPS: Duration = Duration::from_secs(60);
/// How long a server that just started leaves the engines alone.
const LEARN_AFTER: Duration = Duration::from_millis(1500);

/// Where the person's engine settings are kept: their own global
/// configuration, never a project's.
pub trait EngineSettings: Send + Sync {
    fn load(&self) -> BTreeMap<String, EngineInstanceConfig>;
    fn save(&self, id: &str, config: &EngineInstanceConfig) -> CoreResult<()>;
    /// Whether there was one to remove.
    fn remove(&self, id: &str) -> CoreResult<bool>;
}

/// What the settings make of the engines.
#[derive(Default)]
struct SetUp {
    settings: BTreeMap<String, EngineInstanceConfig>,
    engines: Vec<EngineInstance>,
}

/// The engines of this computer and their open sessions.
pub struct EngineHub {
    settings: Arc<dyn EngineSettings>,
    set_up: RwLock<SetUp>,
    detector: Detector,
    probed: Mutex<HashMap<String, Instant>>,
    /// One look at each engine at a time: who comes second finds what the
    /// first learned.
    learning: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    registry: Result<Registry, HarnessError>,
    observer: Arc<dyn ProcessObserver>,
    bridge: Arc<HostBridge>,
    idle: Arc<WarmPool<ThreadId, OpenSession>>,
    /// Every session that is open, for the end.
    open: Mutex<Vec<(ThreadId, Weak<OpenSession>)>>,
    /// One thing at a time in each chat's session.
    busy: Mutex<HashMap<ThreadId, Weak<tokio::sync::Mutex<()>>>>,
    /// Settings are read, changed and written by one request at a time.
    changing: tokio::sync::Mutex<()>,
    closed: CancellationToken,
    events: EventBus,
}

/// Marks engines for [`process_tree`], so what they send this server counts
/// as an agent's.
struct Processes;

impl ProcessObserver for Processes {
    fn on_pid_spawned(&self, pid: u32) {
        process_tree::mark_engine(pid);
    }
    fn on_pid_exited(&self, pid: u32) {
        process_tree::forget_engine(pid);
    }
}

impl EngineHub {
    /// Engines as `settings` have them, with programs installed below `data`.
    pub fn new(
        settings: Arc<dyn EngineSettings>,
        repository: Arc<dyn ThreadRepository>,
        events: EventBus,
        data: &Path,
    ) -> Arc<Self> {
        let hub = Self {
            settings,
            set_up: RwLock::default(),
            detector: Detector::keeping_sessions_in(data.join("engine-probe-sessions.json")),
            probed: Mutex::default(),
            learning: Mutex::default(),
            registry: Registry::new(data),
            observer: Arc::new(Processes),
            bridge: HostBridge::new(repository),
            idle: Arc::default(),
            open: Mutex::default(),
            busy: Mutex::default(),
            changing: tokio::sync::Mutex::default(),
            closed: CancellationToken::new(),
            events,
        };
        hub.take_settings();
        Arc::new(hub)
    }

    pub(crate) fn bridge(&self) -> Arc<HostBridge> {
        Arc::clone(&self.bridge)
    }

    /// The server answers at `address`; engines reach Pengby's tools there.
    pub(crate) fn listening_on(&self, address: SocketAddr) {
        self.bridge.listening_on(address);
    }

    /// Asks the engines that are on for their models, one after another and
    /// behind everything else, so that a person who names one of them is
    /// understood at once.
    pub fn learn_all(self: &Arc<Self>) {
        let hub = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(LEARN_AFTER).await;
            let ids: Vec<String> = match hub.upgrade() {
                Some(hub) => hub
                    .engines()
                    .into_iter()
                    .filter(|engine| {
                        engine.enabled && engine.available && (engine.direct || engine.delegate)
                    })
                    .map(|engine| engine.instance_id)
                    .collect(),
                None => return,
            };
            for id in ids {
                let Some(hub) = hub.upgrade() else { return };
                tokio::select! {
                    () = hub.closed.cancelled() => return,
                    () = hub.learn(&id, false) => {}
                }
            }
        });
    }

    fn take_settings(&self) -> bool {
        let settings = self.settings.load();
        let mut set_up = self.set_up.write();
        if !set_up.engines.is_empty() && set_up.settings == settings {
            return false;
        }
        set_up.engines = EngineInstance::all(&settings)
            .into_iter()
            .filter_map(|(id, engine)| {
                engine
                    .inspect_err(
                        |error| tracing::warn!(engine = %id, %error, "an engine is set up wrong"),
                    )
                    .ok()
            })
            .collect();
        set_up.settings = settings;
        true
    }

    /// Takes over what the settings files say now. Sessions of engines that
    /// changed close as soon as they are idle.
    pub async fn reload(&self) {
        if !self.take_settings() {
            return;
        }
        let open: Vec<_> = self
            .open
            .lock()
            .iter()
            .filter_map(|(thread, session)| Some((*thread, session.upgrade()?)))
            .collect();
        for (thread, session) in open {
            let current = self.instance(&session.engine.id);
            if current.is_none_or(|current| !same_setup(&current, &session.engine)) {
                self.idle.evict(&thread).await;
            }
        }
        self.events.publish(
            "assets.updated",
            None,
            None,
            None,
            serde_json::json!({"resource": "engines", "action": "update"}),
        );
    }

    fn instance(&self, id: &str) -> Option<EngineInstance> {
        self.set_up
            .read()
            .engines
            .iter()
            .find(|engine| engine.id == id)
            .cloned()
    }

    fn known(&self, id: &str) -> CoreResult<EngineInstance> {
        self.instance(id).ok_or_else(|| no_engine(id))
    }

    /// The id of the engine a person means by `name`.
    pub fn resolve(&self, name: &str) -> CoreResult<String> {
        let wanted = name.trim().trim_start_matches('@').to_lowercase();
        if self.instance(&wanted).is_some() {
            return Ok(wanted);
        }
        let set_up = self.set_up.read();
        let mut named = set_up
            .engines
            .iter()
            .filter(|engine| engine.names().contains(&wanted));
        match (named.next(), named.next()) {
            (Some(engine), None) => Ok(engine.id.clone()),
            _ => Err(no_engine(name)),
        }
    }

    /// The command that signs in to engine `id`.
    pub fn sign_in(&self, id: &str) -> CoreResult<std::process::Command> {
        self.known(id)?.sign_in().map_err(from_harness)
    }

    /// Every engine, with what the files on the machine tell about it.
    /// Nothing is started, so every client can ask as it opens.
    pub fn list(&self) -> Vec<EngineInfo> {
        let engines = self.set_up.read().engines.clone();
        engines
            .iter()
            .map(|engine| self.detector.info(engine))
            .collect()
    }

    /// [`Self::list`], once the programs whose version is not known have been
    /// run to print it: for a person looking at their engines.
    pub async fn list_with_versions(&self) -> Vec<EngineInfo> {
        let engines = self.set_up.read().engines.clone();
        let versions = self.detector.read_versions(&engines, &self.observer);
        let _ = tokio::time::timeout(VERSION_WAIT, versions).await;
        self.list()
    }

    /// Starts engine `id` for a moment to ask it for its version, sign-in,
    /// models, modes and limits.
    pub async fn probe(&self, id: &str, refresh: bool) -> CoreResult<EngineInfo> {
        let engine = self.known(id)?;
        let recent = self
            .probed
            .lock()
            .get(id)
            .is_some_and(|at| at.elapsed() < PROBE_KEEPS);
        if recent && !refresh {
            return Ok(self.detector.info(&engine));
        }
        let info = self.detector.probe(&engine, &self.observer).await;
        self.probed.lock().insert(id.to_owned(), Instant::now());
        // Its settings may have changed while it was asked.
        Ok(self
            .known(id)
            .map_or(info, |engine| self.detector.info(&engine)))
    }

    /// `config` with its model and effort as engine `id` calls them, when the
    /// person just `named` one: what it does not have is refused, as far as
    /// it has told. An effort set before gives way to a new model that does
    /// not take it.
    async fn with_defaults(
        &self,
        id: &str,
        mut config: EngineInstanceConfig,
        named: EngineChoice,
    ) -> CoreResult<EngineInstanceConfig> {
        let (mut model, mut effort) = (config.model.take(), config.effort.take());
        // The engine's own is what it runs with when nothing is set.
        model.take_if(|text| is_default(text));
        effort.take_if(|text| is_default(text));
        if named.is_open() || (model.is_none() && effort.is_none()) {
            config.model = model;
            config.effort = effort;
            return Ok(config);
        }
        let engine = EngineInstance::new(id, config.clone()).map_err(from_harness)?;
        if self.instance(id).is_some() {
            self.learn(id, false).await;
        }
        let set = EngineChoice::new(model.as_deref(), effort.as_deref());
        let asked = match (&named.model, &named.effort) {
            (Some(_), None) => vec![EngineChoice::new(model.as_deref(), None), set],
            (Some(_), Some(_)) => vec![set],
            // The model stays as it is, listed or not.
            _ => vec![EngineChoice { kept: true, ..set }],
        };
        let fit = if model.is_some() {
            self.detector.settle(&engine, &asked)
        } else {
            self.detector
                .settle_effort(&engine, effort.as_deref().unwrap_or_default())
        };
        let fit = fit.map_err(from_harness)?;
        config.model = fit.model;
        config.effort = fit.effort;
        Ok(config)
    }

    /// Writes `config` as engine `id`'s settings, once they can work.
    async fn write(&self, id: &str, config: EngineInstanceConfig) -> CoreResult<EngineInfo> {
        EngineInstance::new(id, config.clone()).map_err(from_harness)?;
        self.blocking({
            let id = id.to_owned();
            move |settings| settings.save(&id, &config)
        })
        .await?;
        self.reload().await;
        let engine = self.known(id)?;
        if !self.detector.knows_models(&engine) {
            self.probed.lock().remove(id);
        }
        Ok(self.detector.info(&engine))
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn EngineSettings) -> CoreResult<T> + Send + 'static,
    ) -> CoreResult<T> {
        let settings = Arc::clone(&self.settings);
        tokio::task::spawn_blocking(move || work(settings.as_ref()))
            .await
            .map_err(|error| CoreError::Storage(error.to_string()))?
    }

    pub async fn create(&self, request: CreateEngineRequest) -> CoreResult<EngineInfo> {
        let _one = self.changing.lock().await;
        self.reload().await;
        if self.instance(&request.id).is_some()
            || self.set_up.read().settings.contains_key(&request.id)
        {
            return Err(CoreError::Conflict(format!(
                "There is an engine \"{}\" already. Change that one, or choose another id.",
                request.id
            )));
        }
        let CreateEngineRequest { id, config } = request;
        let named = EngineChoice::new(config.model.as_deref(), config.effort.as_deref());
        let config = self.with_defaults(&id, config, named).await?;
        self.write(&id, config).await
    }

    pub async fn update(&self, id: &str, request: UpdateEngineRequest) -> CoreResult<EngineInfo> {
        let _one = self.changing.lock().await;
        // What the file says now, not what it said when it was last read.
        self.reload().await;
        let current = self.set_up.read().settings.get(id).cloned();
        if current.is_none() {
            self.known(id)?;
        }
        let named = EngineChoice::new(request.model.as_deref(), request.effort.as_deref());
        let config = request.applied_to(current.unwrap_or_default());
        let config = self.with_defaults(id, config, named).await?;
        self.write(id, config).await
    }

    pub async fn delete(&self, id: &str) -> CoreResult<()> {
        let _one = self.changing.lock().await;
        self.reload().await;
        if let Some(engine) = self.instance(id).filter(|engine| !engine.removable()) {
            return Err(CoreError::Conflict(format!(
                "{} comes with Pengby and cannot be removed. You can turn it off instead.",
                engine.name
            )));
        }
        let removed = self
            .blocking({
                let id = id.to_owned();
                move |settings| settings.remove(&id)
            })
            .await?;
        self.reload().await;
        if removed { Ok(()) } else { Err(no_engine(id)) }
    }

    fn registry(&self) -> CoreResult<&Registry> {
        self.registry
            .as_ref()
            .map_err(|error| from_harness(error.clone()))
    }

    pub async fn browse(&self, refresh: bool) -> CoreResult<EngineRegistryResponse> {
        self.registry()?.list(refresh).await.map_err(from_harness)
    }

    /// Installs an engine of the public registry and adds it to the
    /// settings, switched off.
    pub async fn install(
        &self,
        id: &str,
        request: &InstallRegistryEngineRequest,
    ) -> CoreResult<InstallRegistryEngineResponse> {
        let mut installed = self
            .registry()?
            .install(id, request)
            .await
            .map_err(from_harness)?;
        let _one = self.changing.lock().await;
        self.reload().await;
        // An update keeps what the person chose for it before.
        if let Some(mut kept) = self.set_up.read().settings.get(&installed.id).cloned() {
            kept.command = installed.config.command.take();
            kept.args = installed.config.args.take();
            kept.protocol = installed.config.protocol.take();
            if let Some(env) = installed.config.env.take() {
                let mut merged = env;
                merged.extend(kept.env.take().unwrap_or_default());
                kept.env = Some(merged);
            }
            installed.config = kept;
        }
        self.write(&installed.id, installed.config.clone()).await?;
        self.detector.look_again();
        Ok(installed)
    }

    /// What the runtime has to know of `engine`.
    fn described(&self, engine: &EngineInstance) -> ExternalEngine {
        let info = self.detector.info(engine);
        ExternalEngine {
            instance_id: info.id,
            driver_id: info.driver_id,
            name: info.name,
            names: info.aliases,
            description: info.description,
            sandbox: info.sandbox_description,
            capabilities: info.capabilities,
            continuation_group: info.continuation_group,
            default_model: info.model,
            default_effort: info.effort,
            own_model: self.detector.own_model(engine),
            models: info.models.into(),
            enabled: info.enabled,
            available: info.available,
            direct: info.direct_enabled,
            delegate: info.delegate_enabled,
            auto_delegate: info.auto_delegate,
            plans: engine.plans(),
            tool_call_limit: engine.tool_call_limit(),
        }
    }

    /// Waits until nothing else happens in `thread`'s session.
    async fn alone(&self, thread: ThreadId) -> OwnedMutexGuard<()> {
        let lock = {
            let mut busy = self.busy.lock();
            busy.retain(|_, lock| lock.strong_count() > 0);
            let known = busy.get(&thread).and_then(Weak::upgrade);
            known.unwrap_or_else(|| {
                let lock = Arc::default();
                busy.insert(thread, Arc::downgrade(&lock));
                lock
            })
        };
        lock.lock_owned().await
    }

    /// The session `setup` describes: the one kept open, or a new one.
    async fn session(
        &self,
        setup: &ExternalSessionSetup,
        host: Option<Arc<dyn ExternalTurnHost>>,
    ) -> CoreResult<Arc<OpenSession>> {
        if self.closed.is_cancelled() {
            return Err(CoreError::Conflict("Pengby is stopping.".into()));
        }
        let engine = self.known(&setup.instance_id)?;
        if let Some(open) = self.idle.take(&setup.thread_id) {
            if open.goes_on_with(&engine, setup, host.as_deref()) {
                open.host.takes_turn(host.clone(), &engine, setup);
                let options = options(setup, open.host.mcp());
                if matches!(open.session.adopt(&options).await, Ok(true)) {
                    return Ok(open);
                }
            }
            open.close().await;
        }
        let seat = Arc::new(TurnSeat::default());
        let lease = engine
            .capabilities()
            .host_mcp_bridge
            .then(|| self.bridge.lease(setup.thread_id, &seat))
            .flatten();
        let own = Arc::new(SessionHost {
            observer: Arc::clone(&self.observer),
            seat,
            lease: Mutex::new(lease),
            boundary: Mutex::default(),
        });
        own.takes_turn(host, &engine, setup);
        let options = options(setup, own.mcp());
        let resumes = options.resume.is_some();
        let session = open_session(&self.detector, &engine, options, own.clone())
            .await
            .map_err(|error| {
                own.closed();
                if resumes && lost(&error) {
                    CoreError::NotFound(error.to_string())
                } else {
                    from_harness(error)
                }
            })?;
        let open = Arc::new(OpenSession {
            engine,
            session,
            host: own,
        });
        {
            let mut all = self.open.lock();
            all.retain(|(_, session)| session.strong_count() > 0);
            all.push((setup.thread_id, Arc::downgrade(&open)));
        }
        if self.closed.is_cancelled() {
            open.close().await;
            return Err(CoreError::Conflict("Pengby is stopping.".into()));
        }
        Ok(open)
    }

    /// Passes a turn's events on, and keeps the session for the next one
    /// when it is over.
    fn follow(
        &self,
        thread: ThreadId,
        open: Arc<OpenSession>,
        mut events: TurnEvents,
        alone: OwnedMutexGuard<()>,
    ) -> ExternalTurn {
        let (sender, receiver) = mpsc::unbounded_channel();
        let idle = Arc::clone(&self.idle);
        let control = Arc::new(Control(Arc::downgrade(&open)));
        tokio::spawn(async move {
            let mut left = false;
            let last = loop {
                let event = tokio::select! {
                    biased;
                    () = sender.closed(), if !left => {
                        // Nobody listens any more: the turn is over.
                        left = true;
                        open.host.seat.clear();
                        let session = Arc::clone(&open.session);
                        tokio::spawn(async move { session.interrupt().await });
                        continue;
                    }
                    event = events.recv() => event,
                };
                match event.map(told) {
                    None => break None,
                    Some(done @ ExternalEvent::Done { .. }) => break Some(done),
                    Some(event) => drop(sender.send(event)),
                }
            };
            open.host.seat.clear();
            // Kept before the end is told, for a next turn that starts at once.
            if open.is_usable() {
                idle.put(thread, open).await;
            } else {
                open.close().await;
            }
            drop(alone);
            if let Some(done) = last {
                let _ = sender.send(done);
            }
        });
        ExternalTurn {
            control,
            events: receiver,
        }
    }
}

#[async_trait]
impl ExternalEnginePort for EngineHub {
    fn engines(&self) -> Vec<ExternalEngine> {
        let engines = self.set_up.read().engines.clone();
        engines
            .iter()
            .map(|engine| self.described(engine))
            .collect()
    }

    fn engine(&self, instance_id: &str) -> Option<ExternalEngine> {
        self.instance(instance_id)
            .map(|engine| self.described(&engine))
    }

    fn settle(&self, instance_id: &str, asked: &[EngineChoice]) -> CoreResult<EngineFit> {
        let engine = self.known(instance_id)?;
        self.detector.settle(&engine, asked).map_err(from_harness)
    }

    async fn learn(&self, instance_id: &str, again: bool) {
        let Some(engine) = self.instance(instance_id) else {
            return;
        };
        let turn = Arc::clone(
            self.learning
                .lock()
                .entry(instance_id.to_owned())
                .or_default(),
        );
        let _turn = turn.lock().await;
        if again || !self.detector.knows_models(&engine) {
            // One that just could not tell is not asked again at once.
            let told = self.probe(instance_id, false).await;
            if let Err(error) = told {
                tracing::debug!(%error, engine = instance_id, "could not ask an engine for its models");
            }
        }
    }

    async fn start_turn(
        &self,
        setup: ExternalSessionSetup,
        input: ExternalInput,
        host: Arc<dyn ExternalTurnHost>,
    ) -> CoreResult<ExternalTurn> {
        let alone = self.alone(setup.thread_id).await;
        let open = self.session(&setup, Some(host)).await?;
        match open.session.prompt(turn_input(input)).await {
            Ok(events) => Ok(self.follow(setup.thread_id, open, events, alone)),
            Err(error) => {
                open.close().await;
                Err(from_harness(error))
            }
        }
    }

    async fn compact(
        &self,
        setup: ExternalSessionSetup,
        host: Arc<dyn ExternalTurnHost>,
    ) -> CoreResult<ExternalTurn> {
        let alone = self.alone(setup.thread_id).await;
        let open = self.session(&setup, Some(host)).await?;
        match open.session.compact().await {
            Ok(events) => Ok(self.follow(setup.thread_id, open, events, alone)),
            Err(error) => {
                open.close().await;
                Err(from_harness(error))
            }
        }
    }

    async fn rollback(
        &self,
        setup: ExternalSessionSetup,
        first: &str,
        turns: u32,
    ) -> CoreResult<()> {
        let _alone = self.alone(setup.thread_id).await;
        let open = self.session(&setup, None).await?;
        let done = open.session.rollback(first, turns).await;
        // The next turn opens the session again, with the tools it has then.
        open.close().await;
        done.map_err(from_harness)
    }

    async fn release(&self, thread: ThreadId) {
        self.idle.evict(&thread).await;
    }

    async fn shutdown(&self) {
        self.closed.cancel();
        self.idle.shutdown_all().await;
        let open: Vec<_> = self
            .open
            .lock()
            .drain(..)
            .filter_map(|(_, session)| session.upgrade())
            .collect();
        futures::future::join_all(open.iter().map(|session| session.close())).await;
    }
}

/// A session with an engine, and what Pengby holds for it.
struct OpenSession {
    /// The engine as it was set up when the session opened.
    engine: EngineInstance,
    session: Arc<dyn HarnessSession>,
    host: Arc<SessionHost>,
}

fn same_setup(one: &EngineInstance, other: &EngineInstance) -> bool {
    one.id == other.id && one.config == other.config
}

impl OpenSession {
    /// Whether this is the session `setup` goes on with, with the tools
    /// `host` has.
    fn goes_on_with(
        &self,
        engine: &EngineInstance,
        setup: &ExternalSessionSetup,
        host: Option<&dyn ExternalTurnHost>,
    ) -> bool {
        let Some(resume) = setup.resume.as_ref().filter(|resume| !resume.fork) else {
            return false;
        };
        let outdated = host.is_some_and(|host| {
            let lease = self.host.lease.lock();
            lease.as_ref().is_some_and(|lease| lease.is_outdated(host))
        });
        same_setup(&self.engine, engine)
            && self.session.external_session_id().as_deref() == Some(resume.session_id.as_str())
            && !outdated
    }
}

#[async_trait]
impl Warm for OpenSession {
    fn is_usable(&self) -> bool {
        self.session.is_usable()
    }

    async fn close(&self) {
        // First, so nothing the engine still does reaches Pengby's tools.
        self.host.closed();
        self.session.shutdown().await;
    }
}

/// What an engine's session asks Pengby. The session outlives a turn; what
/// it asks goes to the turn it works on.
struct SessionHost {
    observer: Arc<dyn ProcessObserver>,
    seat: Arc<TurnSeat>,
    lease: Mutex<Option<HostMcpSessionLease>>,
    /// What passes unasked, for engines that ask about everything.
    boundary: Mutex<Option<BoundaryPolicy>>,
}

impl SessionHost {
    fn takes_turn(
        &self,
        host: Option<Arc<dyn ExternalTurnHost>>,
        engine: &EngineInstance,
        setup: &ExternalSessionSetup,
    ) {
        match host {
            Some(host) => self.seat.seat(host),
            None => self.seat.clear(),
        }
        let edits = setup.approval_mode != ApprovalMode::Review && !setup.plan;
        *self.boundary.lock() = (engine.protocol == EngineProtocol::Acp)
            .then(|| BoundaryPolicy::new(&setup.folder, edits));
    }

    fn mcp(&self) -> Option<haarness_harnesses::HostMcp> {
        self.lease.lock().as_ref().map(|lease| lease.mcp().clone())
    }

    /// The session is over: its token stops working at once.
    fn closed(&self) {
        self.seat.clear();
        self.lease.lock().take();
    }
}

impl ProcessObserver for SessionHost {
    fn on_pid_spawned(&self, pid: u32) {
        self.observer.on_pid_spawned(pid);
    }

    fn on_pid_exited(&self, pid: u32) {
        self.closed();
        self.observer.on_pid_exited(pid);
    }
}

#[async_trait]
impl HarnessHost for SessionHost {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalDecision {
        let Some(host) = self.seat.host() else {
            return ApprovalDecision {
                outcome: ApprovalOutcome::Reject,
                message: Some("No turn runs in this chat, so nobody can approve this.".into()),
            };
        };
        let routine = self.boundary.lock().as_ref().is_some_and(|boundary| {
            boundary.decide(&request.canonical_tool, &request.locations) == Verdict::Allow
        });
        // Pengby's tools ask by themselves when they run. A project may bring a
        // server of the same name, so only a session that was given them, and
        // only their names, count.
        let host_tool = request.host_tool
            && self.lease.lock().is_some()
            && host_tool(&request.raw_tool).is_some_and(crate::host_mcp::is_ours);
        let answer = host
            .approve(ExternalApproval {
                call_id: request.call_id,
                tool: request.canonical_tool,
                raw_tool: request.raw_tool,
                title: request.title,
                input: request.input,
                locations: request.locations,
                diffs: request.diffs,
                reason: request.reason,
                override_reason: request.override_reason,
                options: request.options,
                subagent_title: request.subagent_title,
                host_tool,
                routine,
            })
            .await;
        let (outcome, message) = match answer {
            ExternalApprovalAnswer::AllowOnce => (ApprovalOutcome::AllowOnce, None),
            ExternalApprovalAnswer::AllowAlways => (ApprovalOutcome::AllowAlways, None),
            ExternalApprovalAnswer::Choice { id, message } => {
                (ApprovalOutcome::Choice(id), message)
            }
            ExternalApprovalAnswer::Reject { message } => (ApprovalOutcome::Reject, message),
            ExternalApprovalAnswer::Stop => (ApprovalOutcome::Cancel, None),
        };
        ApprovalDecision { outcome, message }
    }

    async fn ask(&self, request: QuestionRequest) -> QuestionReply {
        let Some(host) = self.seat.host() else {
            return QuestionReply::Dismissed;
        };
        let questions = request
            .questions
            .into_iter()
            .map(|question| ExternalQuestion {
                id: question.id,
                header: question.header,
                text: question.text,
                choices: question
                    .options
                    .into_iter()
                    .map(|option| (option.label, option.description))
                    .collect(),
                multiple: question.multiple,
                free_text: question.free_text,
                secret: question.secret,
            })
            .collect();
        host.ask(ExternalQuestions {
            call_id: request.call_id,
            message: request.message,
            questions,
        })
        .await
        .map_or(QuestionReply::Dismissed, QuestionReply::Answered)
    }
}

/// A running turn's way back to its session. It does not keep the session
/// open.
struct Control(Weak<OpenSession>);

#[async_trait]
impl ExternalTurnControl for Control {
    async fn steer(&self, message_id: &str, input: ExternalInput) -> CoreResult<()> {
        let open = self
            .0
            .upgrade()
            .ok_or_else(|| CoreError::Conflict("The turn is over.".into()))?;
        open.session
            .steer(message_id, turn_input(input))
            .await
            .map_err(from_harness)
    }

    async fn interrupt(&self) {
        let Some(open) = self.0.upgrade() else { return };
        if let Err(error) = open.session.interrupt().await {
            tracing::debug!(%error, "an engine had no turn to stop");
        }
    }
}

fn options(
    setup: &ExternalSessionSetup,
    host_mcp: Option<haarness_harnesses::HostMcp>,
) -> SessionOptions {
    SessionOptions {
        cwd: setup.folder.clone(),
        resume: setup.resume.clone().map(|resume| Resume {
            session_id: resume.session_id,
            fork: resume.fork,
            fork_after_turn: resume.fork_after_turn,
        }),
        model: setup.model.clone(),
        effort: setup.effort.clone(),
        effort_yields: setup.effort_yields,
        mode: None,
        plan: setup.plan,
        approval_mode: setup.approval_mode,
        instructions: setup.instructions.clone(),
        host_mcp,
        // Decided here instead, where the person's own rules are asked too.
        boundary: None,
    }
}

fn turn_input(input: ExternalInput) -> TurnInput {
    TurnInput {
        text: input.text,
        images: input
            .images
            .into_iter()
            .map(|image| ImageInput {
                media_type: image.media_type,
                data: image.data,
            })
            .collect(),
    }
}

fn no_engine(id: &str) -> CoreError {
    CoreError::NotFound(format!("engine {id}"))
}

/// Whether an engine that was to take up a session says it does not have it.
fn lost(error: &HarnessError) -> bool {
    match error {
        HarnessError::Refused { message, .. } => ErrorKind::from_text(message) == ErrorKind::Other,
        // Claude Code says so and leaves.
        HarnessError::Exited { detail, .. } => {
            detail.to_lowercase().contains("no conversation found")
        }
        _ => false,
    }
}

/// An engine's failure as the server reports it. Its words name the engine
/// and are for the person.
fn from_harness(error: HarnessError) -> CoreError {
    let words = error.to_string();
    match error {
        HarnessError::NotInstalled { .. } | HarnessError::SignIn { .. } => {
            CoreError::ProviderUnavailable(words)
        }
        HarnessError::Unsupported { .. } | HarnessError::Settings(_) | HarnessError::Install(_) => {
            CoreError::Invalid(words)
        }
        HarnessError::Busy { .. } | HarnessError::Idle { .. } => CoreError::Conflict(words),
        HarnessError::Start { .. }
        | HarnessError::Exited { .. }
        | HarnessError::Refused { .. }
        | HarnessError::Timeout { .. }
        | HarnessError::Protocol { .. } => CoreError::Provider(words),
    }
}

fn usage_of(usage: HarnessUsage) -> ExternalUsage {
    ExternalUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_read_tokens: usage.cache_read_tokens,
        cache_write_tokens: usage.cache_write_tokens,
        cost_usd: usage.cost_usd,
        billing_kind: usage.billing_kind,
        model: usage.model,
        context_tokens: usage.context_tokens,
        context_window: usage.context_window,
    }
}

/// An engine's event as the runtime takes it.
fn told(event: HarnessEvent) -> ExternalEvent {
    match event {
        HarnessEvent::SessionReady {
            external_session_id,
            model,
            effort,
            ..
        } => ExternalEvent::Session {
            id: external_session_id,
            model,
            effort,
        },
        HarnessEvent::TextDelta(text) => ExternalEvent::Text(text),
        HarnessEvent::ReasoningDelta(text) => ExternalEvent::Reasoning(text),
        HarnessEvent::ToolStart {
            call_id,
            canonical_tool,
            raw_tool,
            title,
            input,
            locations,
            parent_call_id,
        } => ExternalEvent::CallStarted {
            call_id,
            tool: canonical_tool,
            raw_tool,
            title,
            input,
            locations,
            parent_call_id,
        },
        HarnessEvent::ToolUpdate {
            call_id,
            title,
            output,
            ..
        } => ExternalEvent::CallProgress {
            call_id,
            title,
            output,
        },
        HarnessEvent::ToolEnd {
            call_id,
            canonical_tool,
            title,
            output,
            error,
            diffs,
            metadata,
        } => ExternalEvent::CallEnded {
            call_id,
            tool: canonical_tool,
            title,
            output,
            error,
            diffs,
            metadata,
        },
        HarnessEvent::PlanUpdate(steps) => ExternalEvent::Plan(
            steps
                .into_iter()
                .map(|step| TodoEntry {
                    content: step.content,
                    status: match step.status {
                        PlanStepStatus::Pending => "pending",
                        PlanStepStatus::InProgress => "in_progress",
                        PlanStepStatus::Completed => "completed",
                    }
                    .into(),
                    priority: "medium".into(),
                })
                .collect(),
        ),
        HarnessEvent::SubagentStart {
            id,
            title,
            description,
        } => ExternalEvent::AgentStarted {
            id,
            title,
            description,
        },
        HarnessEvent::SubagentUpdate { id, text } => ExternalEvent::AgentProgress { id, text },
        HarnessEvent::SubagentEnd {
            id,
            summary,
            failed,
        } => ExternalEvent::AgentEnded {
            id,
            summary,
            failed,
        },
        HarnessEvent::SteerAck { message_id } => ExternalEvent::SteerTaken { message_id },
        HarnessEvent::Usage(usage) => ExternalEvent::Usage(usage_of(usage)),
        HarnessEvent::RateLimit {
            message,
            reset_at,
            window,
        } => ExternalEvent::Limit {
            message,
            reset_at,
            window,
        },
        HarnessEvent::Error {
            message,
            kind,
            retryable,
        } => ExternalEvent::Problem {
            message,
            retrying: retryable,
            sign_in: kind == ErrorKind::Auth,
        },
        HarnessEvent::Done {
            text,
            external_session_id,
            external_turn_id,
            usage,
            stop_reason,
        } => ExternalEvent::Done {
            text,
            session_id: external_session_id,
            turn_id: external_turn_id,
            usage: usage.map(usage_of),
            stop: match stop_reason {
                StopReason::Completed => ExternalStop::Completed,
                StopReason::Cancelled => ExternalStop::Cancelled,
                StopReason::Limit => ExternalStop::Limit,
                StopReason::Refused => ExternalStop::Refused,
                StopReason::Failed => ExternalStop::Failed,
            },
        },
    }
}
