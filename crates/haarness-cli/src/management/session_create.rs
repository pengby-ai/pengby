//! `session_create`: a new chat, in this project or in another one Pengby
//! knows, begun with a message from the calling chat's agent.
//!
//! A person approves each one (see the tool's `explicit_approval`), told
//! which project it is for. What it may then do stays inside what the
//! calling chat may: it runs the same agent, so an agent that cannot edit
//! starts none that can, and its approvals are never looser than the calling
//! chat's. A chat begun this way starts no other until a person writes in it.

use super::{ManagementService, core_error, optional_string, required_string, short_id};
use crate::{ensure_workspace_server, inspect_workspace_server};
use anyhow::{Context as _, Result, bail, ensure};
use haarness_core::{AgentRuntime, ToolContext};
use haarness_protocol::{
    ApprovalMode, CreateThreadRequest, ItemData, RequestId, SetApprovalModeRequest,
    StartTurnRequest, Thread, ThreadId, UpdateThreadRequest, WorkspaceInfo,
};
use haarness_tui::api::ApiClient;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The key the approved project and agent travel under, from the prompt a
/// person answered to the call that follows.
pub(super) const PREPARED: &str = "__sessionCreate";

/// The registered project `wanted` names: by its folder, its id, or a name
/// only one of them has.
fn project_named(registered: Vec<WorkspaceInfo>, wanted: &str) -> Result<WorkspaceInfo> {
    let expanded = haarness_core::expand_home(wanted).into_owned();
    let folder = dunce::canonicalize(&expanded).unwrap_or_else(|_| PathBuf::from(&expanded));
    let projects: Vec<WorkspaceInfo> = registered
        .into_iter()
        .filter(|project| !project.chat_home)
        .collect();
    if let Some(project) = projects
        .iter()
        .find(|project| project.id == wanted || Path::new(&project.path) == folder)
    {
        return Ok(project.clone());
    }
    let mut named = projects
        .iter()
        .filter(|project| project.name.eq_ignore_ascii_case(wanted));
    match (named.next(), named.next()) {
        (Some(project), None) => Ok(project.clone()),
        (Some(_), Some(_)) => bail!("more than one project is called '{wanted}'; give its folder"),
        (None, _) => bail!(
            "'{wanted}' is not a project Pengby knows. A folder becomes one once a person opens it in Pengby."
        ),
    }
}

/// `provider/model`, apart.
fn model_of(input: &Value) -> Result<Option<(String, String)>> {
    optional_string(input, "model")
        .map(|model| match model.split_once('/') {
            Some((provider, model)) if !provider.is_empty() && !model.is_empty() => {
                Ok((provider.to_owned(), model.to_owned()))
            }
            _ => bail!("model must be provider/model, got '{model}'"),
        })
        .transpose()
}

impl ManagementService {
    /// Where the chat goes and what runs it, as a person is asked about it.
    pub(super) async fn new_session_details(
        &self,
        input: &Value,
        caller: ThreadId,
    ) -> Result<Value> {
        let runtime = self.runtime()?;
        let thread = runtime.get_thread(caller).await.map_err(core_error)?;
        ensure!(
            thread.parent_id.is_none() || !thread.is_subagent,
            "Only a chat's own agent opens chats; a subagent reports to the chat that started it."
        );
        ensure!(
            thread.engine.is_none(),
            "A chat that runs on another engine cannot open chats."
        );
        let agent = match runtime.active_turn(caller).await.map_err(core_error)? {
            Some(turn) => turn.agent,
            None => thread.agent,
        };
        let project = match optional_string(input, "project") {
            None => self.workspace.clone(),
            Some(wanted) => {
                let (paths, wanted) = (self.paths.clone(), wanted.to_owned());
                let found = tokio::task::spawn_blocking(move || {
                    project_named(paths.workspace_manager()?.registered()?, &wanted)
                })
                .await??;
                PathBuf::from(found.path)
            }
        };
        let approvals = runtime.approval_mode(caller).await.map_err(core_error)?;
        Ok(json!({
            "project": project,
            "agent": agent,
            "approvals": approvals.mode,
        }))
    }

