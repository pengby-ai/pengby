//! Teams at work: a coordinator's chat, the chats of its members and the
//! board that wakes them.
//!
//! A member's chat is an ordinary chat under the coordinator's, so its
//! approvals, its events and Stop reach it as they reach any subagent, and it
//! opens, steers and stops like any other. What this adds is who may do what
//! (only the coordinator starts members, under its own ceiling), when a chat
//! that rests is woken (a message on the board names it), and what a turn's
//! end means for the others (its report, its status, the next message).
//!
//! Nothing polls. A message is stored first and then offered to whom it
//! names: a chat that rests starts a turn with it, one that works reads it
//! between its rounds, and one that can do neither now takes it when its turn
//! ends. Each message is taken from the board once, so the two never deliver
//! it twice.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use chrono::Utc;
use dashmap::DashMap;
use futures::future::BoxFuture;
use haarness_protocol::{
    CreateThreadRequest, InputDelivery, QueueInputRequest, RequestId, ShellCommandEndedBy,
    StartTurnRequest, TEAM_COORDINATOR, TEAM_MEMBER_UPDATED_EVENT, TEAM_MESSAGE_POSTED_EVENT,
    TEAM_TASK_UPDATED_EVENT, TEAM_UPDATED_EVENT, TEAM_USER, Team, TeamId, TeamMember,
    TeamMemberStatus, TeamMemberUpdated, TeamMessage, TeamMessagePosted, TeamSnapshot, TeamStatus,
    TeamStopRequest, TeamStopResponse, TeamTask, TeamTaskStatus, TeamTaskUpdated, TeamUpdated,
    TeamWorkspaceMode, TeamWorktreeOutcome, Thread, ThreadId, UpdateThreadRequest, team_mentions,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    AgentRuntime, AgentSnapshot, AsyncMutex, RunStance, RunnerTask, blocking, last_reply,
    subagent_model, validate_custom_agent_mode,
};
use crate::team::{self, BoardRead, TeamRepository, TeamTaskChange, TeamTaskDraft, TeamWorktrees};
use crate::{
    CoreError, CoreResult, EventBus, MAX_TEAM_WAKES, MAX_TEAM_WORKERS, TEAM_CREATE_TOOL,
    TEAM_POST_TOOL, TEAM_SNAPSHOT_MESSAGES, TEAM_SPAWN_TOOL, TEAM_STATUS_TOOL, TEAM_STOP_TOOL,
    TEAM_TASK_TOOL, ToolOutput,
};

/// How long a stopped member's turn may take to end before its worktree is
/// left as it is.
const STOP_WAIT: Duration = Duration::from_secs(15);

/// A chat's place in a team, as last read or written here.
#[derive(Clone)]
pub(super) struct Seat {
    team: Team,
    member: TeamMember,
}

impl Seat {
    /// Whether the chat works for a team that another chat leads.
    fn serves(&self) -> bool {
        !self.member.leads()
    }
}

/// How the turn that made a team answers approvals, for the turns that carry
/// its members' reports back into that chat.
#[derive(Clone, Default)]
struct LeadStance {
    stance: RunStance,
    tools: Option<HashMap<String, bool>>,
    follows_background: bool,
}

/// What came of offering a member its unread messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Woken {
    /// It has them: a turn began, or the running one reads them.
    Yes,
    /// It works where nothing can reach it; it takes them when its turn ends.
    Later,
    /// Nothing unread names it.
    Nothing,
    /// It is stopped, and only the person wakes it.
    Stopped,
    /// The team is paused or shut down.
    Held,
}

/// Every team of the project, for a runtime and its turns.
pub(super) struct Teams {
    store: Arc<dyn TeamRepository>,
    worktrees: Option<Arc<dyn TeamWorktrees>>,
    events: EventBus,
    /// For what cannot wait for the store: which tools a turn has, and a
    /// member's status while it waits for the person.
    seats: DashMap<ThreadId, Seat>,
    /// The members whose turn waits for the person.
    waiting: DashMap<ThreadId, ()>,
    /// Requests of turns the team itself starts, until they have started.
    own_turns: DashMap<RequestId, ()>,
    stances: DashMap<TeamId, LeadStance>,
    /// Orders a turn's start against the end of the one before it, whose
    /// status must not overwrite the newer one's.
    turns: AsyncMutex<()>,
    /// One member joins at a time, so a refused one leaves nothing behind.
    joining: AsyncMutex<()>,
}

impl Teams {
    fn publish(&self, root: ThreadId, event: &str, payload: Value) {
        self.events
            .publish_scoped(event, Some(root), Some(root), None, None, payload);
    }

    fn announce_team(&self, team: &Team) {
        for mut seat in self.seats.iter_mut() {
            if seat.team.id == team.id {
                seat.team = team.clone();
            }
        }
        self.publish(
            team.root_thread_id,
            TEAM_UPDATED_EVENT,
            json!(TeamUpdated { team: team.clone() }),
        );
    }

    fn announce_member(&self, team: &Team, member: TeamMember) {
        self.seats.insert(
            member.thread_id,
            Seat {
                team: team.clone(),
                member: member.clone(),
            },
        );
        let member = self.as_it_is(member);
        self.publish(
            team.root_thread_id,
            TEAM_MEMBER_UPDATED_EVENT,
            json!(TeamMemberUpdated { member }),
        );
    }

    fn announce_task(&self, team: &Team, task: &TeamTask) {
        self.publish(
            team.root_thread_id,
            TEAM_TASK_UPDATED_EVENT,
            json!(TeamTaskUpdated { task: task.clone() }),
        );
    }

    /// `member` with what the store does not follow: that its turn waits.
    fn as_it_is(&self, mut member: TeamMember) -> TeamMember {
        if member.status == TeamMemberStatus::Working
            && self.waiting.contains_key(&member.thread_id)
        {
            member.status = TeamMemberStatus::Waiting;
        }
        member
    }

    async fn snapshot(&self, id: TeamId, messages: usize) -> CoreResult<TeamSnapshot> {
        let mut snapshot = self.store.team_snapshot(id, messages).await?;
        snapshot.members = snapshot
            .members
            .into_iter()
            .map(|member| self.as_it_is(member))
            .collect();
        Ok(snapshot)
    }

    /// The seat of chat `thread`, read from the store and kept for
    /// [`Self::kept_seat`].
    async fn seat(&self, thread: ThreadId) -> CoreResult<Option<Seat>> {
        let seat = self
            .store
            .team_seat(thread)
            .await?
            .map(|(team, member)| Seat { team, member });
        match &seat {
            Some(seat) => {
                self.seats.insert(thread, seat.clone());
            }
            None => {
                self.seats.remove(&thread);
            }
        }
        Ok(seat)
    }

    fn kept_seat(&self, thread: ThreadId) -> Option<Seat> {
        self.seats.get(&thread).map(|seat| seat.clone())
    }

    async fn set_status(&self, id: TeamId, status: TeamStatus) -> CoreResult<()> {
        if let Some(team) = self.store.set_team_status(id, status).await? {
            self.announce_team(&team);
        }
        Ok(())
    }

    async fn set_member_status(
        &self,
        team: &Team,
        member: &TeamMember,
        status: TeamMemberStatus,
    ) -> CoreResult<()> {
        let changed = self.store.set_team_member_status(member.id, status).await?;
        if let Some(member) = changed {
            self.announce_member(team, member);
        }
        Ok(())
    }

