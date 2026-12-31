//! Agent teams: a chat that leads a few specialist chats toward one goal.
//!
//! The leading chat is the team's `coordinator`; every other member is a chat
//! of its own under it, in the same folder or in a Git worktree. They share a
//! board of messages, where `@name` wakes a member, and a list of tasks.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{EngineRef, ThreadId};

/// Server capability for the `/v1/teams` routes, the `/swarm` command and the
/// `team.*` events. A published chat's guests do not see it: they may read a
/// team of the chat and neither write to it nor stop it.
pub const TEAMS_CAPABILITY: &str = "teams.v1";

/// The command that starts a team on a goal.
pub const SWARM_COMMAND: &str = "swarm";

/// The name of the member that leads a team.
pub const TEAM_COORDINATOR: &str = "coordinator";

/// The author of what the person writes on a board.
pub const TEAM_USER: &str = "user";

/// The events a team publishes, each scoped to the coordinator's chat.
pub const TEAM_UPDATED_EVENT: &str = "team.updated";
pub const TEAM_MEMBER_UPDATED_EVENT: &str = "team.member_updated";
pub const TEAM_MESSAGE_POSTED_EVENT: &str = "team.message_posted";
pub const TEAM_TASK_UPDATED_EVENT: &str = "team.task_updated";

/// The most characters of one board message.
pub const MAX_TEAM_MESSAGE: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(transparent)]
pub struct TeamId(pub Uuid);

impl TeamId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for TeamId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for TeamId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TeamStatus {
    /// Messages wake the members they name.
    Active,
    /// Nobody is woken until the person writes to the team: they stopped the
    /// coordinator, the server restarted, or the members had woken each other
    /// too often without a word from them.
    Paused,
    /// The goal is reached. A new message takes the team up again.
    Completed,
    /// Shut down for good.
    Stopped,
}

impl TeamStatus {
    /// Whether the team may still work: it is not shut down.
    #[must_use]
    pub const fn open(self) -> bool {
        !matches!(self, Self::Stopped)
    }
}

/// A team, led by the chat `root_thread_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: TeamId,
    pub title: String,
    pub goal: String,
    /// The coordinator's chat.
    pub root_thread_id: ThreadId,
    pub status: TeamStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TeamWorkspaceMode {
    /// The coordinator's folder, shared.
    #[default]
    Inherit,
    /// A Git worktree and branch of its own.
    Worktree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TeamMemberStatus {
    /// Between turns; a message that names it wakes it.
    Idle,
    /// A turn runs in its chat.
    Working,
    /// Its turn waits for the person: an approval, a question.
    Waiting,
    /// Between turns, with every task it owns done.
    Done,
    /// Its last turn failed.
    Failed,
    /// Stopped. Only the person's message wakes it.
    Stopped,
}

impl TeamMemberStatus {
    /// Whether a turn of the member is under way.
    #[must_use]
    pub const fn busy(self) -> bool {
        matches!(self, Self::Working | Self::Waiting)
    }
}

/// One chat of a team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamMember {
    pub id: Uuid,
    pub team_id: TeamId,
    /// What `@name` calls it: lowercase letters, digits and `-`.
    pub name: String,
    pub role: String,
    /// Its chat, which opens like any other.
    pub thread_id: ThreadId,
    pub agent: String,
    pub provider: String,
    pub model: String,
    /// The other vendor's engine its chat runs on; none for Pengby's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<Box<EngineRef>>,
    pub workspace_mode: TeamWorkspaceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub status: TeamMemberStatus,
    pub created_at: DateTime<Utc>,
}

impl TeamMember {
    #[must_use]
    pub fn leads(&self) -> bool {
        self.name == TEAM_COORDINATOR
    }
}

/// A message on a team's board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamMessage {
    pub id: Uuid,
    pub team_id: TeamId,
    /// Where it stands on the board, counting up.
    pub sequence: u64,
    /// A member's name, or `user`.
    pub author: String,
    /// Markdown.
    pub body: String,
    /// The members `body` names with `@`, each once.
    #[serde(default)]
    pub mentions: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TeamTaskStatus {
    #[default]
    Open,
    InProgress,
    Review,
    Done,
    Blocked,
}

/// An entry of a team's task list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamTask {
    /// Short and unique in its team: `t1`, `t2`, …
    pub id: String,
    pub team_id: TeamId,
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// The member that works on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub status: TeamTaskStatus,
    /// The tasks that come first, by id.
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A team as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamSnapshot {
    pub team: Team,
    /// The coordinator first, then in the order they joined.
    pub members: Vec<TeamMember>,
    pub tasks: Vec<TeamTask>,
    /// The latest messages, oldest first.
    pub messages: Vec<TeamMessage>,
    /// Whether the board holds earlier messages than these.
    #[serde(default)]
    pub earlier_messages: bool,
}

/// How a team stands, in numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TeamCounts {
    pub working: usize,
    /// Members whose turn waits for the person.
    pub waiting: usize,
    pub done: usize,
    pub tasks: usize,
}

