//! Follow-ups, by project folder.

use async_trait::async_trait;
use chrono::Utc;
use haarness_core::{CoreError, CoreResult, FollowUpRepository};
use haarness_protocol::{
    FOLLOW_UPS_LIST_LIMIT, FOLLOW_UPS_OPEN_LIMIT, FollowUp, FollowUpCreateRequest, FollowUpStatus,
    FollowUpUpdateRequest, ThreadId, follow_up_number,
};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use uuid::Uuid;

use super::{SqliteStore, parse_time, storage, time};

const COLUMNS: &str =
    "id,number,title,notes,status,source_thread_id,created_at,updated_at FROM followups";

/// Tables of their own that nothing else refers to, made when they are
/// missing rather than by a numbered step: an older server ignores them.
/// `followup_numbers` remembers the last number given out, so the key of a
/// removed follow-up never comes to mean another one.
pub(super) fn migrate(connection: &Connection) -> CoreResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS followups(
               id TEXT PRIMARY KEY,
               workspace TEXT NOT NULL,
               number INTEGER NOT NULL,
               title TEXT NOT NULL,
               notes TEXT NOT NULL DEFAULT '',
               status TEXT NOT NULL DEFAULT 'open',
               source_thread_id TEXT,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL,
               UNIQUE(workspace, number)
             );
             CREATE TABLE IF NOT EXISTS followup_numbers(
               workspace TEXT PRIMARY KEY,
               last INTEGER NOT NULL
             );",
        )
        .map_err(storage)
}

fn status(value: &str) -> CoreResult<FollowUpStatus> {
    match value {
        "open" => Ok(FollowUpStatus::Open),
        "done" => Ok(FollowUpStatus::Done),
        "dismissed" => Ok(FollowUpStatus::Dismissed),
        other => Err(CoreError::Storage(format!(
            "unknown follow-up status: {other}"
        ))),
    }
}

/// The stored values of a row, read before any is interpreted.
type Stored = (
    String,
    i64,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
);

fn stored(row: &Row<'_>) -> rusqlite::Result<Stored> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
    ))
}

fn follow_up(row: Stored) -> CoreResult<FollowUp> {
    let (id, number, title, notes, state, source, created, updated) = row;
    Ok(FollowUp {
        id,
        key: format!("FU-{number}"),
        title,
        notes,
        status: status(&state)?,
        source_thread_id: source
            .map(|id| Uuid::parse_str(&id).map(ThreadId).map_err(storage))
            .transpose()?,
        created_at: parse_time(&created)?,
        updated_at: parse_time(&updated)?,
    })
}

fn find(connection: &Connection, workspace: &str, reference: &str) -> CoreResult<FollowUp> {
    let row = if let Some(number) = follow_up_number(reference) {
        connection.query_row(
            &format!("SELECT {COLUMNS} WHERE workspace=?1 AND number=?2"),
            params![workspace, number],
            stored,
        )
    } else {
        connection.query_row(
            &format!("SELECT {COLUMNS} WHERE workspace=?1 AND id=?2"),
            params![workspace, reference],
            stored,
        )
    };
    row.optional()
        .map_err(storage)?
        .map(follow_up)
        .transpose()?
        .ok_or_else(|| CoreError::NotFound(format!("follow-up {reference}")))
}