    /// Stores `body` as `author`'s and shows it to every client.
    async fn post(
        &self,
        team: &Team,
        author: &str,
        body: &str,
        mentions: Vec<String>,
    ) -> CoreResult<TeamMessage> {
        let message = self
            .store
            .post_team_message(team.id, author, body, mentions)
            .await?;
        self.publish(
            team.root_thread_id,
            TEAM_MESSAGE_POSTED_EVENT,
            json!(TeamMessagePosted {
                message: message.clone()
            }),
        );
        Ok(message)
    }

    /// A member's turn began or ended a wait for the person.
    fn note_wait(&self, thread: ThreadId, waits: bool) {
        let Some(seat) = self.kept_seat(thread) else {
            return;
        };
        let changed = if waits {
            self.waiting.insert(thread, ()).is_none()
        } else {
            self.waiting.remove(&thread).is_some()
        };
        if changed {
            let member = self.as_it_is(TeamMember {
                status: TeamMemberStatus::Working,
                ..seat.member
            });
            self.publish(
                seat.team.root_thread_id,
                TEAM_MEMBER_UPDATED_EVENT,
                json!(TeamMemberUpdated { member }),
            );
        }
    }
}

/// A trimmed text field of a call, `None` when it is blank or missing.
fn text<'a>(arguments: &'a Value, name: &str) -> Option<&'a str> {
    arguments[name]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn required<'a>(arguments: &'a Value, tool: &str, name: &str) -> CoreResult<&'a str> {
    text(arguments, name).ok_or_else(|| CoreError::Invalid(format!("{tool}.{name} is required")))
}

/// A list of ids, `None` when the call leaves it out.
fn ids(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|ids| {
        ids.iter()
            .filter_map(|id| id.as_str().map(|id| id.trim().to_owned()))
            .filter(|id| !id.is_empty())
            .collect()
    })
}

fn task_status(arguments: &Value) -> CoreResult<Option<TeamTaskStatus>> {
    text(arguments, "status")
        .map(|status| {
            serde_json::from_value(json!(status)).map_err(|_| {
                CoreError::Invalid(format!(
                    "\"{status}\" is no task status: use open, in_progress, review, done or blocked"
                ))
            })
        })
        .transpose()
}

/// The name an owner field means: a member's, with or without its `@`.
fn owner_name(owner: &str) -> String {
    owner.trim().trim_start_matches('@').to_ascii_lowercase()
}

fn task_draft(arguments: &Value) -> CoreResult<TeamTaskDraft> {
    team::clean_draft(TeamTaskDraft {
        title: text(arguments, "title").unwrap_or_default().to_owned(),
        description: text(arguments, "description")
            .unwrap_or_default()
            .to_owned(),
        owner: text(arguments, "owner").map(owner_name),
        status: task_status(arguments)?.unwrap_or_default(),
        depends_on: ids(&arguments["depends_on"]).unwrap_or_default(),
    })
}