impl TeamSnapshot {
    /// What the first `team.updated` of a new team says about it; the events
    /// after it tell the rest (see [`Self::apply`]).
    #[must_use]
    pub const fn starting(team: Team) -> Self {
        Self {
            team,
            members: Vec::new(),
            tasks: Vec::new(),
            messages: Vec::new(),
            earlier_messages: false,
        }
    }

    /// Takes in the `team.*` event `event`; `false` when it is about another
    /// team, or no such event.
    pub fn apply(&mut self, event: &str, payload: &serde_json::Value) -> bool {
        fn read<T: serde::de::DeserializeOwned>(payload: &serde_json::Value) -> Option<T> {
            serde_json::from_value(payload.clone()).ok()
        }
        fn put<T>(all: &mut Vec<T>, new: T, same: impl Fn(&T, &T) -> bool) {
            match all.iter_mut().find(|known| same(known, &new)) {
                Some(known) => *known = new,
                None => all.push(new),
            }
        }
        let id = self.team.id;
        match event {
            TEAM_UPDATED_EVENT => read::<TeamUpdated>(payload)
                .filter(|said| said.team.id == id)
                .map(|said| self.team = said.team),
            TEAM_MEMBER_UPDATED_EVENT => read::<TeamMemberUpdated>(payload)
                .filter(|said| said.member.team_id == id)
                .map(|said| put(&mut self.members, said.member, |a, b| a.id == b.id)),
            TEAM_TASK_UPDATED_EVENT => read::<TeamTaskUpdated>(payload)
                .filter(|said| said.task.team_id == id)
                .map(|said| put(&mut self.tasks, said.task, |a, b| a.id == b.id)),
            TEAM_MESSAGE_POSTED_EVENT => read::<TeamMessagePosted>(payload)
                .filter(|said| said.message.team_id == id)
                .map(|said| {
                    put(&mut self.messages, said.message, |a, b| a.id == b.id);
                    self.messages.sort_by_key(|message| message.sequence);
                }),
            _ => None,
        }
        .is_some()
    }

    #[must_use]
    pub fn counts(&self) -> TeamCounts {
        let members = |status| {
            self.members
                .iter()
                .filter(|member| member.status == status)
                .count()
        };
        TeamCounts {
            working: members(TeamMemberStatus::Working),
            waiting: members(TeamMemberStatus::Waiting),
            done: self
                .tasks
                .iter()
                .filter(|task| task.status == TeamTaskStatus::Done)
                .count(),
            tasks: self.tasks.len(),
        }
    }
}

/// What the person writes on a team's board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamPostRequest {
    /// Markdown. `@name` wakes that member; a message that names nobody goes
    /// to the coordinator.
    pub body: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct TeamStopRequest {
    /// The member to stop; the whole team when left out.
    pub member: Option<String>,
    /// Also remove the stopped members' worktrees that hold nothing to lose:
    /// no uncommitted file, and no commit only their branch has.
    pub clean_worktrees: bool,
}

/// What became of a stopped member's worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamWorktreeOutcome {
    pub member: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub removed: bool,
    /// Why it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamStopResponse {
    pub team: TeamSnapshot,
    #[serde(default)]
    pub worktrees: Vec<TeamWorktreeOutcome>,
}

/// Payload of `team.updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamUpdated {
    pub team: Team,
}

/// Payload of `team.member_updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamMemberUpdated {
    pub member: TeamMember,
}

/// Payload of `team.message_posted`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamMessagePosted {
    pub message: TeamMessage,
}

/// Payload of `team.task_updated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamTaskUpdated {
    pub task: TeamTask,
}

/// The members of `names` that `body` calls with `@name`, in the order of
/// their first call. `@` inside a word (`me@backend`), and a name that goes
/// on (`@backend-two` for `backend`), call nobody; code spans and fences are
/// read as text too, so a member can quote a call without making it.
#[must_use]
pub fn team_mentions<'a>(body: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let names: Vec<&str> = names.into_iter().collect();
    let mut found: Vec<String> = Vec::new();
    for line in prose_lines(body) {
        let mut before = None;
        let mut rest = line.as_str();
        while let Some(at) = rest.find('@') {
            let previous = rest[..at].chars().next_back().or(before);
            let after = &rest[at + 1..];
            let name: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            let tail = after[name.len()..].chars().next();
            let called = name.trim_end_matches('-').to_ascii_lowercase();
            let apart = |c: char| c.is_alphanumeric() || matches!(c, '_' | '@' | '/' | '.');
            if !previous.is_some_and(apart)
                && !tail.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '/'))
                && names.contains(&called.as_str())
                && !found.contains(&called)
            {
                found.push(called);
            }
            before = name.chars().next_back().or(Some('@'));
            rest = &after[name.len()..];
        }
    }
    found
}