#[async_trait]
impl FollowUpRepository for SqliteStore {
    async fn list_follow_ups(
        &self,
        workspace: &str,
        status: Option<FollowUpStatus>,
    ) -> CoreResult<Vec<FollowUp>> {
        let connection = self.connection.lock();
        let mut statement = connection
            .prepare_cached(&format!(
                "SELECT {COLUMNS} WHERE workspace=?1 AND (?2 IS NULL OR status=?2)
                 ORDER BY status<>'open',
                          CASE WHEN status='open' THEN number END,
                          updated_at DESC, number DESC
                 LIMIT ?3"
            ))
            .map_err(storage)?;
        let limit = i64::try_from(FOLLOW_UPS_LIST_LIMIT).map_err(storage)?;
        let rows = statement
            .query_map(
                params![workspace, status.map(FollowUpStatus::as_str), limit],
                stored,
            )
            .map_err(storage)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage)?;
        rows.into_iter().map(follow_up).collect()
    }

    async fn add_follow_up(
        &self,
        workspace: &str,
        request: FollowUpCreateRequest,
    ) -> CoreResult<FollowUp> {
        let mut connection = self.connection.lock();
        // Taken before the number is read: another process with this database
        // open must not give out the same one.
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let open: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM followups WHERE workspace=?1 AND status='open'",
                [workspace],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if usize::try_from(open).is_ok_and(|open| open >= FOLLOW_UPS_OPEN_LIMIT) {
            return Err(CoreError::Conflict(format!(
                "this project has {FOLLOW_UPS_OPEN_LIMIT} open follow-ups; finish or dismiss some first"
            )));
        }
        let number: i64 = tx
            .query_row(
                "INSERT INTO followup_numbers(workspace,last) VALUES(?1,1)
                 ON CONFLICT(workspace) DO UPDATE SET last=last+1
                 RETURNING last",
                [workspace],
                |row| row.get(0),
            )
            .map_err(storage)?;
        let now = Utc::now();
        let item = FollowUp {
            id: Uuid::now_v7().to_string(),
            key: format!("FU-{number}"),
            title: request.title,
            notes: request.notes,
            status: FollowUpStatus::Open,
            source_thread_id: request.source_thread_id,
            created_at: now,
            updated_at: now,
        };
        tx.execute(
            "INSERT INTO followups(id,workspace,number,title,notes,status,source_thread_id,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![
                item.id,
                workspace,
                number,
                item.title,
                item.notes,
                item.status.as_str(),
                item.source_thread_id.map(|id| id.to_string()),
                time(now),
            ],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(item)
    }

    async fn update_follow_up(
        &self,
        workspace: &str,
        reference: &str,
        request: FollowUpUpdateRequest,
    ) -> CoreResult<FollowUp> {
        let mut connection = self.connection.lock();
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let before = find(&tx, workspace, reference)?;
        let mut item = before.clone();
        if let Some(title) = request.title {
            item.title = title;
        }
        if let Some(notes) = request.notes {
            item.notes = notes;
        }
        if let Some(status) = request.status {
            item.status = status;
        }
        if item == before {
            return Ok(item);
        }
        item.updated_at = Utc::now();
        tx.execute(
            "UPDATE followups SET title=?2,notes=?3,status=?4,updated_at=?5 WHERE id=?1",
            params![
                item.id,
                item.title,
                item.notes,
                item.status.as_str(),
                time(item.updated_at),
            ],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(item)
    }

    async fn remove_follow_up(&self, workspace: &str, reference: &str) -> CoreResult<FollowUp> {
        let mut connection = self.connection.lock();
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let item = find(&tx, workspace, reference)?;
        tx.execute("DELETE FROM followups WHERE id=?1", [&item.id])
            .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(title: &str) -> FollowUpCreateRequest {
        FollowUpCreateRequest {
            title: title.into(),
            ..FollowUpCreateRequest::default()
        }
    }

    fn mark(status: FollowUpStatus) -> FollowUpUpdateRequest {
        FollowUpUpdateRequest {
            status: Some(status),
            ..FollowUpUpdateRequest::default()
        }
    }

    fn keys(items: &[FollowUp]) -> Vec<&str> {
        items.iter().map(|item| item.key.as_str()).collect()
    }

    #[tokio::test]
    async fn each_project_counts_its_own_and_no_key_comes_back() {
        let store = SqliteStore::in_memory().unwrap();
        for (project, title, key) in [
            ("/a", "one", "FU-1"),
            ("/a", "two", "FU-2"),
            ("/b", "other", "FU-1"),
            ("/a", "three", "FU-3"),
        ] {
            assert_eq!(
                store.add_follow_up(project, note(title)).await.unwrap().key,
                key
            );
        }
        let removed = store.remove_follow_up("/a", "fu-3").await.unwrap();
        assert_eq!(removed.title, "three");
        assert_eq!(
            store.add_follow_up("/a", note("four")).await.unwrap().key,
            "FU-4",
            "a removed follow-up's key stays its own"
        );
        assert!(matches!(
            store.remove_follow_up("/a", "FU-3").await,
            Err(CoreError::NotFound(_))
        ));
        // Another project's id is not found here.
        let other = store.list_follow_ups("/b", None).await.unwrap().remove(0);
        assert!(matches!(
            store
                .update_follow_up("/a", &other.id, mark(FollowUpStatus::Done))
                .await,
            Err(CoreError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn open_ones_are_listed_first_and_changes_last_through_a_reopen() {
        let folder =
            std::env::temp_dir().join(format!("pengby-followups-{}", uuid::Uuid::now_v7()));
        let path = folder.join("chats.db");
        {
            let store = SqliteStore::open(&path).unwrap();
            for title in ["one", "two", "three", "four"] {
                store.add_follow_up("/a", note(title)).await.unwrap();
            }
            store
                .update_follow_up("/a", "FU-1", mark(FollowUpStatus::Done))
                .await
                .unwrap();
            store
                .update_follow_up("/a", "FU-3", mark(FollowUpStatus::Dismissed))
                .await
                .unwrap();
            let changed = store
                .update_follow_up(
                    "/a",
                    "FU-2",
                    FollowUpUpdateRequest {
                        title: Some("two, again".into()),
                        notes: Some("with notes".into()),
                        status: None,
                    },
                )
                .await
                .unwrap();
            // Nothing to change changes nothing, its time included.
            let same = store
                .update_follow_up("/a", &changed.id, FollowUpUpdateRequest::default())
                .await
                .unwrap();
            assert_eq!(same, changed);
        }
        let store = SqliteStore::open(&path).unwrap();
        let all = store.list_follow_ups("/a", None).await.unwrap();
        assert_eq!(keys(&all), ["FU-2", "FU-4", "FU-3", "FU-1"]);
        assert_eq!(
            (all[0].title.as_str(), all[0].notes.as_str()),
            ("two, again", "with notes")
        );
        let done = store
            .list_follow_ups("/a", Some(FollowUpStatus::Done))
            .await
            .unwrap();
        assert_eq!(keys(&done), ["FU-1"]);
        assert_eq!(
            store.add_follow_up("/a", note("five")).await.unwrap().key,
            "FU-5"
        );
        drop(store);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[tokio::test]
    async fn a_full_list_takes_no_more_until_one_is_settled() {
        let store = SqliteStore::in_memory().unwrap();
        for index in 0..FOLLOW_UPS_OPEN_LIMIT {
            store
                .add_follow_up("/a", note(&format!("item {index}")))
                .await
                .unwrap();
        }
        assert!(matches!(
            store.add_follow_up("/a", note("one more")).await,
            Err(CoreError::Conflict(_))
        ));
        store
            .update_follow_up("/a", "FU-1", mark(FollowUpStatus::Done))
            .await
            .unwrap();
        assert_eq!(
            store
                .add_follow_up("/a", note("one more"))
                .await
                .unwrap()
                .key,
            format!("FU-{}", FOLLOW_UPS_OPEN_LIMIT + 1),
            "a refused one takes no number"
        );
    }
}