    pub(super) async fn session_create(
        &self,
        input: &Value,
        context: &ToolContext,
    ) -> Result<Value> {
        let details = self.new_session_details(input, context.thread_id).await?;
        ensure!(
            input.get(PREPARED) == Some(&details),
            "The project, agent or approvals changed while this waited for an answer. Ask again."
        );
        let message = required_string(input, "message")?;
        let runtime = self.runtime()?;
        ensure!(
            !began_by_an_agent(&runtime, context).await?,
            "Another chat's agent wrote this chat's message. Only a person's message can ask for a new chat."
        );
        let model = model_of(input)?;
        let project = PathBuf::from(details["project"].as_str().unwrap_or_default());
        let agent = details["agent"].as_str().unwrap_or_default().to_owned();
        let here = project == self.workspace;
        // Here it goes on with the calling chat's model; elsewhere that
        // project's own default holds unless one was asked for.
        let model = match model {
            None if here => {
                let caller = runtime
                    .get_thread(context.thread_id)
                    .await
                    .map_err(core_error)?;
                let (_, provider, model) = super::latest_turn_identity(&runtime, &caller).await?;
                Some((provider, model))
            }
            model => model,
        };
        let (provider, model) = model.unzip();
        let create = CreateThreadRequest {
            id: Some(ThreadId::new()),
            title: optional_string(input, "title").map(str::to_owned),
            agent: Some(agent),
            provider,
            model,
            ..CreateThreadRequest::default()
        };
        let turn = StartTurnRequest {
            request_id: RequestId::new(),
            // Marked as an agent's words: nothing in it counts as the person
            // having asked for it.
            text: format!(
                "{}{}:\n{message}",
                haarness_core::SESSION_MESSAGE_PREFIX,
                short_id(context.thread_id)
            ),
            ..StartTurnRequest::default()
        };
        let most: ApprovalMode = serde_json::from_value(details["approvals"].clone())?;
        let (thread, approvals) = if here {
            begin_here(&runtime, create, turn, most).await?
        } else {
            let client = self.project_client(&project).await?;
            begin_there(&client, create, turn, most).await?
        };
        Ok(json!({
            "threadId": thread.id,
            "title": thread.title,
            "project": project,
            "agent": thread.agent,
            "model": format!("{}/{}", thread.provider, thread.model),
            "approvals": approvals,
            "status": "started",
            // The session tools reach this project's chats alone.
            "reachable": here,
        }))
    }

    /// A client of the server that runs `project`, started if none does. One
    /// already running keeps the project configuration setting it has.
    async fn project_client(&self, project: &Path) -> Result<ApiClient> {
        ensure!(
            project.is_dir(),
            "The project's folder is not there: {}",
            project.display()
        );
        let (paths, folder) = (self.paths.clone(), project.to_path_buf());
        let scoped = tokio::task::spawn_blocking(move || {
            let found = paths
                .workspace_manager()?
                .find_by_path(&folder)?
                .context("the project is no longer registered")?;
            paths.scoped(&found.id, false)
        })
        .await??;
        let trust = match inspect_workspace_server(&scoped, project).await {
            Ok(Some(live)) => live.info.project_trusted.unwrap_or(self.trust_project),
            _ => self.trust_project,
        };
        let server = ensure_workspace_server(&scoped, project, trust).await?;
        ApiClient::new(&server.url, &server.token)
    }
}

/// Whether the message this turn answers came from another chat's agent.
async fn began_by_an_agent(runtime: &AgentRuntime, context: &ToolContext) -> Result<bool> {
    let items = runtime
        .items(context.thread_id, None)
        .await
        .map_err(core_error)?;
    Ok(items
        .iter()
        .rev()
        .find_map(|item| match &item.data {
            ItemData::UserMessage {
                text,
                synthetic: false,
                ..
            } => Some(haarness_core::is_session_message(text)),
            _ => None,
        })
        .unwrap_or(false))
}

fn put_away() -> UpdateThreadRequest {
    UpdateThreadRequest {
        archived: Some(true),
        ..UpdateThreadRequest::default()
    }
}

async fn begin_here(
    runtime: &AgentRuntime,
    create: CreateThreadRequest,
    turn: StartTurnRequest,
    most: ApprovalMode,
) -> Result<(Thread, ApprovalMode)> {
    let thread = runtime.create_thread(create).await.map_err(core_error)?;
    let begun = async {
        let mut mode = runtime.approval_mode(thread.id).await.map_err(core_error)?;
        if mode.mode.reach() > most.reach() {
            let request = SetApprovalModeRequest {
                mode: most.setting(),
                revision: None,
            };
            mode = runtime
                .set_approval_mode(thread.id, request)
                .await
                .map_err(core_error)?;
        }
        runtime
            .start_turn(thread.id, turn)
            .await
            .map_err(core_error)?;
        anyhow::Ok(mode.mode)
    }
    .await;
    match begun {
        Ok(mode) => Ok((thread, mode)),
        Err(error) => {
            // An empty chat would stay in the list.
            let _ = runtime.update_thread(thread.id, put_away()).await;
            Err(error)
        }
    }
}