/// `body` line by line without its fenced blocks and inline code.
fn prose_lines(body: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut fence: Option<&str> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        let marker = ["```", "~~~"]
            .into_iter()
            .find(|marker| trimmed.starts_with(marker));
        match (fence, marker) {
            (Some(open), Some(marker)) if open == marker => fence = None,
            (None, Some(marker)) => fence = Some(marker),
            (Some(_), _) => {}
            (None, None) => {
                // Every other piece between backticks is code, unless the
                // last backtick has no partner.
                let pieces: Vec<&str> = line.split('`').collect();
                let paired = pieces.len() % 2 == 1;
                let mut prose = String::new();
                for (index, piece) in pieces.iter().enumerate() {
                    if index % 2 == 0 || (!paired && index + 1 == pieces.len()) {
                        prose.push_str(piece);
                    } else {
                        prose.push(' ');
                    }
                }
                lines.push(prose);
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 4] = ["coordinator", "backend", "ui", "qa-2"];

    fn called(body: &str) -> Vec<String> {
        team_mentions(body, NAMES)
    }

    #[test]
    fn a_mention_is_a_name_of_the_team_on_its_own() {
        assert_eq!(called("@backend please, then @ui."), ["backend", "ui"]);
        assert_eq!(called("Over to you, @Coordinator!"), ["coordinator"]);
        assert_eq!(called("(@ui) **@backend**: go"), ["ui", "backend"]);
        assert_eq!(called("@ui @ui @ui"), ["ui"], "each once");
        assert_eq!(called("@qa-2 - look"), ["qa-2"]);
        assert_eq!(called("ping @ui-"), ["ui"]);
        assert_eq!(called("@ui's branch"), ["ui"]);
        for nobody in [
            "me@backend.dev",
            "@backends",
            "@backend-two",
            "@backend_two",
            "@ui/kit",
            "npm i @scope/ui",
            "@@ui",
            "@nobody",
            "@",
            "ui",
            "",
        ] {
            assert_eq!(called(nobody), [""; 0], "{nobody}");
        }
    }

    #[test]
    fn code_calls_nobody() {
        assert_eq!(called("Write `@backend` to call it"), [""; 0]);
        assert_eq!(called("```\n@backend\n```\n@ui done"), ["ui"]);
        assert_eq!(called("~~~\n@ui\n```\n@ui\n~~~"), [""; 0]);
        assert_eq!(called("a ` stray tick @ui"), ["ui"]);
        assert_eq!(called("`a` @ui `b`"), ["ui"]);
    }

    #[test]
    fn a_team_reads_as_clients_expect_it() {
        let team = Team {
            id: TeamId::new(),
            title: "Auth".into(),
            goal: "Refactor auth".into(),
            root_thread_id: ThreadId::new(),
            status: TeamStatus::Active,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let value = serde_json::to_value(&team).unwrap();
        assert_eq!(value["status"], "active");
        assert!(value["rootThreadId"].is_string() && value["createdAt"].is_string());
        assert_eq!(serde_json::from_value::<Team>(value).unwrap(), team);
        assert_eq!(
            serde_json::to_value(TeamTaskStatus::InProgress).unwrap(),
            "in_progress"
        );
        let stop: TeamStopRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(stop, TeamStopRequest::default());
    }

    #[test]
    fn a_snapshot_follows_its_teams_events_and_no_others() {
        let now = Utc::now();
        let team = |id| Team {
            id,
            title: "Auth".into(),
            goal: "Refactor".into(),
            root_thread_id: ThreadId::new(),
            status: TeamStatus::Active,
            created_at: now,
            updated_at: now,
        };
        let id = TeamId::new();
        let mut known = TeamSnapshot::starting(team(id));
        let task = |team_id, status| TeamTask {
            id: "t1".into(),
            team_id,
            title: "Split".into(),
            description: String::new(),
            owner: None,
            status,
            depends_on: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        let said = |task| serde_json::json!({ "task": task });
        for status in [TeamTaskStatus::Open, TeamTaskStatus::Done] {
            assert!(known.apply(TEAM_TASK_UPDATED_EVENT, &said(task(id, status))));
        }
        assert!(!known.apply(
            TEAM_TASK_UPDATED_EVENT,
            &said(task(TeamId::new(), TeamTaskStatus::Open))
        ));
        let counts = known.counts();
        assert_eq!((counts.done, counts.tasks), (1, 1));

        // The board keeps its order, and a message heard twice is one.
        for sequence in [2, 1, 2] {
            let message = TeamMessage {
                id: Uuid::from_u128(sequence.into()),
                team_id: id,
                sequence,
                author: TEAM_USER.into(),
                body: "Go".into(),
                mentions: Vec::new(),
                created_at: now,
            };
            assert!(known.apply(
                TEAM_MESSAGE_POSTED_EVENT,
                &serde_json::json!({ "message": message })
            ));
        }
        let order: Vec<_> = known.messages.iter().map(|said| said.sequence).collect();
        assert_eq!(order, [1, 2]);
        assert!(!known.apply("turn.started", &serde_json::json!({})));
    }
}
