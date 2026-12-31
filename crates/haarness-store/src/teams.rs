//! SQLite storage of agent teams: the team, its members, its board and its
//! tasks.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::Utc;
use haarness_core::{
    BoardRead, CoreError, CoreResult, MAX_TEAM_TASKS, TeamRepository, TeamTaskChange,
    TeamTaskDraft, check_dependencies,
};
use haarness_protocol::{
    TEAM_COORDINATOR, TEAM_USER, Team, TeamId, TeamMember, TeamMemberStatus, TeamMessage,
    TeamSnapshot, TeamStatus, TeamTask, TeamTaskStatus, ThreadId,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::{SqliteStore, parse_time, storage, time};

const TEAM: &str = "id,title,goal,root_thread_id,status,created_at,updated_at";
const MEMBER: &str = "id,team_id,name,role,thread_id,agent,provider,model,engine_json,workspace_mode,worktree_path,branch,status,created_at";
const MESSAGE: &str = "id,team_id,sequence,author,body,mentions_json,created_at";
const TASK: &str =
    "id,team_id,title,description,owner,status,depends_on_json,created_at,updated_at";

/// The tables are checked for rather than numbered, like the runtime
/// settings: an older server opening this database again ignores them, and
/// no numbered step depends on them.
pub(super) fn migrate(connection: &Connection) -> CoreResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS swarms(
               id TEXT PRIMARY KEY,
               title TEXT NOT NULL,
               goal TEXT NOT NULL,
               root_thread_id TEXT NOT NULL,
               status TEXT NOT NULL,
               wakes INTEGER NOT NULL DEFAULT 0,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_swarms_root ON swarms(root_thread_id, created_at DESC);
             CREATE TABLE IF NOT EXISTS swarm_members(
               id TEXT PRIMARY KEY,
               team_id TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
               name TEXT NOT NULL,
               role TEXT NOT NULL,
               thread_id TEXT NOT NULL,
               agent TEXT NOT NULL,
               provider TEXT NOT NULL,
               model TEXT NOT NULL,
               engine_json TEXT,
               workspace_mode TEXT NOT NULL,
               worktree_path TEXT,
               branch TEXT,
               status TEXT NOT NULL,
               read_sequence INTEGER NOT NULL DEFAULT 0,
               created_at TEXT NOT NULL,
               UNIQUE(team_id, name)
             );
             CREATE INDEX IF NOT EXISTS idx_swarm_members_thread ON swarm_members(thread_id);
             CREATE TABLE IF NOT EXISTS swarm_messages(
               sequence INTEGER PRIMARY KEY AUTOINCREMENT,
               id TEXT NOT NULL UNIQUE,
               team_id TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
               author TEXT NOT NULL,
               body TEXT NOT NULL,
               mentions_json TEXT NOT NULL,
               created_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_swarm_messages_team ON swarm_messages(team_id, sequence);
             CREATE TABLE IF NOT EXISTS swarm_tasks(
               team_id TEXT NOT NULL REFERENCES swarms(id) ON DELETE CASCADE,
               number INTEGER NOT NULL,
               id TEXT NOT NULL,
               title TEXT NOT NULL,
               description TEXT NOT NULL,
               owner TEXT,
               status TEXT NOT NULL,
               depends_on_json TEXT NOT NULL,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL,
               PRIMARY KEY(team_id, number)
             );",
        )
        .map_err(storage)
}

/// A status as it is stored: its name on the wire.
fn word<T: Serialize>(value: T) -> CoreResult<String> {
    match serde_json::to_value(value).map_err(storage)? {
        serde_json::Value::String(word) => Ok(word),
        other => Err(storage(format!("{other} is not a word"))),
    }
}

fn from_word<T: DeserializeOwned>(word: String) -> CoreResult<T> {
    serde_json::from_value(serde_json::Value::String(word)).map_err(storage)
}

fn json<T: Serialize>(value: &T) -> CoreResult<String> {
    serde_json::to_string(value).map_err(storage)
}

fn id(text: &str) -> CoreResult<Uuid> {
    text.parse().map_err(storage)
}

fn count(value: i64) -> CoreResult<u64> {
    u64::try_from(value).map_err(storage)
}

fn missing(id: TeamId) -> CoreError {
    CoreError::NotFound(format!("team {id}"))
}

/// Reads one row with `read`, whose own error may be the store's or SQLite's.
type Decoded<T> = rusqlite::Result<CoreResult<T>>;

fn team(row: &Row<'_>) -> Decoded<Team> {
    let (team, title, goal, root, status, created, updated) = (
        row.get::<_, String>(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get::<_, String>(3)?,
        row.get(4)?,
        row.get::<_, String>(5)?,
        row.get::<_, String>(6)?,
    );
    Ok((|| {
        Ok(Team {
            id: TeamId(id(&team)?),
            title,
            goal,
            root_thread_id: ThreadId(id(&root)?),
            status: from_word(status)?,
            created_at: parse_time(&created)?,
            updated_at: parse_time(&updated)?,
        })
    })())
}

fn member(row: &Row<'_>) -> Decoded<TeamMember> {
    let text = |index: usize| row.get::<_, String>(index);
    let (member, team, thread, engine, mode, status, created) = (
        text(0)?,
        text(1)?,
        text(4)?,
        row.get::<_, Option<String>>(8)?,
        text(9)?,
        text(12)?,
        text(13)?,
    );
    let (name, role, agent, provider, model) = (text(2)?, text(3)?, text(5)?, text(6)?, text(7)?);
    let (worktree_path, branch) = (row.get(10)?, row.get(11)?);
    Ok((|| {
        Ok(TeamMember {
            id: id(&member)?,
            team_id: TeamId(id(&team)?),
            name,
            role,
            thread_id: ThreadId(id(&thread)?),
            agent,
            provider,
            model,
            engine: engine
                .map(|engine| serde_json::from_str(&engine))
                .transpose()
                .map_err(storage)?,
            workspace_mode: from_word(mode)?,
            worktree_path,
            branch,
            status: from_word(status)?,
            created_at: parse_time(&created)?,
        })
    })())
}

fn message(row: &Row<'_>) -> Decoded<TeamMessage> {
    let (message, team, sequence, author, body, mentions, created) = (
        row.get::<_, String>(0)?,
        row.get::<_, String>(1)?,
        row.get::<_, i64>(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get::<_, String>(5)?,
        row.get::<_, String>(6)?,
    );
    Ok((|| {
        Ok(TeamMessage {
            id: id(&message)?,
            team_id: TeamId(id(&team)?),
            sequence: count(sequence)?,
            author,
            body,
            mentions: serde_json::from_str(&mentions).map_err(storage)?,
            created_at: parse_time(&created)?,
        })
    })())
}

fn task(row: &Row<'_>) -> Decoded<TeamTask> {
    let (task, team, title, description, owner, status, depends_on, created, updated) = (
        row.get(0)?,
        row.get::<_, String>(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get::<_, String>(6)?,
        row.get::<_, String>(7)?,
        row.get::<_, String>(8)?,
    );
    Ok((|| {
        Ok(TeamTask {
            id: task,
            team_id: TeamId(id(&team)?),
            title,
            description,
            owner,
            status: from_word(status)?,
            depends_on: serde_json::from_str(&depends_on).map_err(storage)?,
            created_at: parse_time(&created)?,
            updated_at: parse_time(&updated)?,
        })
    })())
}

fn rows<T>(
    connection: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
    read: fn(&Row<'_>) -> Decoded<T>,
) -> CoreResult<Vec<T>> {
    connection
        .prepare_cached(sql)
        .map_err(storage)?
        .query_map(values, read)
        .map_err(storage)?
        .map(|row| row.map_err(storage)?)
        .collect()
}

fn one<T>(
    connection: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
    read: fn(&Row<'_>) -> Decoded<T>,
) -> CoreResult<Option<T>> {
    connection
        .query_row(sql, values, read)
        .optional()
        .map_err(storage)?
        .transpose()
}

fn load_team(connection: &Connection, team_id: TeamId) -> CoreResult<Team> {
    one(
        connection,
        &format!("SELECT {TEAM} FROM swarms WHERE id=?1"),
        [team_id.to_string()],
        team,
    )?
    .ok_or_else(|| missing(team_id))
}

fn load_member(connection: &Connection, member_id: Uuid) -> CoreResult<TeamMember> {
    one(
        connection,
        &format!("SELECT {MEMBER} FROM swarm_members WHERE id=?1"),
        [member_id.to_string()],
        member,
    )?
    .ok_or_else(|| CoreError::NotFound(format!("team member {member_id}")))
}

fn load_tasks(connection: &Connection, team_id: TeamId) -> CoreResult<Vec<TeamTask>> {
    rows(
        connection,
        &format!("SELECT {TASK} FROM swarm_tasks WHERE team_id=?1 ORDER BY number"),
        [team_id.to_string()],
        task,
    )
}

fn insert_member(connection: &Connection, member: &TeamMember) -> CoreResult<()> {
    connection
        .execute(
            "INSERT INTO swarm_members(id,team_id,name,role,thread_id,agent,provider,model,engine_json,workspace_mode,worktree_path,branch,status,read_sequence,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,
               COALESCE((SELECT MAX(sequence) FROM swarm_messages WHERE team_id=?2),0),?14)",
            params![
                member.id.to_string(),
                member.team_id.to_string(),
                member.name,
                member.role,
                member.thread_id.to_string(),
                member.agent,
                member.provider,
                member.model,
                member.engine.as_ref().map(json).transpose()?,
                word(member.workspace_mode)?,
                member.worktree_path,
                member.branch,
                word(member.status)?,
                time(member.created_at),
            ],
        )
        .map(|_| ())
        .map_err(storage)
}

/// Refuses an owner that is no member of the team, and dependencies the list
/// cannot have.
fn check_task(
    connection: &Connection,
    team_id: TeamId,
    task_id: &str,
    owner: Option<&str>,
    depends_on: &[String],
    tasks: &[TeamTask],
) -> CoreResult<()> {
    if let Some(owner) = owner {
        let known: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM swarm_members WHERE team_id=?1 AND name=?2)",
                params![team_id.to_string(), owner],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if !known {
            return Err(CoreError::Invalid(format!(
                "owner names {owner}, who is not a member of this team."
            )));
        }
    }
    let others: HashMap<_, _> = tasks
        .iter()
        .filter(|task| task.id != task_id)
        .map(|task| (task.id.clone(), task.depends_on.clone()))
        .collect();
    check_dependencies(task_id, depends_on, &others)
}

/// Adds `draft` after the team's other tasks.
fn insert_task(
    connection: &Connection,
    team_id: TeamId,
    draft: TeamTaskDraft,
    check_owner: bool,
) -> CoreResult<TeamTask> {
    let tasks = load_tasks(connection, team_id)?;
    if tasks.len() >= MAX_TEAM_TASKS {
        return Err(CoreError::Conflict(format!(
            "The team's list already holds {MAX_TEAM_TASKS} tasks."
        )));
    }
    let number: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(number),0)+1 FROM swarm_tasks WHERE team_id=?1",
            [team_id.to_string()],
            |row| row.get(0),
        )
        .map_err(storage)?;
    let task_id = format!("t{number}");
    let owner = draft.owner.as_deref().filter(|_| check_owner);
    check_task(
        connection,
        team_id,
        &task_id,
        owner,
        &draft.depends_on,
        &tasks,
    )?;
    let now = Utc::now();
    let added = TeamTask {
        id: task_id,
        team_id,
        title: draft.title,
        description: draft.description,
        owner: draft.owner,
        status: draft.status,
        depends_on: draft.depends_on,
        created_at: now,
        updated_at: now,
    };
    connection
        .execute(
            "INSERT INTO swarm_tasks(team_id,number,id,title,description,owner,status,depends_on_json,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)",
            params![
                team_id.to_string(),
                number,
                added.id,
                added.title,
                added.description,
                added.owner,
                word(added.status)?,
                json(&added.depends_on)?,
                time(now),
            ],
        )
        .map_err(storage)?;
    Ok(added)
}

impl SqliteStore {
    /// `work` in one transaction that takes the write lock at once.
    fn in_team_transaction<T>(
        &self,
        work: impl FnOnce(&Transaction<'_>) -> CoreResult<T>,
    ) -> CoreResult<T> {
        let mut connection = self.connection.lock();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let done = work(&transaction)?;
        transaction.commit().map_err(storage)?;
        Ok(done)
    }
}

#[async_trait]
impl TeamRepository for SqliteStore {
    async fn create_team(
        &self,
        team: Team,
        coordinator: TeamMember,
        tasks: Vec<TeamTaskDraft>,
    ) -> CoreResult<()> {
        self.in_team_transaction(|tx| {
            let leading: Option<String> = tx
                .query_row(
                    "SELECT title FROM swarms WHERE root_thread_id=?1 AND status IN ('active','paused')",
                    [team.root_thread_id.to_string()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            if let Some(title) = leading {
                return Err(CoreError::Conflict(format!(
                    "This chat already leads the team \"{title}\". Go on with it, or close it with team_stop first."
                )));
            }
            tx.execute(
                "INSERT INTO swarms(id,title,goal,root_thread_id,status,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    team.id.to_string(),
                    team.title,
                    team.goal,
                    team.root_thread_id.to_string(),
                    word(team.status)?,
                    time(team.created_at),
                    time(team.updated_at),
                ],
            )
            .map_err(storage)?;
            insert_member(tx, &coordinator)?;
            // Owners named here join later, by the names the plan gives them.
            for task in tasks {
                insert_task(tx, team.id, task, false)?;
            }
            Ok(())
        })
    }

    async fn list_teams(&self, limit: usize) -> CoreResult<Vec<Team>> {
        rows(
            &self.connection.lock(),
            &format!("SELECT {TEAM} FROM swarms ORDER BY created_at DESC, id DESC LIMIT ?1"),
            [i64::try_from(limit).map_err(storage)?],
            team,
        )
    }

    async fn team_snapshot(&self, id: TeamId, messages: usize) -> CoreResult<TeamSnapshot> {
        let connection = self.connection.lock();
        let team = load_team(&connection, id)?;
        let mut members = rows(
            &connection,
            &format!(
                "SELECT {MEMBER} FROM swarm_members WHERE team_id=?1 ORDER BY created_at, rowid"
            ),
            [id.to_string()],
            member,
        )?;
        members.sort_by_key(|member| !member.leads());
        // One more than asked for tells whether there are earlier ones.
        let mut messages_found = rows(
            &connection,
            &format!(
                "SELECT {MESSAGE} FROM swarm_messages WHERE team_id=?1 ORDER BY sequence DESC LIMIT ?2"
            ),
            params![
                id.to_string(),
                i64::try_from(messages + 1).map_err(storage)?
            ],
            message,
        )?;
        let earlier_messages = messages_found.len() > messages;
        messages_found.truncate(messages);
        messages_found.reverse();
        Ok(TeamSnapshot {
            tasks: load_tasks(&connection, id)?,
            team,
            members,
            messages: messages_found,
            earlier_messages,
        })
    }

    async fn team_seat(&self, thread: ThreadId) -> CoreResult<Option<(Team, TeamMember)>> {
        let connection = self.connection.lock();
        let columns = MEMBER
            .split(',')
            .map(|column| format!("m.{column}"))
            .collect::<Vec<_>>()
            .join(",");
        let Some(seat) = one(
            &connection,
            &format!(
                "SELECT {columns} FROM swarm_members m JOIN swarms t ON t.id=m.team_id
                 WHERE m.thread_id=?1 ORDER BY t.created_at DESC, t.id DESC LIMIT 1"
            ),
            [thread.to_string()],
            member,
        )?
        else {
            return Ok(None);
        };
        Ok(Some((load_team(&connection, seat.team_id)?, seat)))
    }

    async fn set_team_status(&self, id: TeamId, status: TeamStatus) -> CoreResult<Option<Team>> {
        self.in_team_transaction(|tx| {
            let changed = tx
                .execute(
                    "UPDATE swarms SET status=?2,updated_at=?3 WHERE id=?1 AND status<>?2",
                    params![id.to_string(), word(status)?, time(Utc::now())],
                )
                .map_err(storage)?;
            let team = load_team(tx, id)?;
            Ok((changed > 0).then_some(team))
        })
    }

    async fn reset_team_wakes(&self, id: TeamId) -> CoreResult<()> {
        self.connection
            .lock()
            .execute("UPDATE swarms SET wakes=0 WHERE id=?1", [id.to_string()])
            .map(|_| ())
            .map_err(storage)
    }

    async fn count_team_wake(&self, id: TeamId, limit: u32) -> CoreResult<bool> {
        self.connection
            .lock()
            .execute(
                "UPDATE swarms SET wakes=wakes+1 WHERE id=?1 AND wakes<?2",
                params![id.to_string(), limit],
            )
            .map(|counted| counted > 0)
            .map_err(storage)
    }

    async fn add_team_member(&self, member: TeamMember, limit: usize) -> CoreResult<()> {
        self.in_team_transaction(|tx| {
            let (named, others): (bool, i64) = tx
                .query_row(
                    "SELECT COALESCE(SUM(name=?2),0)>0, COALESCE(SUM(name<>?3),0) FROM swarm_members WHERE team_id=?1",
                    params![member.team_id.to_string(), member.name, TEAM_COORDINATOR],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(storage)?;
            if named {
                return Err(CoreError::Conflict(format!(
                    "The team already has a member named {0}. Wake it with @{0}, or pick another name.",
                    member.name
                )));
            }
            if count(others)? >= limit as u64 {
                return Err(CoreError::Conflict(format!(
                    "The team already has {limit} members, the most one can have. Give the work to one of them."
                )));
            }
            insert_member(tx, &member)
        })
    }

    async fn set_team_member_status(
        &self,
        id: Uuid,
        status: TeamMemberStatus,
    ) -> CoreResult<Option<TeamMember>> {
        self.in_team_transaction(|tx| {
            let changed = tx
                .execute(
                    "UPDATE swarm_members SET status=?2 WHERE id=?1 AND status<>?2",
                    params![id.to_string(), word(status)?],
                )
                .map_err(storage)?;
            let member = load_member(tx, id)?;
            Ok((changed > 0).then_some(member))
        })
    }

    async fn forget_team_worktree(&self, id: Uuid) -> CoreResult<TeamMember> {
        self.in_team_transaction(|tx| {
            tx.execute(
                "UPDATE swarm_members SET worktree_path=NULL,branch=NULL WHERE id=?1",
                [id.to_string()],
            )
            .map_err(storage)?;
            load_member(tx, id)
        })
    }

    async fn post_team_message(
        &self,
        team: TeamId,
        author: &str,
        body: &str,
        mentions: Vec<String>,
    ) -> CoreResult<TeamMessage> {
        self.in_team_transaction(|tx| {
            load_team(tx, team)?;
            let posted = Uuid::now_v7();
            tx.execute(
                "INSERT INTO swarm_messages(id,team_id,author,body,mentions_json,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    posted.to_string(),
                    team.to_string(),
                    author,
                    body,
                    json(&mentions)?,
                    time(Utc::now()),
                ],
            )
            .map_err(storage)?;
            one(
                tx,
                &format!("SELECT {MESSAGE} FROM swarm_messages WHERE id=?1"),
                [posted.to_string()],
                message,
            )?
            .ok_or_else(|| storage("a posted message is not on the board"))
        })
    }

    async fn read_team_board(&self, member: Uuid, read: BoardRead) -> CoreResult<Vec<TeamMessage>> {
        self.in_team_transaction(|tx| {
            let reader = load_member(tx, member)?;
            let unread = rows(
                tx,
                &format!(
                    "SELECT {MESSAGE} FROM swarm_messages
                     WHERE team_id=?1 AND author<>?2
                       AND sequence>(SELECT read_sequence FROM swarm_members WHERE id=?3)
                     ORDER BY sequence"
                ),
                params![reader.team_id.to_string(), reader.name, member.to_string()],
                message,
            )?;
            let named = |by_person: bool| {
                unread.iter().any(|message| {
                    message.mentions.contains(&reader.name)
                        && (!by_person || message.author == TEAM_USER)
                })
            };
            let wanted = match read {
                BoardRead::All => true,
                BoardRead::Named => named(false),
                BoardRead::NamedByPerson => named(true),
            };
            let Some(last) = unread.last().filter(|_| wanted) else {
                return Ok(Vec::new());
            };
            tx.execute(
                "UPDATE swarm_members SET read_sequence=?2 WHERE id=?1",
                params![
                    member.to_string(),
                    i64::try_from(last.sequence).map_err(storage)?
                ],
            )
            .map_err(storage)?;
            Ok(unread)
        })
    }

    async fn unread_team_board(&self, member: Uuid, sequence: u64) -> CoreResult<()> {
        self.connection
            .lock()
            .execute(
                "UPDATE swarm_members SET read_sequence=MIN(read_sequence,?2) WHERE id=?1",
                params![
                    member.to_string(),
                    i64::try_from(sequence.saturating_sub(1)).map_err(storage)?
                ],
            )
            .map(|_| ())
            .map_err(storage)
    }

    async fn add_team_task(&self, team: TeamId, task: TeamTaskDraft) -> CoreResult<TeamTask> {
        self.in_team_transaction(|tx| {
            load_team(tx, team)?;
            insert_task(tx, team, task, true)
        })
    }

    async fn change_team_task(
        &self,
        team: TeamId,
        id: &str,
        change: TeamTaskChange,
    ) -> CoreResult<TeamTask> {
        self.in_team_transaction(|tx| {
            let tasks = load_tasks(tx, team)?;
            let mut task = tasks
                .iter()
                .find(|task| task.id == id)
                .cloned()
                .ok_or_else(|| CoreError::NotFound(format!("task {id} of this team")))?;
            let owner = change.owner.as_ref().and_then(Option::as_deref);
            let depends_on = change.depends_on.as_deref().unwrap_or(&task.depends_on);
            check_task(tx, team, id, owner, depends_on, &tasks)?;
            if change.status == Some(TeamTaskStatus::Done)
                && let Some(first) = depends_on.iter().find(|first| {
                    tasks
                        .iter()
                        .any(|task| task.id == **first && task.status != TeamTaskStatus::Done)
                })
            {
                return Err(CoreError::Conflict(format!(
                    "Task {id} cannot be done before {first}, which it depends on."
                )));
            }
            if let Some(title) = change.title {
                task.title = title;
            }
            if let Some(description) = change.description {
                task.description = description;
            }
            if let Some(owner) = change.owner {
                task.owner = owner;
            }
            if let Some(status) = change.status {
                task.status = status;
            }
            if let Some(depends_on) = change.depends_on {
                task.depends_on = depends_on;
            }
            task.updated_at = Utc::now();
            tx.execute(
                "UPDATE swarm_tasks SET title=?3,description=?4,owner=?5,status=?6,depends_on_json=?7,updated_at=?8
                 WHERE team_id=?1 AND id=?2",
                params![
                    team.to_string(),
                    id,
                    task.title,
                    task.description,
                    task.owner,
                    word(task.status)?,
                    json(&task.depends_on)?,
                    time(task.updated_at),
                ],
            )
            .map_err(storage)?;
            Ok(task)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_protocol::TeamWorkspaceMode;

    fn team_of(root: ThreadId) -> Team {
        Team {
            id: TeamId::new(),
            title: "Auth".into(),
            goal: "Refactor auth".into(),
            root_thread_id: root,
            status: TeamStatus::Active,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn seat(team: &Team, name: &str, thread: ThreadId) -> TeamMember {
        TeamMember {
            id: Uuid::now_v7(),
            team_id: team.id,
            name: name.into(),
            role: "Does its part".into(),
            thread_id: thread,
            agent: "build".into(),
            provider: "echo".into(),
            model: "echo-1".into(),
            engine: None,
            workspace_mode: TeamWorkspaceMode::Inherit,
            worktree_path: None,
            branch: None,
            status: TeamMemberStatus::Idle,
            created_at: Utc::now(),
        }
    }

    fn draft(title: &str, depends_on: &[&str]) -> TeamTaskDraft {
        TeamTaskDraft {
            title: title.into(),
            depends_on: depends_on.iter().map(|id| (*id).to_owned()).collect(),
            ..Default::default()
        }
    }

    async fn stored(store: &SqliteStore) -> (Team, TeamMember, TeamMember) {
        let team = team_of(ThreadId::new());
        let lead = seat(&team, TEAM_COORDINATOR, team.root_thread_id);
        let worker = seat(&team, "backend", ThreadId::new());
        store
            .create_team(
                team.clone(),
                lead.clone(),
                vec![draft("One", &[]), draft("Two", &["t1"])],
            )
            .await
            .unwrap();
        store.add_team_member(worker.clone(), 8).await.unwrap();
        (team, lead, worker)
    }

    fn bodies(messages: &[TeamMessage]) -> Vec<&str> {
        messages
            .iter()
            .map(|message| message.body.as_str())
            .collect()
    }

    #[tokio::test]
    async fn a_team_is_there_again_after_the_database_reopens() {
        let folder = std::env::temp_dir().join(format!("haarness-teams-{}", Uuid::now_v7()));
        let path = folder.join("sessions.db");
        let team = {
            let store = SqliteStore::open(&path).unwrap();
            let (team, ..) = stored(&store).await;
            store
                .post_team_message(team.id, TEAM_USER, "@backend go", vec!["backend".into()])
                .await
                .unwrap();
            team
        };
        // Opened twice: making the tables again changes nothing.
        drop(SqliteStore::open(&path).unwrap());
        let store = SqliteStore::open(&path).unwrap();
        let snapshot = store.team_snapshot(team.id, 10).await.unwrap();
        assert_eq!(snapshot.team.title, "Auth");
        assert_eq!(snapshot.members.len(), 2);
        assert!(snapshot.members[0].leads());
        assert_eq!(snapshot.tasks[1].depends_on, ["t1"]);
        assert_eq!(bodies(&snapshot.messages), ["@backend go"]);
        assert_eq!(store.list_teams(10).await.unwrap().len(), 1);
        let (found, member) = store
            .team_seat(snapshot.members[1].thread_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((found.id, member.name.as_str()), (team.id, "backend"));
        assert!(store.team_seat(ThreadId::new()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_chat_leads_one_team_at_a_time() {
        let store = SqliteStore::in_memory().unwrap();
        let (team, ..) = stored(&store).await;
        let next = team_of(team.root_thread_id);
        let lead = seat(&next, TEAM_COORDINATOR, next.root_thread_id);
        assert!(matches!(
            store.create_team(next.clone(), lead.clone(), vec![]).await,
            Err(CoreError::Conflict(_))
        ));
        store
            .set_team_status(team.id, TeamStatus::Completed)
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .set_team_status(team.id, TeamStatus::Completed)
                .await
                .unwrap()
                .is_none(),
            "nothing changed"
        );
        store.create_team(next.clone(), lead, vec![]).await.unwrap();
        let (newest, _) = store.team_seat(team.root_thread_id).await.unwrap().unwrap();
        assert_eq!(newest.id, next.id);
    }

    #[tokio::test]
    async fn names_are_unique_and_teams_are_small() {
        let store = SqliteStore::in_memory().unwrap();
        let (team, ..) = stored(&store).await;
        let again = store.add_team_member(seat(&team, "backend", ThreadId::new()), 8);
        assert!(matches!(again.await, Err(CoreError::Conflict(_))));
        let full = store.add_team_member(seat(&team, "ui", ThreadId::new()), 1);
        assert!(matches!(full.await, Err(CoreError::Conflict(_))));
        store
            .add_team_member(seat(&team, "ui", ThreadId::new()), 2)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_member_takes_each_message_once_and_only_when_named() {
        let store = SqliteStore::in_memory().unwrap();
        let (team, lead, worker) = stored(&store).await;
        let post = |author: &'static str, body: &'static str, mentions: &[&str]| {
            let mentions = mentions.iter().map(|name| (*name).to_owned()).collect();
            store.post_team_message(team.id, author, body, mentions)
        };
        post("coordinator", "for all", &[]).await.unwrap();
        let read = |read| store.read_team_board(worker.id, read);
        assert!(read(BoardRead::Named).await.unwrap().is_empty());
        let named = post("coordinator", "@backend go", &["backend"])
            .await
            .unwrap();
        assert!(read(BoardRead::NamedByPerson).await.unwrap().is_empty());
        assert_eq!(
            bodies(&read(BoardRead::Named).await.unwrap()),
            ["for all", "@backend go"]
        );
        assert!(read(BoardRead::All).await.unwrap().is_empty(), "read once");
        // It did not reach the member after all.
        store
            .unread_team_board(worker.id, named.sequence)
            .await
            .unwrap();
        assert_eq!(
            bodies(&read(BoardRead::Named).await.unwrap()),
            ["@backend go"]
        );
        // Nobody reads what they wrote themselves.
        post("backend", "@coordinator done", &["coordinator"])
            .await
            .unwrap();
        assert!(read(BoardRead::All).await.unwrap().is_empty());
        assert_eq!(
            bodies(
                &store
                    .read_team_board(lead.id, BoardRead::Named)
                    .await
                    .unwrap()
            ),
            ["@coordinator done"]
        );
        // A member that joins later begins at the board's end.
        let late = seat(&team, "ui", ThreadId::new());
        store.add_team_member(late.clone(), 8).await.unwrap();
        assert!(
            store
                .read_team_board(late.id, BoardRead::All)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn tasks_keep_their_order_and_their_rules() {
        let store = SqliteStore::in_memory().unwrap();
        let (team, ..) = stored(&store).await;
        let added = store.add_team_task(team.id, draft("Three", &["t2"])).await;
        assert_eq!(added.unwrap().id, "t3");
        let change = |id: &'static str, change| store.change_team_task(team.id, id, change);
        let status = |status| TeamTaskChange {
            status: Some(status),
            ..Default::default()
        };
        assert!(matches!(
            change("t2", status(TeamTaskStatus::Done)).await,
            Err(CoreError::Conflict(_))
        ));
        change("t1", status(TeamTaskStatus::Done)).await.unwrap();
        change("t2", status(TeamTaskStatus::Done)).await.unwrap();
        let circular = TeamTaskChange {
            depends_on: Some(vec!["t3".into()]),
            ..Default::default()
        };
        assert!(change("t1", circular).await.is_err());
        let owned = |owner: Option<&str>| TeamTaskChange {
            owner: Some(owner.map(str::to_owned)),
            ..Default::default()
        };
        assert!(change("t3", owned(Some("nobody"))).await.is_err());
        let taken = change("t3", owned(Some("backend"))).await.unwrap();
        assert_eq!(taken.owner.as_deref(), Some("backend"));
        assert_eq!(taken.title, "Three", "what is not named stays");
        assert_eq!(change("t3", owned(None)).await.unwrap().owner, None);
        assert!(matches!(
            change("t9", owned(None)).await,
            Err(CoreError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn wakes_run_out_until_the_person_writes() {
        let store = SqliteStore::in_memory().unwrap();
        let (team, ..) = stored(&store).await;
        assert!(store.count_team_wake(team.id, 2).await.unwrap());
        assert!(store.count_team_wake(team.id, 2).await.unwrap());
        assert!(!store.count_team_wake(team.id, 2).await.unwrap());
        store.reset_team_wakes(team.id).await.unwrap();
        assert!(store.count_team_wake(team.id, 2).await.unwrap());
    }

    #[tokio::test]
    async fn an_older_servers_database_gets_the_tables() {
        let folder = std::env::temp_dir().join(format!("haarness-teams-{}", Uuid::now_v7()));
        let path = folder.join("sessions.db");
        drop(SqliteStore::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "DROP TABLE swarm_tasks; DROP TABLE swarm_messages; DROP TABLE swarm_members; DROP TABLE swarms;",
            )
            .unwrap();
        let store = SqliteStore::open(&path).unwrap();
        stored(&store).await;
        let version: i64 = store
            .connection
            .lock()
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(version > 0, "no numbered step was added or lost");
        drop(store);
        let _ = std::fs::remove_dir_all(folder);
    }

    /// A development version kept other rows in a table named `teams`.
    #[tokio::test]
    async fn a_retired_table_is_left_alone() {
        let folder = std::env::temp_dir().join(format!("haarness-teams-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("sessions.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE teams(id TEXT PRIMARY KEY, data_json TEXT); INSERT INTO teams VALUES('old','{}');",
            )
            .unwrap();
        let store = SqliteStore::open(&path).unwrap();
        let (team, ..) = stored(&store).await;
        assert_eq!(store.list_teams(10).await.unwrap()[0].id, team.id);
        let kept: i64 = store
            .connection
            .lock()
            .query_row("SELECT COUNT(*) FROM teams", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, 1);
        drop(store);
        let _ = std::fs::remove_dir_all(folder);
    }
}