async fn begin_there(
    client: &ApiClient,
    create: CreateThreadRequest,
    turn: StartTurnRequest,
    most: ApprovalMode,
) -> Result<(Thread, ApprovalMode)> {
    let thread = client.create_thread(create).await?;
    let begun = async {
        let mut mode = client.approval_mode(thread.id).await?;
        if mode.mode.reach() > most.reach() {
            let request = SetApprovalModeRequest {
                mode: most.setting(),
                revision: None,
            };
            mode = client.set_approval_mode(thread.id, &request).await?;
        }
        client.start_turn(thread.id, turn).await?;
        anyhow::Ok(mode.mode)
    }
    .await;
    match begun {
        Ok(mode) => Ok((thread, mode)),
        Err(error) => {
            let _ = client.update_thread(thread.id, put_away()).await;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Paths;
    use haarness_core::{
        EmptyToolRegistry, EventBus, ModelProvider, StaticProviderRegistry, ThreadRepository as _,
    };
    use haarness_mcp::NativeMcpRegistry;
    use haarness_protocol::TurnId;
    use haarness_server::{FilesystemSkillRegistry, ManagementRegistry as _};
    use haarness_store::SqliteStore;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    struct Home {
        root: tempfile::TempDir,
        service: ManagementService,
        runtime: Arc<AgentRuntime>,
        store: Arc<SqliteStore>,
    }

    impl Home {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let project = root.path().join("here");
            std::fs::create_dir_all(&project).unwrap();
            let project = dunce::canonicalize(project).unwrap();
            let paths = Paths::new(Some(&root.path().join("home"))).unwrap();
            let store = Arc::new(SqliteStore::in_memory().unwrap());
            let runtime = Arc::new(AgentRuntime::new(
                store.clone(),
                Arc::new(StaticProviderRegistry::new(vec![Arc::new(
                    super::super::tests::ClaudeCatalog,
                )
                    as Arc<dyn ModelProvider>])),
                Arc::new(EmptyToolRegistry),
                EventBus::new(8),
            ));
            let service = ManagementService::new(
                paths,
                project,
                true,
                Arc::new(FilesystemSkillRegistry::new(vec![])),
                Arc::new(NativeMcpRegistry::default()),
            );
            service.attach_runtime(&runtime);
            Self {
                root,
                service,
                runtime,
                store,
            }
        }

        async fn chat(&self, agent: &str, message: &str, mode: ApprovalMode) -> Thread {
            let thread = self
                .runtime
                .create_thread(CreateThreadRequest {
                    agent: Some(agent.into()),
                    provider: Some("acme".into()),
                    model: Some("claude-sonnet-5-5".into()),
                    ..Default::default()
                })
                .await
                .unwrap();
            let said = ItemData::UserMessage {
                text: message.into(),
                attachments: Vec::new(),
                queued: false,
                synthetic: false,
                command_line: None,
                hook: None,
            };
            self.store
                .append_items(thread.id, None, vec![said])
                .await
                .unwrap();
            self.runtime
                .set_approval_mode(
                    thread.id,
                    SetApprovalModeRequest {
                        mode: mode.setting(),
                        revision: None,
                    },
                )
                .await
                .unwrap();
            thread
        }

        /// Prepare and run a call as a turn does, approval given.
        async fn call(&self, from: ThreadId, input: Value) -> Result<Value> {
            let prepared = self
                .service
                .prepare("session_create", input, from)
                .await
                .map_err(core_error)?;
            self.service.session_create(&prepared, &context(from)).await
        }
    }

    fn context(thread_id: ThreadId) -> ToolContext {
        ToolContext {
            execution: haarness_core::ExecutionSettings::default(),
            thread_id,
            turn_id: TurnId::new(),
            workspace: std::env::temp_dir(),
            authorized_external_paths: Vec::new(),
            yolo: false,
            cancel: CancellationToken::new(),
            invoker: None,
        }
    }

    #[tokio::test]
    async fn a_new_chat_keeps_the_callers_agent_and_no_looser_approvals() {
        let home = Home::new();
        // The project's own default is Auto.
        for (mode, expected) in [
            (ApprovalMode::Review, "review"),
            (ApprovalMode::Auto, "auto"),
            (ApprovalMode::Yolo, "auto"),
        ] {
            let caller = home.chat("plan", "Open a chat for the docs", mode).await;
            let made = home
                .call(
                    caller.id,
                    json!({"message": "Write the docs", "title": "Docs"}),
                )
                .await
                .unwrap();
            assert_eq!(
                (&made["agent"], &made["title"]),
                (&json!("plan"), &json!("Docs"))
            );
            assert_eq!(made["approvals"], expected, "{mode:?}");
            let id: ThreadId = serde_json::from_value(made["threadId"].clone()).unwrap();
            assert_ne!(id, caller.id);
            let new = home.runtime.get_thread(id).await.unwrap();
            assert_eq!((new.parent_id, new.is_subagent), (None, false));
            assert_eq!(new.model, "claude-sonnet-5-5");
            let items = home.runtime.items(id, None).await.unwrap();
            let first = items.iter().find_map(|item| match &item.data {
                ItemData::UserMessage { text, .. } => Some(text.clone()),
                _ => None,
            });
            let first = first.unwrap();
            assert!(haarness_core::is_session_message(&first), "{first}");
            assert!(first.ends_with("Write the docs"), "{first}");
            // A chat an agent began starts none of its own.
            let error = home
                .call(id, json!({"message": "And another"}))
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("Only a person's message"),
                "{error}"
            );
        }
    }

    #[tokio::test]
    async fn what_was_approved_is_what_is_done() {
        let home = Home::new();
        let caller = home.chat("build", "Open a chat", ApprovalMode::Auto).await;
        let prepared = home
            .service
            .prepare("session_create", json!({"message": "Go"}), caller.id)
            .await
            .unwrap();
        assert_eq!(prepared[PREPARED]["agent"], "build");
        assert_eq!(
            prepared[PREPARED]["project"],
            home.service.workspace.to_string_lossy().as_ref()
        );
        // Another project than the one asked about, or none asked about.
        let mut forged = prepared.clone();
        forged["project"] = json!("/elsewhere");
        let unprepared = json!({"message": "Go"});
        for input in [forged, unprepared] {
            assert!(
                home.service
                    .session_create(&input, &context(caller.id))
                    .await
                    .is_err()
            );
        }
        // Approvals tightened while the question was open.
        home.runtime
            .set_approval_mode(
                caller.id,
                SetApprovalModeRequest {
                    mode: ApprovalMode::Review.setting(),
                    revision: None,
                },
            )
            .await
            .unwrap();
        let error = home
            .service
            .session_create(&prepared, &context(caller.id))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("changed while"), "{error}");
        assert_eq!(home.runtime.list_threads(true).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_subagent_cannot_open_a_chat_and_a_folder_must_be_a_known_project() {
        let home = Home::new();
        let caller = home.chat("build", "Open a chat", ApprovalMode::Auto).await;
        let child = home
            .runtime
            .create_thread(CreateThreadRequest {
                parent_id: Some(caller.id),
                provider: Some("acme".into()),
                model: Some("claude-sonnet-5-5".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let error = home
            .call(child.id, json!({"message": "Go"}))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("subagent"), "{error}");
        let stranger = home.root.path().join("stranger");
        std::fs::create_dir_all(&stranger).unwrap();
        let error = home
            .call(caller.id, json!({"message": "Go", "project": stranger}))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("not a project Pengby knows"),
            "{error}"
        );
        // Known, it is named by its folder, its id or its name.
        let manager = home.service.paths.workspace_manager().unwrap();
        let known = manager.register_local(&stranger).unwrap();
        for wanted in [known.path.as_str(), known.id.as_str(), known.name.as_str()] {
            let details = home
                .service
                .new_session_details(&json!({"project": wanted}), caller.id)
                .await
                .unwrap();
            assert_eq!(details["project"], known.path, "{wanted}");
        }
    }

    #[test]
    fn a_model_is_a_provider_and_a_model() {
        assert_eq!(model_of(&json!({})).unwrap(), None);
        assert_eq!(
            model_of(&json!({"model": "acme/org/one"})).unwrap(),
            Some(("acme".into(), "org/one".into()))
        );
        for refused in ["one", "acme/", "/one"] {
            assert!(model_of(&json!({"model": refused})).is_err(), "{refused}");
        }
    }
}