/// `@a, @b and @c`.
fn listed(names: &[String]) -> String {
    let mentions: Vec<_> = names.iter().map(|name| format!("@{name}")).collect();
    match mentions.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// What a tool says and what clients draw from it: the team without its board.
fn answer(text: String, team: &Team, more: Value) -> ToolOutput {
    let mut metadata = json!({"team": {"id": team.id, "title": team.title}});
    if let (Some(metadata), Value::Object(more)) = (metadata["team"].as_object_mut(), more) {
        metadata.extend(more);
    }
    ToolOutput { text, metadata }
}

fn no_team() -> CoreError {
    CoreError::Conflict("This chat leads no team. Make one with team_create first.".into())
}

fn teams_unavailable() -> CoreError {
    CoreError::Invalid("Agent teams are not available here.".into())
}

impl AgentRuntime {
    /// Let chats lead teams, kept in `store`, whose members may work in
    /// worktrees `worktrees` makes. Without it nobody can be given a
    /// worktree.
    #[must_use]
    pub fn with_teams(
        mut self,
        store: Arc<dyn TeamRepository>,
        worktrees: Option<Arc<dyn TeamWorktrees>>,
    ) -> Self {
        self.teams = Some(Arc::new(Teams {
            store,
            worktrees,
            events: self.events.clone(),
            seats: DashMap::new(),
            waiting: DashMap::new(),
            own_turns: DashMap::new(),
            stances: DashMap::new(),
            turns: AsyncMutex::new(()),
            joining: AsyncMutex::new(()),
        }));
        self
    }

    /// Whether chats here can lead teams.
    #[must_use]
    pub fn has_teams(&self) -> bool {
        self.teams.is_some()
    }

    /// `/swarm`, when `name` is it and chats here can lead teams.
    pub(super) fn swarm_named(&self, name: &str) -> Option<haarness_protocol::CommandInfo> {
        (self.has_teams() && name.eq_ignore_ascii_case(haarness_protocol::SWARM_COMMAND))
            .then(crate::swarm_command)
    }

    fn team_hub(&self) -> CoreResult<&Arc<Teams>> {
        self.teams.as_ref().ok_or_else(teams_unavailable)
    }

    /// The project's teams, the newest first; with `thread`, the one that
    /// chat leads or works for now.
    pub async fn teams(&self, thread: Option<ThreadId>, limit: usize) -> CoreResult<Vec<Team>> {
        let Some(teams) = &self.teams else {
            return Ok(Vec::new());
        };
        match thread {
            Some(thread) => {
                self.repository.get_thread(thread).await?;
                Ok(teams
                    .seat(thread)
                    .await?
                    .map(|seat| seat.team)
                    .into_iter()
                    .collect())
            }
            None => teams.store.list_teams(limit).await,
        }
    }

    /// A team as it is now.
    pub async fn team(&self, id: TeamId) -> CoreResult<TeamSnapshot> {
        self.team_hub()?.snapshot(id, TEAM_SNAPSHOT_MESSAGES).await
    }

    /// A team in words, for a client that shows text only.
    pub async fn team_text(&self, id: TeamId) -> CoreResult<String> {
        let snapshot = self.team_hub()?.snapshot(id, 5).await?;
        Ok(team::status_text(&snapshot, None, &snapshot.messages))
    }

    /// What the person writes on a team's board. It wakes whom it names, and
    /// the coordinator when it names nobody; a paused or completed team works
    /// again.
    pub async fn post_to_team(&self, id: TeamId, body: &str) -> CoreResult<TeamMessage> {
        let teams = self.team_hub()?;
        let body = team::message_body(body)?;
        let snapshot = teams.store.team_snapshot(id, 0).await?;
        if !snapshot.team.status.open() {
            return Err(CoreError::Conflict(
                "This team is shut down. Start a new one, or write to its chats directly.".into(),
            ));
        }
        let names = snapshot.members.iter().map(|member| member.name.as_str());
        let mut mentions = team_mentions(&body, names);
        if mentions.is_empty() {
            mentions.push(TEAM_COORDINATOR.into());
        }
        teams.store.reset_team_wakes(id).await?;
        let message = teams
            .post(&snapshot.team, TEAM_USER, &body, mentions)
            .await?;
        teams.set_status(id, TeamStatus::Active).await?;
        self.wake_all(id).await;
        Ok(message)
    }

    /// Stops the member the request names, or the whole team for good, with
    /// the turns that run there. Only the person comes here; the coordinator
    /// stops members with its tool.
    pub async fn stop_team(
        &self,
        id: TeamId,
        request: TeamStopRequest,
    ) -> CoreResult<TeamStopResponse> {
        let teams = self.team_hub()?;
        let whole = request.member.is_none();
        let response = self
            .stop_members(id, request, TeamStatus::Stopped, TEAM_USER)
            .await?;
        if whole {
            // The coordinator would go on leading a team that is no more.
            self.interrupt_chat(response.team.team.root_thread_id)
                .await?;
        }
        Ok(TeamStopResponse {
            team: teams.snapshot(id, TEAM_SNAPSHOT_MESSAGES).await?,
            ..response
        })
    }

    async fn stop_members(
        &self,
        id: TeamId,
        request: TeamStopRequest,
        closes_as: TeamStatus,
        by: &str,
    ) -> CoreResult<TeamStopResponse> {
        let teams = self.team_hub()?;
        let snapshot = teams.store.team_snapshot(id, 0).await?;
        let named = request.member.as_deref().map(owner_name);
        let stopped: Vec<TeamMember> = match &named {
            Some(name) if name == TEAM_COORDINATOR => {
                return Err(CoreError::Invalid(
                    "The coordinator stops with its team: leave member out to stop both.".into(),
                ));
            }
            Some(name) => snapshot
                .members
                .iter()
                .filter(|member| member.name == *name)
                .cloned()
                .collect(),
            None => snapshot
                .members
                .iter()
                .filter(|member| !member.leads())
                .cloned()
                .collect(),
        };
        if let (Some(name), true) = (&named, stopped.is_empty()) {
            return Err(CoreError::NotFound(format!("team member {name}")));
        }
        // Closed first, so no member that ends now wakes another.
        if named.is_none() {
            teams.set_status(id, closes_as).await?;
        }
        for member in &stopped {
            self.background_ledger
                .team_settled(snapshot.team.root_thread_id, member.thread_id);
            // A member that finished its part keeps saying so when the team
            // closes around it.
            let rests = !self.active.contains_key(&member.thread_id);
            if named.is_some() || !rests {
                teams
                    .set_member_status(&snapshot.team, member, TeamMemberStatus::Stopped)
                    .await?;
            }
        }
        futures::future::try_join_all(
            stopped
                .iter()
                .map(|member| self.interrupt_chat(member.thread_id)),
        )
        .await?;
        if let Some(name) = &named
            && by == TEAM_USER
            && snapshot.team.status.open()
        {
            // The coordinator reads it with its next message; it need not act
            // on what the person did on purpose.
            teams
                .post(
                    &snapshot.team,
                    TEAM_USER,
                    &format!("I stopped {name}."),
                    vec![],
                )
                .await?;
        }
        let mut worktrees = Vec::new();
        for member in stopped {
            worktrees.extend(
                self.settle_worktree(&snapshot.team, member, request.clean_worktrees)
                    .await?,
            );
        }
        Ok(TeamStopResponse {
            team: teams.snapshot(id, TEAM_SNAPSHOT_MESSAGES).await?,
            worktrees,
        })
    }

    /// Stops the turn that runs in `thread` and the commands it left running,
    /// and waits for both to end.
    async fn interrupt_chat(&self, thread: ThreadId) -> CoreResult<()> {
        let turn = self.active.get(&thread).map(|active| active.id);
        if let Some(turn) = turn {
            match self.interrupt(turn).await {
                Ok(_) | Err(CoreError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        self.stop_commands_of(
            &std::collections::HashSet::from([thread]),
            ShellCommandEndedBy::ChatStopped,
        );
        if turn.is_some() {
            let quiet = self.wait_until_quiet(thread, false, STOP_WAIT, CancellationToken::new());
            if let Err(error) = quiet.await {
                tracing::warn!(%error, %thread, "a stopped member's turn has not ended yet");
            }
        }
        Ok(())
    }

    /// Removes the worktree of a stopped `member` when `clean` asks for it
    /// and it holds nothing to lose; says what became of it.
    async fn settle_worktree(
        &self,
        team: &Team,
        member: TeamMember,
        clean: bool,
    ) -> CoreResult<Option<TeamWorktreeOutcome>> {
        let teams = self.team_hub()?;
        let Some(path) = member.worktree_path.clone() else {
            return Ok(None);
        };
        let mut outcome = TeamWorktreeOutcome {
            member: member.name.clone(),
            path: path.clone(),
            branch: member.branch.clone(),
            removed: false,
            reason: None,
        };
        if !clean {
            return Ok(Some(outcome));
        }
        let Some(worktrees) = teams.worktrees.clone() else {
            return Ok(Some(outcome));
        };
        if self.active.contains_key(&member.thread_id) {
            outcome.reason = Some("its turn has not ended yet".into());
            return Ok(Some(outcome));
        }
        self.stop_commands_in(Path::new(&path)).await;
        match blocking(move || worktrees.remove_if_spent(&path)).await {
            Ok(Ok(())) => {
                outcome.removed = true;
                let member = teams.store.forget_team_worktree(member.id).await?;
                teams.announce_member(team, member);
            }
            Ok(Err(reason)) => outcome.reason = Some(reason),
            Err(error) => outcome.reason = Some(error.to_string()),
        }
        Ok(Some(outcome))
    }

    /// The folder of a chat that works in a worktree Pengby made; `None` when
    /// `directory` is a chat folder, or teams have no worktrees here.
    pub(super) async fn team_worktree(&self, directory: &str) -> Option<CoreResult<PathBuf>> {
        if crate::chat_folders::names_one(&self.workspace, directory) {
            return None;
        }
        let worktrees = self.teams.as_ref()?.worktrees.clone()?;
        let directory = directory.to_owned();
        Some(blocking(move || worktrees.open(&directory)).await)
    }

    /// The boundary a turn in `thread` works under besides its own: a member
    /// never does what its coordinator may not, whoever starts the turn.
    pub(super) async fn team_ceilings(
        &self,
        thread: ThreadId,
    ) -> CoreResult<Vec<Vec<crate::PermissionRule>>> {
        let Some(teams) = &self.teams else {
            return Ok(Vec::new());
        };
        match teams.seat(thread).await? {
            Some(seat) if seat.serves() => {
                self.permission_boundary_for_lineage(seat.team.root_thread_id)
                    .await
            }
            _ => Ok(Vec::new()),
        }
    }

    /// A turn began in `thread`.
    pub(super) async fn team_turn_started(&self, thread: ThreadId, request: &StartTurnRequest) {
        if let Some(teams) = &self.teams
            && let Err(error) = self.note_turn_start(teams, thread, request).await
        {
            tracing::warn!(%error, %thread, "could not note a turn's start in its team");
        }
    }

    async fn note_turn_start(
        &self,
        teams: &Arc<Teams>,
        thread: ThreadId,
        request: &StartTurnRequest,
    ) -> CoreResult<()> {
        let own = teams.own_turns.remove(&request.request_id).is_some();
        let Some(seat) = teams.seat(thread).await? else {
            return Ok(());
        };
        let Seat { team, member } = seat;
        {
            let _order = teams.turns.lock().await;
            teams.waiting.remove(&thread);
            if own && !member.leads() {
                self.background_ledger
                    .team_owes(team.root_thread_id, thread);
            }
            teams
                .set_member_status(&team, &member, TeamMemberStatus::Working)
                .await?;
        }
        // The person writes in the coordinator's chat: the team goes on.
        if member.leads() && !own && !request.synthetic {
            teams.store.reset_team_wakes(team.id).await?;
            if team.status == TeamStatus::Paused {
                teams.set_status(team.id, TeamStatus::Active).await?;
                tokio::spawn(self.clone().wake_later(team.id));
            }
        }
        Ok(())
    }

    // Named, boxed and `Send` by its type: waking starts turns, whose start
    // comes here, and that recursion is opaque to `Send` checks otherwise.
    fn wake_later(self, team: TeamId) -> BoxFuture<'static, ()> {
        Box::pin(async move { self.wake_all(team).await })
    }

    /// Offers every member of `team` what it has not read.
    async fn wake_all(&self, team: TeamId) {
        let Some(teams) = &self.teams else {
            return;
        };
        let names = match teams.store.team_snapshot(team, 0).await {
            Ok(snapshot) => snapshot
                .members
                .into_iter()
                .map(|member| member.name)
                .collect::<Vec<_>>(),
            Err(error) => {
                tracing::warn!(%error, %team, "could not read a team to wake its members");
                return;
            }
        };
        for name in names {
            self.wake_or_warn(team, &name, None).await;
        }
    }

    async fn wake_or_warn(&self, team: TeamId, name: &str, settles: Option<ThreadId>) {
        if let Err(error) = self.wake(team, name, settles).await {
            tracing::warn!(%error, %team, member = name, "could not wake a team member");
        }
    }

    /// Offers member `name` what it has not read. `settles` is the member
    /// whose report this carries to the coordinator: it stops being owed the
    /// moment the coordinator has it, so the coordinator's chat never looks
    /// done in between.
    fn wake<'a>(
        &'a self,
        team: TeamId,
        name: &'a str,
        settles: Option<ThreadId>,
    ) -> BoxFuture<'a, CoreResult<Woken>> {
        Box::pin(async move {
            let teams = self.team_hub()?;
            let snapshot = teams.store.team_snapshot(team, 0).await?;
            let root = snapshot.team.root_thread_id;
            let settle = || {
                if let Some(settled) = settles {
                    self.background_ledger.team_settled(root, settled);
                }
            };
            let woken = self.offer(teams, &snapshot, name, &settle).await;
            settle();
            woken
        })
    }

    async fn offer(
        &self,
        teams: &Arc<Teams>,
        snapshot: &TeamSnapshot,
        name: &str,
        settle: &(dyn Fn() + Send + Sync),
    ) -> CoreResult<Woken> {
        let team = &snapshot.team;
        let member = snapshot
            .members
            .iter()
            .find(|member| member.name == name)
            .ok_or_else(|| CoreError::NotFound(format!("team member {name}")))?;
        if team.status != TeamStatus::Active {
            return Ok(Woken::Held);
        }
        let thread = member.thread_id;
        let unreachable = self
            .active
            .get(&thread)
            .is_some_and(|active| !active.takes_steers);
        if unreachable {
            return Ok(Woken::Later);
        }
        let stopped = member.status == TeamMemberStatus::Stopped;
        let read = if stopped {
            BoardRead::NamedByPerson
        } else {
            BoardRead::Named
        };
        let unread = teams.store.read_team_board(member.id, read).await?;
        let Some(first) = unread.first() else {
            return Ok(if stopped {
                Woken::Stopped
            } else {
                Woken::Nothing
            });
        };
        let by_person = unread.iter().any(|message| message.author == TEAM_USER);
        if !by_person && !teams.store.count_team_wake(team.id, MAX_TEAM_WAKES).await? {
            teams
                .store
                .unread_team_board(member.id, first.sequence)
                .await?;
            tracing::info!(team = %team.id, "paused a team whose members kept waking each other");
            teams.set_status(team.id, TeamStatus::Paused).await?;
            return Ok(Woken::Held);
        }
        let lead = if member.leads() {
            teams
                .stances
                .get(&team.id)
                .map(|stance| stance.clone())
                .unwrap_or_default()
        } else {
            self.member_stance(thread)
        };
        let handoff = member.leads().then(|| {
            self.background_ledger
                .hand_off(thread, RequestId::new(), || {})
        });
        settle();
        let request_id = handoff.as_ref().map_or_else(
            RequestId::new,
            crate::background::BackgroundHandoff::request_id,
        );
        teams.own_turns.insert(request_id, ());
        if !member.leads() {
            self.background_ledger
                .team_owes(team.root_thread_id, thread);
        }
        let request = QueueInputRequest {
            delivery: InputDelivery::Steer,
            request_id,
            text: team::wake_text(member, &unread),
            synthetic: true,
            follows_background: lead.follows_background,
            ..Default::default()
        };
        let taken = self
            .queue_input_with_options(
                thread,
                request,
                lead.stance.auto_approve,
                lead.stance.unattended,
                lead.tools,
                handoff.as_ref(),
            )
            .await;
        teams.own_turns.remove(&request_id);
        if let Err(error) = taken {
            // They are still to be read, by a wake that can carry them.
            teams
                .store
                .unread_team_board(member.id, first.sequence)
                .await?;
            self.background_ledger
                .team_settled(team.root_thread_id, thread);
            if !member.leads() {
                teams
                    .set_member_status(team, member, TeamMemberStatus::Failed)
                    .await?;
            }
            return Err(error);
        }
        Ok(Woken::Yes)
    }

    /// How a turn the team starts in a member's chat answers approvals: as
    /// the turn that made the member did.
    fn member_stance(&self, thread: ThreadId) -> LeadStance {
        let stance = self.run_stances.of(thread).unwrap_or_default();
        LeadStance {
            stance,
            // Nobody answers a question there.
            tools: stance
                .auto_approve
                .then(|| HashMap::from([("question".into(), false)])),
            follows_background: false,
        }
    }

    /// A turn of `task` ended: what it means for the team its chat is in.
    pub(super) async fn team_turn_ended(&self, task: &RunnerTask, result: &CoreResult<()>) {
        // The next start says what the shutdown cut off (see
        // `recover_teams`), so its turns stay as working ones here.
        let Some(teams) = self
            .teams
            .as_ref()
            .filter(|_| self.stopping.lock().is_none())
        else {
            return;
        };
        if let Err(error) = self.note_turn_end(teams, task, result).await {
            tracing::warn!(%error, thread = %task.thread.id, "could not note a turn's end in its team");
        }
    }

    async fn note_turn_end(
        &self,
        teams: &Arc<Teams>,
        task: &RunnerTask,
        result: &CoreResult<()>,
    ) -> CoreResult<()> {
        let thread = task.thread.id;
        let Some(Seat { team, member }) = teams.seat(thread).await? else {
            return Ok(());
        };
        let stopped = matches!(result, Err(CoreError::Cancelled));
        let owed = self
            .background_ledger
            .team_owed_by(team.root_thread_id, thread);
        let report = if member.leads() || stopped || !team.status.open() {
            None
        } else {
            // A word on the way is not the end: what the turn came to is
            // reported too, unless that word was the last thing it did.
            let items = self.repository.list_items(thread, None).await?;
            let since = team::worked_since_report(&items, task.turn.id);
            match result {
                Ok(()) if owed || since == Some(true) => Some(team::unposted_report(
                    last_reply(&items, task.turn.id).as_deref(),
                )),
                Err(error) if owed || since.is_some() => {
                    Some(team::failure_report(&task.visible_error(error)))
                }
                _ => None,
            }
        };
        let snapshot = teams.store.team_snapshot(team.id, 0).await?;
        {
            let _order = teams.turns.lock().await;
            // A turn that began meanwhile says how the chat stands.
            if !self.active.contains_key(&thread) {
                teams.waiting.remove(&thread);
                let status = match result {
                    Ok(()) => {
                        let mut own = snapshot
                            .tasks
                            .iter()
                            .filter(|task| task.owner.as_deref() == Some(member.name.as_str()))
                            .peekable();
                        if own.peek().is_some()
                            && own.all(|task| task.status == TeamTaskStatus::Done)
                        {
                            TeamMemberStatus::Done
                        } else {
                            TeamMemberStatus::Idle
                        }
                    }
                    Err(CoreError::Cancelled) if !member.leads() => TeamMemberStatus::Stopped,
                    Err(CoreError::Cancelled) => TeamMemberStatus::Idle,
                    Err(_) => TeamMemberStatus::Failed,
                };
                teams.set_member_status(&team, &member, status).await?;
            }
        }
        if let Some(report) = report {
            teams
                .post(&team, &member.name, &report, vec![TEAM_COORDINATOR.into()])
                .await?;
            self.wake(team.id, TEAM_COORDINATOR, Some(thread)).await?;
        } else if !self.active.contains_key(&thread) {
            self.background_ledger
                .team_settled(team.root_thread_id, thread);
        }
        // What came while nothing could reach it.
        let woken = self.wake(team.id, &member.name, None).await?;
        if !member.leads() || team.status != TeamStatus::Active {
            return Ok(());
        }
        // The person stopped the coordinator: its members' reports stay on
        // the board instead of starting it again.
        if stopped && !task.answer_steer.load(Ordering::SeqCst) {
            return teams.set_status(team.id, TeamStatus::Paused).await;
        }
        let rests = |member: &TeamMember| {
            member.thread_id == thread || !self.active.contains_key(&member.thread_id)
        };
        if result.is_ok()
            && woken == Woken::Nothing
            && team::all_done(&snapshot.tasks)
            && snapshot.members.iter().all(rests)
            && self.background_ledger.team_owed(thread) == 0
        {
            teams.set_status(team.id, TeamStatus::Completed).await?;
        }
        Ok(())
    }

    /// Settles the teams a restart cut off: members it found at work rest,
    /// say so on the board, and the team waits for the person's word.
    pub(super) async fn recover_teams(&self) -> CoreResult<()> {
        let Some(teams) = &self.teams else {
            return Ok(());
        };
        for team in teams.store.list_teams(usize::from(u16::MAX)).await? {
            if !team.status.open() {
                continue;
            }
            let snapshot = teams.store.team_snapshot(team.id, 0).await?;
            let cut_off: Vec<_> = snapshot
                .members
                .iter()
                .filter(|member| member.status.busy())
                .collect();
            for member in &cut_off {
                teams
                    .set_member_status(&team, member, TeamMemberStatus::Idle)
                    .await?;
                if !member.leads() {
                    let body = format!(
                        "@{TEAM_COORDINATOR} My turn was cut off when Pengby restarted. What I had done is in place; wake me to go on."
                    );
                    teams
                        .post(&team, &member.name, &body, vec![TEAM_COORDINATOR.into()])
                        .await?;
                }
            }
            if !cut_off.is_empty() && team.status == TeamStatus::Active {
                teams.set_status(team.id, TeamStatus::Paused).await?;
            }
        }
        Ok(())
    }

    /// Makes chat `lead` the coordinator of a new team.
    async fn create_team(
        &self,
        lead: &Thread,
        stance: LeadStance,
        (title, goal, tasks): (&str, &str, Vec<TeamTaskDraft>),
    ) -> CoreResult<TeamSnapshot> {
        let teams = self.team_hub()?;
        let now = Utc::now();
        let team = Team {
            id: TeamId::new(),
            title: team::team_title(title)?,
            goal: team::team_goal(goal)?,
            root_thread_id: lead.id,
            status: TeamStatus::Active,
            created_at: now,
            updated_at: now,
        };
        let coordinator = TeamMember {
            id: Uuid::now_v7(),
            team_id: team.id,
            name: TEAM_COORDINATOR.into(),
            role: "Leads the team".into(),
            thread_id: lead.id,
            agent: lead.agent.clone(),
            provider: lead.provider.clone(),
            model: lead.model.clone(),
            engine: lead.engine.clone(),
            workspace_mode: TeamWorkspaceMode::Inherit,
            worktree_path: None,
            branch: None,
            status: TeamMemberStatus::Working,
            created_at: now,
        };
        teams
            .store
            .create_team(team.clone(), coordinator.clone(), tasks)
            .await?;
        teams.stances.insert(team.id, stance);
        teams.announce_team(&team);
        teams.announce_member(&team, coordinator);
        let snapshot = teams.snapshot(team.id, TEAM_SNAPSHOT_MESSAGES).await?;
        for task in &snapshot.tasks {
            teams.announce_task(&team, task);
        }
        Ok(snapshot)
    }
}

/// A member to be, as its coordinator's call describes it.
struct Recruit {
    name: String,
    role: String,
    brief: String,
    mode: TeamWorkspaceMode,
    agent: AgentSnapshot,
    provider: String,
    model: String,
    notice: Option<String>,
}

impl RunnerTask {
    fn team_seat(&self) -> Option<Seat> {
        self.teams.as_ref()?.kept_seat(self.thread.id)
    }

    /// A member's turn waits for the person, or no longer does.
    pub(super) fn note_team_wait(&self, state: &str) {
        if self.depth == 0
            && let Some(teams) = &self.teams
        {
            teams.note_wait(self.thread.id, state.starts_with("waiting_"));
        }
    }

    /// What the team says about tool `name` in this turn, whose prompt is
    /// `prompt`: `false` when it is not to be had. Only the coordinator
    /// starts agents: a member has no tool that would, so a team never grows
    /// past what its coordinator, and whoever approves for it, decided.
    pub(super) fn team_allows(&self, name: &str, prompt: &str) -> bool {
        let seat = self.team_seat();
        let serves = seat.as_ref().is_some_and(Seat::serves);
        if !crate::is_team_tool(name) {
            return !(serves && starts_agents(name));
        }
        if self.teams.is_none() || self.depth > 0 {
            return false;
        }
        if let Some(seat) = seat.as_ref().filter(|seat| seat.serves()) {
            return seat.team.status.open()
                && matches!(name, TEAM_POST_TOOL | TEAM_TASK_TOOL | TEAM_STATUS_TOOL);
        }
        // Whoever started any other child takes its answer.
        if self.thread.is_subagent || self.workflow_agent || self.output_schema.is_some() {
            return false;
        }
        if let Some(enabled) = self
            .request
            .tools
            .as_ref()
            .and_then(|tools| tools.get(name))
        {
            return *enabled;
        }
        seat.is_some_and(|seat| seat.team.status.open())
            || self
                .command
                .as_ref()
                .is_some_and(|command| command.name == haarness_protocol::SWARM_COMMAND)
            || (!self.request.synthetic && team::asks_for_team(prompt))
    }

    /// Runs a team tool. Its approval, where one is due, is given.
    // Boxed and `Send` by its type: it starts turns, which run calls.
    pub(super) fn team_call<'a>(
        &'a self,
        name: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, CoreResult<ToolOutput>> {
        Box::pin(async move {
            let teams = self.teams.as_ref().ok_or_else(teams_unavailable)?;
            let seat = teams.seat(self.thread.id).await?;
            if name == TEAM_CREATE_TOOL {
                return self.team_create(seat, arguments).await;
            }
            let seat = seat
                .filter(|seat| seat.team.status.open() || name == TEAM_STATUS_TOOL)
                .ok_or_else(no_team)?;
            match name {
                TEAM_SPAWN_TOOL => self.team_spawn(teams, seat, arguments).await,
                TEAM_POST_TOOL => self.team_post(teams, seat, arguments).await,
                TEAM_TASK_TOOL => self.team_task(teams, seat, arguments).await,
                TEAM_STATUS_TOOL => self.team_status(teams, seat).await,
                TEAM_STOP_TOOL => self.team_stop(seat, arguments).await,
                _ => Err(CoreError::Tool(format!("unknown tool: {name}"))),
            }
        })
    }

    async fn team_create(&self, seat: Option<Seat>, arguments: &Value) -> CoreResult<ToolOutput> {
        if seat.is_some_and(|seat| seat.serves()) || self.thread.is_subagent || self.depth > 0 {
            return Err(only_the_coordinator("starts a team"));
        }
        let title = required(arguments, TEAM_CREATE_TOOL, "title")?;
        let goal = required(arguments, TEAM_CREATE_TOOL, "goal")?;
        let tasks = arguments["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(task_draft)
            .collect::<CoreResult<Vec<_>>>()?;
        let stance = LeadStance {
            stance: RunStance {
                auto_approve: self.request.auto_approve,
                unattended: self.unattended,
            },
            tools: self
                .request
                .auto_approve
                .then(|| self.request.tools.clone())
                .flatten(),
            follows_background: self.request.follows_background,
        };
        let snapshot = self
            .live_runtime()
            .create_team(&self.thread, stance, (title, goal, tasks))
            .await?;
        let mut said = format!("The team \"{}\" is ready.", snapshot.team.title);
        if !snapshot.tasks.is_empty() {
            said.push_str(" Its tasks:");
            for task in &snapshot.tasks {
                said.push_str("\n- ");
                said.push_str(&team::task_line(task));
            }
        }
        said.push_str("\n\nStart its members with team_spawn.");
        Ok(answer(
            said,
            &snapshot.team,
            json!({"tasks": snapshot.tasks.len()}),
        ))
    }

    /// The agent, model and folder a spawn call asks for, settled before
    /// anything is made.
    fn recruit(&self, arguments: &Value) -> CoreResult<Recruit> {
        let name = team::member_name(required(arguments, TEAM_SPAWN_TOOL, "name")?)?;
        let role = team::member_role(required(arguments, TEAM_SPAWN_TOOL, "role")?)?;
        let brief = team::message_body(required(arguments, TEAM_SPAWN_TOOL, "brief")?)?;
        let mode = team::workspace_mode(arguments["workspace"].as_str())?;
        let own = self.request.agent.as_deref().unwrap_or(&self.thread.agent);
        // One that may only write its plans changes no files of the project.
        let changes_nothing = || {
            self.permission_engine(own).evaluate("edit:src/any") == crate::PermissionDecision::Deny
        };
        if mode == TeamWorkspaceMode::Worktree && changes_nothing() {
            return Err(CoreError::Invalid(format!(
                "The {own} agent changes no files, and neither does who works for it: use workspace \"inherit\"."
            )));
        }
        let usable = |id: &str| {
            let custom = self.live_agent(id);
            match &custom {
                Some(custom) => validate_custom_agent_mode(custom, true)?,
                None if crate::builtin_profiles()
                    .iter()
                    .any(|profile| profile.id == id) => {}
                None => return Err(CoreError::Invalid(format!("Unknown agent: {id}"))),
            }
            if self.config.disabled_agents.iter().any(|name| name == id) {
                return Err(CoreError::Invalid(format!("Agent is disabled: {id}")));
            }
            Ok(AgentSnapshot {
                custom,
                id: id.to_owned(),
            })
        };
        let agent = match text(arguments, "agent") {
            Some(named) => usable(named)?,
            // The coordinator's own, unless it only leads chats.
            None => usable(own).or_else(|_| usable("build"))?,
        };
        let on_engine = agent
            .custom
            .as_ref()
            .is_some_and(|custom| custom.external_engine().is_some());
        let ((provider, model), notice) = if on_engine {
            // The engine brings its own; creating the chat settles it.
            let model = text(arguments, "model").unwrap_or_default().to_owned();
            ((String::new(), model), None)
        } else {
            subagent_model(
                self.providers.as_ref(),
                &self.turn.provider,
                &self.turn.model,
                text(arguments, "model"),
                agent
                    .custom
                    .as_ref()
                    .and_then(|custom| custom.model.as_deref()),
            )?
        };
        Ok(Recruit {
            name,
            role,
            brief,
            mode,
            agent,
            provider,
            model,
            notice,
        })
    }

    async fn team_spawn(
        &self,
        teams: &Arc<Teams>,
        seat: Seat,
        arguments: &Value,
    ) -> CoreResult<ToolOutput> {
        if seat.serves() || self.depth > 0 {
            return Err(only_the_coordinator("starts members"));
        }
        let recruit = self.recruit(arguments)?;
        let _joining = teams.joining.lock().await;
        let snapshot = teams.store.team_snapshot(seat.team.id, 0).await?;
        let team = &snapshot.team;
        if snapshot
            .members
            .iter()
            .any(|member| member.name == recruit.name)
        {
            return Err(CoreError::Conflict(format!(
                "The team already has a member named {0}. Give it more work with @{0} in team_post, or pick another name.",
                recruit.name
            )));
        }
        if snapshot.members.len() > MAX_TEAM_WORKERS {
            return Err(CoreError::Conflict(format!(
                "The team already has {MAX_TEAM_WORKERS} members, the most one can have. Give the work to one of them."
            )));
        }
        if self.cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let mut worktree = None;
        if recruit.mode == TeamWorkspaceMode::Worktree {
            let Some(maker) = teams.worktrees.clone() else {
                return Err(CoreError::Invalid(
                    "No Git worktree can be made here: use workspace \"inherit\".".into(),
                ));
            };
            let from = self.workspace.clone();
            let name = team::worktree_name(team, &recruit.name);
            let branch = team::member_branch(team, &recruit.name);
            worktree = Some(blocking(move || maker.create(&from, &name, &branch)).await?);
        }
        let folder = worktree.as_ref().map(|worktree| worktree.path.clone());
        let joined = self
            .seat_recruit(teams, team, &recruit, worktree.as_ref())
            .await;
        let member = match joined {
            Ok(member) => member,
            Err(error) => {
                // Nobody works there: leave no worktree behind.
                if let (Some(folder), Some(maker)) = (folder, teams.worktrees.clone()) {
                    let removed = blocking(move || maker.remove_if_spent(&folder)).await;
                    if !matches!(removed, Ok(Ok(()))) {
                        tracing::warn!(?removed, "an unused worktree could not be removed");
                    }
                }
                return Err(error);
            }
        };
        if team.status != TeamStatus::Active {
            teams.set_status(team.id, TeamStatus::Active).await?;
        }
        self.begin(teams, team, &member, &recruit).await?;
        let mut said = format!("@{} started: {}", member.name, member.role);
        if let Some(worktree) = &worktree {
            use std::fmt::Write as _;
            let _ = write!(
                said,
                "\nIt works in {} on branch {}, from commit {}.",
                worktree.path, worktree.branch, worktree.base
            );
            if worktree.uncommitted > 0 {
                let _ = write!(
                    said,
                    " {} uncommitted changes in your folder are not there: commit what it needs and tell it to merge that, or do without.",
                    worktree.uncommitted
                );
            }
        }
        if let Some(notice) = &recruit.notice {
            said.push('\n');
            said.push_str(notice);
        }
        said.push_str(
            "\nIts report wakes you. End your turn when nothing else is left to do; do not poll.",
        );
        Ok(answer(
            said,
            team,
            json!({"member": member.name, "threadId": member.thread_id, "branch": member.branch}),
        ))
    }

    /// Makes the recruit's chat and gives it a seat.
    async fn seat_recruit(
        &self,
        teams: &Arc<Teams>,
        team: &Team,
        recruit: &Recruit,
        worktree: Option<&crate::TeamWorktree>,
    ) -> CoreResult<TeamMember> {
        let runtime = self.live_runtime();
        let given = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
        let chat = runtime
            .create_thread_in(
                CreateThreadRequest {
                    title: Some(super::shorten_title(
                        &format!("{} · {}", recruit.name, recruit.role),
                        80,
                    )),
                    parent_id: Some(self.thread.id),
                    agent: Some(recruit.agent.id.clone()),
                    provider: given(&recruit.provider),
                    model: given(&recruit.model),
                    ultracode: Some(false),
                    ..Default::default()
                },
                worktree.map(|worktree| worktree.path.clone()),
            )
            .await?;
        let member = TeamMember {
            id: Uuid::now_v7(),
            team_id: team.id,
            name: recruit.name.clone(),
            role: recruit.role.clone(),
            thread_id: chat.id,
            agent: chat.agent.clone(),
            provider: chat.provider.clone(),
            model: chat.model.clone(),
            engine: chat.engine.clone(),
            workspace_mode: recruit.mode,
            worktree_path: worktree.map(|worktree| worktree.path.clone()),
            branch: worktree.map(|worktree| worktree.branch.clone()),
            status: TeamMemberStatus::Idle,
            created_at: Utc::now(),
        };
        if let Err(error) = teams
            .store
            .add_team_member(member.clone(), MAX_TEAM_WORKERS)
            .await
        {
            let archive = UpdateThreadRequest {
                title: None,
                archived: Some(true),
                agent: None,
                provider: None,
                model: None,
                ultracode: None,
                engine: None,
                pinned: None,
            };
            let _ = runtime.update_thread(chat.id, archive).await;
            return Err(error);
        }
        teams.announce_member(team, member.clone());
        Ok(member)
    }

    /// Posts the brief and starts the member's first turn with it.
    async fn begin(
        &self,
        teams: &Arc<Teams>,
        team: &Team,
        member: &TeamMember,
        recruit: &Recruit,
    ) -> CoreResult<()> {
        // Only the member is called: a brief may well name the others.
        teams
            .post(
                team,
                TEAM_COORDINATOR,
                &format!("@{} {}", member.name, recruit.brief),
                vec![member.name.clone()],
            )
            .await?;
        // The brief is its chat's first message; the board has nothing more.
        teams
            .store
            .read_team_board(member.id, BoardRead::All)
            .await?;
        let tasks = teams.store.team_snapshot(team.id, 0).await?.tasks;
        let runtime = self.live_runtime();
        let lead = runtime.member_stance(member.thread_id);
        let request = StartTurnRequest {
            request_id: RequestId::new(),
            text: team::brief_text(&recruit.brief, &tasks, &member.name),
            auto_approve: lead.stance.auto_approve,
            reasoning_effort: self.request.reasoning_effort.clone(),
            tools: lead.tools,
            attended: self.request.attended,
            instructions: Some(team::member_instructions(team, member)),
            surface: self.request.surface,
            ..Default::default()
        };
        teams.own_turns.insert(request.request_id, ());
        let request_id = request.request_id;
        let started = runtime
            .start_turn_with_ceilings(
                member.thread_id,
                request,
                Vec::new(),
                None,
                None,
                lead.stance.unattended,
            )
            .await;
        teams.own_turns.remove(&request_id);
        if let Err(error) = started {
            teams
                .set_member_status(team, member, TeamMemberStatus::Failed)
                .await?;
            return Err(error);
        }
        Ok(())
    }

    async fn team_post(
        &self,
        teams: &Arc<Teams>,
        seat: Seat,
        arguments: &Value,
    ) -> CoreResult<ToolOutput> {
        let body = team::message_body(required(arguments, TEAM_POST_TOOL, "body")?)?;
        let author = &seat.member;
        let snapshot = teams.store.team_snapshot(seat.team.id, 0).await?;
        let mut mentions = team_mentions(
            &body,
            snapshot.members.iter().map(|member| member.name.as_str()),
        );
        mentions.retain(|name| *name != author.name);
        teams
            .post(&seat.team, &author.name, &body, mentions.clone())
            .await?;
        // Its coordinator goes on with a team it had closed.
        if author.leads() && seat.team.status == TeamStatus::Completed && !mentions.is_empty() {
            teams.set_status(seat.team.id, TeamStatus::Active).await?;
        }
        let runtime = self.live_runtime();
        let mut outcomes: Vec<(Woken, Vec<String>)> = Vec::new();
        for name in &mentions {
            // Its report is in once the coordinator has this.
            let settles = (seat.serves() && name == TEAM_COORDINATOR).then_some(author.thread_id);
            let woken = runtime.wake(seat.team.id, name, settles).await?;
            match outcomes.iter_mut().find(|(known, _)| *known == woken) {
                Some((_, names)) => names.push(name.clone()),
                None => outcomes.push((woken, vec![name.clone()])),
            }
        }
        let mut said = vec!["Posted.".to_owned()];
        if mentions.is_empty() {
            said.push("It names no member, so it wakes nobody.".into());
        }
        said.extend(outcomes.into_iter().map(|(woken, names)| {
            let names = listed(&names);
            match woken {
                Woken::Yes | Woken::Nothing => format!("{names} got it."),
                Woken::Later => format!("{names} gets it when its turn ends."),
                Woken::Stopped => format!("{names} is stopped, and only the person can wake it."),
                Woken::Held => format!(
                    "The team is paused, so {names} gets it once the person writes to the team."
                ),
            }
        }));
        Ok(answer(
            said.join(" "),
            &seat.team,
            json!({"author": author.name, "mentions": mentions}),
        ))
    }

    async fn team_task(
        &self,
        teams: &Arc<Teams>,
        seat: Seat,
        arguments: &Value,
    ) -> CoreResult<ToolOutput> {
        let team = &seat.team;
        let own = seat.member.name.as_str();
        let owner = text(arguments, "owner").map(|owner| match owner_name(owner).as_str() {
            "me" => own.to_owned(),
            name => name.to_owned(),
        });
        let (task, verb) = match text(arguments, "id") {
            None => {
                let mut draft = task_draft(arguments)?;
                draft.owner = owner.filter(|owner| owner != "none");
                (teams.store.add_team_task(team.id, draft).await?, "Added")
            }
            Some(id) => {
                let change = team::clean_change(TeamTaskChange {
                    title: text(arguments, "title").map(str::to_owned),
                    description: text(arguments, "description").map(str::to_owned),
                    owner: owner.map(|owner| Some(owner).filter(|owner| owner != "none")),
                    status: task_status(arguments)?,
                    depends_on: ids(&arguments["depends_on"]),
                })?;
                if change == TeamTaskChange::default() {
                    return Err(CoreError::Invalid(
                        "team_task with an id needs something to change: status, owner, title, description or depends_on"
                            .into(),
                    ));
                }
                let takes = seat.serves() && change.owner == Some(Some(own.to_owned()));
                if takes {
                    let tasks = teams.store.team_snapshot(team.id, 0).await?.tasks;
                    let held = tasks.iter().find(|task| {
                        task.id == id
                            && matches!(
                                task.status,
                                TeamTaskStatus::InProgress | TeamTaskStatus::Review
                            )
                            && task.owner.as_deref().is_some_and(|owner| owner != own)
                    });
                    if let Some(owner) = held.and_then(|task| task.owner.as_deref()) {
                        return Err(CoreError::Conflict(format!(
                            "@{owner} works on {id} already. Pick another task, or ask the coordinator."
                        )));
                    }
                }
                let task = teams.store.change_team_task(team.id, id, change).await?;
                (task, "Updated")
            }
        };
        teams.announce_task(team, &task);
        Ok(answer(
            format!("{verb} {}", team::task_line(&task)),
            team,
            json!({"task": task}),
        ))
    }

    async fn team_status(&self, teams: &Arc<Teams>, seat: Seat) -> CoreResult<ToolOutput> {
        let unread = teams
            .store
            .read_team_board(seat.member.id, BoardRead::All)
            .await?;
        let snapshot = teams.snapshot(seat.team.id, 0).await?;
        let busy = snapshot
            .members
            .iter()
            .filter(|member| member.status.busy() && member.name != seat.member.name)
            .count();
        let done = snapshot
            .tasks
            .iter()
            .filter(|task| task.status == TeamTaskStatus::Done)
            .count();
        Ok(answer(
            team::status_text(&snapshot, Some(&seat.member.name), &unread),
            &snapshot.team,
            json!({"working": busy, "done": done, "tasks": snapshot.tasks.len()}),
        ))
    }

    async fn team_stop(&self, seat: Seat, arguments: &Value) -> CoreResult<ToolOutput> {
        use std::fmt::Write as _;
        if seat.serves() || self.depth > 0 {
            return Err(only_the_coordinator("stops members"));
        }
        let request = TeamStopRequest {
            member: text(arguments, "member").map(str::to_owned),
            clean_worktrees: arguments["clean_worktrees"].as_bool().unwrap_or(false),
        };
        let closes_as = match text(arguments, "outcome") {
            Some("completed") => TeamStatus::Completed,
            None | Some("stopped") => TeamStatus::Stopped,
            Some(other) => {
                return Err(CoreError::Invalid(format!(
                    "team_stop.outcome: \"{other}\" is neither completed nor stopped"
                )));
            }
        };
        let one = request.member.clone();
        let cleaned = request.clean_worktrees;
        let response = self
            .live_runtime()
            .stop_members(seat.team.id, request, closes_as, TEAM_COORDINATOR)
            .await?;
        let mut said = match &one {
            Some(name) => format!("@{} is stopped.", owner_name(name)),
            None if closes_as == TeamStatus::Completed => "The team is closed as completed.".into(),
            None => "The team is stopped.".into(),
        };
        for worktree in &response.worktrees {
            let branch = worktree.branch.as_deref().unwrap_or("no branch");
            let _ = match (worktree.removed, &worktree.reason) {
                (true, _) => write!(
                    said,
                    "\n- The worktree of @{} and its branch {branch} are removed.",
                    worktree.member
                ),
                (false, Some(reason)) => write!(
                    said,
                    "\n- The worktree of @{} stays at {} on {branch}: {reason}.",
                    worktree.member, worktree.path
                ),
                (false, None) => write!(
                    said,
                    "\n- The worktree of @{} stays at {} on {branch}.",
                    worktree.member, worktree.path
                ),
            };
        }
        if !cleaned && !response.worktrees.is_empty() {
            said.push_str(
                "\nCall team_stop with clean_worktrees to remove those whose work is merged.",
            );
        }
        let status = response.team.team.status;
        Ok(answer(
            said,
            &response.team.team,
            json!({"member": one, "status": status}),
        ))
    }
}

fn only_the_coordinator(does: &str) -> CoreError {
    CoreError::PermissionDenied(format!(
        "Only a team's coordinator {does}. Ask it with team_post and @{TEAM_COORDINATOR}."
    ))
}

/// Whether tool `name` puts another agent to work, here or in the cloud.
fn starts_agents(name: &str) -> bool {
    matches!(
        name,
        "task"
            | "task_abort"
            | "workflow"
            | "schedule"
            | "agent_switch"
            | "session_create"
            | "session_message"
            | "session_manage"
            | "session_wait"
            | "cloud_agent_manage"
            | "cloud_chat"
            | "cloud_schedule"
    ) || name == crate::DELEGATE_TOOL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_reads_what_a_model_writes() {
        let draft = task_draft(&json!({
            "title": " Split  the\nmodule ", "owner": "@Backend", "status": "review",
            "depends_on": ["t1", " "],
        }))
        .unwrap();
        assert_eq!(draft.title, "Split the module");
        assert_eq!(draft.owner.as_deref(), Some("backend"));
        assert_eq!(draft.status, TeamTaskStatus::Review);
        assert_eq!(draft.depends_on, ["t1"]);
        assert!(task_draft(&json!({"title": " "})).is_err());
        assert!(task_draft(&json!({"title": "x", "status": "finished"})).is_err());
    }

    #[test]
    fn names_read_as_a_list() {
        let names =
            |names: &[&str]| listed(&names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>());
        assert_eq!(names(&["ui"]), "@ui");
        assert_eq!(names(&["ui", "docs", "qa"]), "@ui, @docs and @qa");
    }

    #[test]
    fn a_member_starts_nobody() {
        for tool in ["task", "workflow", "session_create", crate::DELEGATE_TOOL] {
            assert!(starts_agents(tool), "{tool}");
        }
        assert!(!starts_agents("bash") && !starts_agents(TEAM_POST_TOOL));
    }
}
