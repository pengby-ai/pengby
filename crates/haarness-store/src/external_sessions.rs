//! Chats on external engines: which engine a chat and its turns run on, who
//! pays for them, and the session the engine keeps for the chat.

use chrono::Utc;
use haarness_core::{CoreError, CoreResult, ExternalSessionRecord};
use haarness_protocol::{EngineRef, Thread, ThreadId, UsageBillingKind};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::{decode_thread, parse_time, raw_thread, storage, thread_id, time};

/// Step 14. A column is added only when missing, so a database whose version
/// record was rewound (a restored backup of that table) still opens.
pub(super) fn migrate(connection: &mut Connection) -> CoreResult<()> {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    for (table, column) in [
        ("threads", "engine_json"),
        ("turns", "engine_json"),
        ("turns", "billing_kind"),
    ] {
        let present: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
                [table, column],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if !present {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT;"))
                .map_err(storage)?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS thread_external_sessions(
           thread_id TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
           instance_id TEXT NOT NULL,
           driver_id TEXT NOT NULL,
           external_session_id TEXT NOT NULL,
           continuation_group TEXT NOT NULL,
           external_cursor TEXT,
           metadata_json TEXT,
           updated_at TEXT NOT NULL
         );
         INSERT OR IGNORE INTO schema_migrations(version) VALUES (14);",
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)
}

/// The column for an engine: empty for Pengby's own agent, as in every row
/// from before engines.
pub(super) fn encode_engine(engine: Option<&EngineRef>) -> CoreResult<Option<String>> {
    engine
        .filter(|engine| !engine.is_native())
        .map(serde_json::to_string)
        .transpose()
        .map_err(storage)
}

pub(super) fn decode_engine(json: Option<&str>) -> CoreResult<Option<Box<EngineRef>>> {
    json.map(serde_json::from_str).transpose().map_err(storage)
}

pub(super) const fn billing_text(kind: UsageBillingKind) -> &'static str {
    match kind {
        UsageBillingKind::ApiMetered => "api_metered",
        UsageBillingKind::Subscription => "subscription",
        UsageBillingKind::Unknown => "unknown",
    }
}

/// A kind this version does not know is not spending on an API key.
pub(super) fn billing_kind(text: &str) -> UsageBillingKind {
    match text {
        "api_metered" => UsageBillingKind::ApiMetered,
        "subscription" => UsageBillingKind::Subscription,
        _ => UsageBillingKind::Unknown,
    }
}

pub(super) fn get(
    connection: &Connection,
    id: ThreadId,
) -> CoreResult<Option<ExternalSessionRecord>> {
    let row = connection
        .query_row(
            "SELECT thread_id,instance_id,driver_id,external_session_id,continuation_group,external_cursor,metadata_json,updated_at
             FROM thread_external_sessions WHERE thread_id=?1",
            [id.to_string()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    ExternalSessionRecord {
                        thread_id: id,
                        instance_id: row.get(1)?,
                        driver_id: row.get(2)?,
                        external_session_id: row.get(3)?,
                        continuation_group: row.get(4)?,
                        external_cursor: row.get(5)?,
                        metadata: None,
                        updated_at: Utc::now(),
                    },
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                ))
            },
        )
        .optional()
        .map_err(storage)?;
    let Some((stored, record, metadata, updated_at)) = row else {
        return Ok(None);
    };
    Ok(Some(ExternalSessionRecord {
        thread_id: thread_id(&stored)?,
        metadata: metadata
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(storage)?,
        updated_at: parse_time(&updated_at)?,
        ..record
    }))
}

pub(super) fn upsert(connection: &Connection, record: &ExternalSessionRecord) -> CoreResult<()> {
    let metadata = record
        .metadata
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(storage)?;
    let written = connection
        .execute(
            "INSERT INTO thread_external_sessions(thread_id,instance_id,driver_id,external_session_id,continuation_group,external_cursor,metadata_json,updated_at)
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8 WHERE EXISTS(SELECT 1 FROM threads WHERE id=?1)
             ON CONFLICT(thread_id) DO UPDATE SET
               instance_id=excluded.instance_id,
               driver_id=excluded.driver_id,
               external_session_id=excluded.external_session_id,
               continuation_group=excluded.continuation_group,
               external_cursor=excluded.external_cursor,
               metadata_json=excluded.metadata_json,
               updated_at=excluded.updated_at",
            params![
                record.thread_id.to_string(),
                record.instance_id,
                record.driver_id,
                record.external_session_id,
                record.continuation_group,
                record.external_cursor,
                metadata,
                time(record.updated_at),
            ],
        )
        .map_err(storage)?;
    if written == 0 {
        return Err(CoreError::NotFound(format!("thread {}", record.thread_id)));
    }
    Ok(())
}

pub(super) fn delete(connection: &Connection, id: ThreadId) -> CoreResult<()> {
    connection
        .execute(
            "DELETE FROM thread_external_sessions WHERE thread_id=?1",
            [id.to_string()],
        )
        .map_err(storage)?;
    Ok(())
}

pub(super) fn promote_child(
    connection: &mut Connection,
    id: ThreadId,
    engine: &EngineRef,
    title: Option<String>,
) -> CoreResult<Thread> {
    let title = title.filter(|title| !title.trim().is_empty());
    let engine = encode_engine(Some(engine))?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let promoted = tx
        .query_row(
            "UPDATE threads SET parent_id=NULL,is_subagent=0,engine_json=?2,title=COALESCE(?3,title),updated_at=?4
             WHERE id=?1 AND is_subagent=1
             RETURNING id,title,parent_id,archived,agent,provider,model,created_at,updated_at,revert_sequence,revert_snapshot,revert_base_snapshot,ultracode,is_subagent,fork_origin_json,schedule_json,directory,revert_unrestored_json,engine_json,pinned",
            params![id.to_string(), engine, title, time(Utc::now())],
            raw_thread,
        )
        .optional()
        .map_err(storage)?;
    let Some(raw) = promoted else {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
                [id.to_string()],
                |row| row.get(0),
            )
            .map_err(storage)?;
        return Err(if exists {
            CoreError::Conflict("This chat was not delegated by another chat".into())
        } else {
            CoreError::NotFound(format!("thread {id}"))
        });
    };
    let thread = decode_thread(raw)?;
    tx.commit().map_err(storage)?;
    Ok(thread)
}

#[cfg(test)]
mod tests {
    use haarness_core::ThreadRepository;
    use haarness_protocol::{
        CreateThreadRequest, ItemData, RequestId, StartTurnRequest, UpdateThreadRequest,
    };
    use serde_json::json;

    use super::*;
    use crate::SqliteStore;

    fn external(instance: &str, driver: &str) -> EngineRef {
        EngineRef::External {
            instance_id: instance.into(),
            driver_id: driver.into(),
        }
    }

    fn session(thread: ThreadId, session: &str) -> ExternalSessionRecord {
        ExternalSessionRecord {
            thread_id: thread,
            instance_id: "claude-work".into(),
            driver_id: "claude-code".into(),
            external_session_id: session.into(),
            continuation_group: "claude-code:/home/sam/.claude-work".into(),
            external_cursor: Some("turn-7".into()),
            metadata: Some(json!({"costSoFar": 0.25, "note": "naïve"})),
            updated_at: "2026-12-01T08:30:00.123456Z".parse().unwrap(),
        }
    }

    async fn turn(store: &SqliteStore, thread: ThreadId) -> haarness_protocol::Turn {
        let request = StartTurnRequest {
            request_id: RequestId::new(),
            text: "go".into(),
            ..Default::default()
        };
        store.start_turn(thread, request).await.unwrap().0
    }

    /// A folder for one test's database file, removed when it ends.
    struct Folder(std::path::PathBuf);
    impl Folder {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("haarness-engines-{}", uuid::Uuid::now_v7())))
        }
        fn database(&self) -> std::path::PathBuf {
            self.0.join("state.db")
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A database of the version before this step opens with its chats on
    /// Pengby's own agent, and a second open changes nothing.
    #[tokio::test]
    async fn an_older_database_gains_engines_and_keeps_its_chats() {
        let folder = Folder::new();
        let store = SqliteStore::open(folder.database()).unwrap();
        let old = store
            .create_thread(CreateThreadRequest {
                title: Some("Before".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        let old_turn = turn(&store, old.id).await;
        store
            .connection
            .lock()
            .execute_batch(
                "ALTER TABLE threads DROP COLUMN engine_json;
                 ALTER TABLE turns DROP COLUMN engine_json;
                 ALTER TABLE turns DROP COLUMN billing_kind;
                 DROP TABLE thread_external_sessions;
                 DELETE FROM schema_migrations WHERE version>=14;",
            )
            .unwrap();
        drop(store);
        for _ in 0..2 {
            let store = SqliteStore::open(folder.database()).unwrap();
            let read = store.get_thread(old.id).await.unwrap();
            assert_eq!(read.title, "Before");
            assert!(read.engine.is_none());
            let read = store.get_turn(old_turn.id).await.unwrap();
            assert!(read.engine.is_none() && read.billing_kind.is_none());
            assert!(store.get_external_session(old.id).await.unwrap().is_none());
            let latest: i64 = store
                .connection
                .lock()
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(latest, 14);
        }
        // A rewound version record over the new columns opens as well.
        let store = SqliteStore::open(folder.database()).unwrap();
        store
            .upsert_external_session(session(old.id, "s1"))
            .await
            .unwrap();
        store
            .connection
            .lock()
            .execute("DELETE FROM schema_migrations WHERE version=14", [])
            .unwrap();
        drop(store);
        let store = SqliteStore::open(folder.database()).unwrap();
        assert!(store.get_external_session(old.id).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_chat_and_its_turns_keep_their_engine() {
        let folder = Folder::new();
        let engine = Box::new(external("claude-work", "claude-code"));
        let store = SqliteStore::open(folder.database()).unwrap();
        let chat = store
            .create_thread(CreateThreadRequest {
                engine: Some(engine.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(chat.engine.as_ref(), Some(&engine));
        let started = turn(&store, chat.id).await;
        assert_eq!(started.engine.as_ref(), Some(&engine));
        assert_eq!(started.billing_kind, Some(UsageBillingKind::Unknown));
        // Asking for Pengby's own agent by name is the same as not asking.
        let native = store
            .create_thread(CreateThreadRequest {
                engine: Some(Box::new(EngineRef::Native)),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(native.engine.is_none());
        let native_turn = turn(&store, native.id).await;
        assert!(native_turn.engine.is_none() && native_turn.billing_kind.is_none());
        drop(store);

        let store = SqliteStore::open(folder.database()).unwrap();
        assert_eq!(
            store.get_thread(chat.id).await.unwrap().engine.as_ref(),
            Some(&engine)
        );
        let listed = store.list_threads(false).await.unwrap();
        let engine_of = |id| {
            listed
                .iter()
                .find(|thread| thread.id == id)
                .unwrap()
                .engine
                .clone()
        };
        assert_eq!(engine_of(chat.id), Some(engine.clone()));
        assert_eq!(engine_of(native.id), None);
        for read in [
            store.get_turn(started.id).await.unwrap(),
            store.last_turn(chat.id).await.unwrap().unwrap(),
            store
                .turn_for_request(chat.id, started.request_id)
                .await
                .unwrap()
                .unwrap(),
        ] {
            assert_eq!(read.engine.as_ref(), Some(&engine));
            assert_eq!(read.billing_kind, Some(UsageBillingKind::Unknown));
        }
        // Renaming a chat does not move it off its engine.
        let renamed = store
            .update_thread(
                chat.id,
                serde_json::from_value::<UpdateThreadRequest>(json!({"title": "Renamed"})).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(renamed.engine.as_ref(), Some(&engine));
    }

    #[tokio::test]
    async fn an_engine_session_is_kept_replaced_and_forgotten() {
        let folder = Folder::new();
        let store = SqliteStore::open(folder.database()).unwrap();
        let chat = store
            .create_thread(CreateThreadRequest::default())
            .await
            .unwrap();
        let other = store
            .create_thread(CreateThreadRequest::default())
            .await
            .unwrap();
        let first = session(chat.id, "s1");
        store.upsert_external_session(first.clone()).await.unwrap();
        drop(store);
        let store = SqliteStore::open(folder.database()).unwrap();
        assert_eq!(
            store.get_external_session(chat.id).await.unwrap(),
            Some(first)
        );
        assert_eq!(store.get_external_session(other.id).await.unwrap(), None);

        let bare = ExternalSessionRecord {
            external_cursor: None,
            metadata: None,
            ..session(chat.id, "s2")
        };
        store.upsert_external_session(bare.clone()).await.unwrap();
        assert_eq!(
            store.get_external_session(chat.id).await.unwrap(),
            Some(bare)
        );

        store.delete_external_session(chat.id).await.unwrap();
        store.delete_external_session(chat.id).await.unwrap();
        assert_eq!(store.get_external_session(chat.id).await.unwrap(), None);
        // A chat that does not exist has nowhere to keep one.
        assert!(matches!(
            store
                .upsert_external_session(session(ThreadId::new(), "s3"))
                .await,
            Err(CoreError::NotFound(_))
        ));
        // Removing a chat's row takes its session along.
        store
            .upsert_external_session(session(other.id, "s4"))
            .await
            .unwrap();
        store
            .connection
            .lock()
            .execute("DELETE FROM threads WHERE id=?1", [other.id.to_string()])
            .unwrap();
        assert_eq!(store.get_external_session(other.id).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_promoted_chat_keeps_its_history_and_session() {
        let store = SqliteStore::in_memory().unwrap();
        let parent = store
            .create_thread(CreateThreadRequest::default())
            .await
            .unwrap();
        let engine = Box::new(external("claude-work", "claude-code"));
        let child = store
            .create_thread(CreateThreadRequest {
                title: Some("Look into the crash".into()),
                parent_id: Some(parent.id),
                engine: Some(engine.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(child.is_subagent);
        turn(&store, child.id).await;
        store
            .append_item(
                child.id,
                None,
                ItemData::AssistantMessage {
                    text: "Found it.".into(),
                    note: false,
                },
            )
            .await
            .unwrap();
        store
            .upsert_external_session(session(child.id, "s1"))
            .await
            .unwrap();
        let items = serde_json::to_value(store.list_items(child.id, None).await.unwrap()).unwrap();

        let promoted = store
            .promote_child_thread(child.id, *engine.clone(), Some("Crash fix".into()))
            .await
            .unwrap();
        assert_eq!(promoted.id, child.id);
        assert_eq!(promoted.title, "Crash fix");
        assert!(promoted.parent_id.is_none() && !promoted.is_subagent);
        assert_eq!(promoted.engine.as_ref(), Some(&engine));
        let read = store.get_thread(child.id).await.unwrap();
        assert!(read.parent_id.is_none() && !read.is_subagent);
        assert_eq!(
            serde_json::to_value(store.list_items(child.id, None).await.unwrap()).unwrap(),
            items
        );
        assert_eq!(
            store.get_external_session(child.id).await.unwrap(),
            Some(session(child.id, "s1"))
        );
        // Only a delegated chat can be promoted, and only once.
        for id in [child.id, parent.id] {
            assert!(matches!(
                store.promote_child_thread(id, *engine.clone(), None).await,
                Err(CoreError::Conflict(_))
            ));
        }
        assert!(matches!(
            store
                .promote_child_thread(ThreadId::new(), *engine.clone(), None)
                .await,
            Err(CoreError::NotFound(_))
        ));
        // Without a title it keeps the one it has; its engine can change.
        let second = store
            .create_thread(CreateThreadRequest {
                title: Some("Second".into()),
                parent_id: Some(parent.id),
                engine: Some(engine),
                ..Default::default()
            })
            .await
            .unwrap();
        let second = store
            .promote_child_thread(second.id, EngineRef::Native, Some("  ".into()))
            .await
            .unwrap();
        assert_eq!(second.title, "Second");
        assert!(second.engine.is_none());
    }

    /// A fork runs on its source's engine but never in its source's session.
    #[tokio::test]
    async fn a_fork_shares_the_engine_and_not_the_session() {
        let store = SqliteStore::in_memory().unwrap();
        let engine = Box::new(external("codex", "codex"));
        let chat = store
            .create_thread(CreateThreadRequest {
                engine: Some(engine.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        store
            .upsert_external_session(session(chat.id, "s1"))
            .await
            .unwrap();
        let fork = store.fork_thread(chat.id, None, None).await.unwrap();
        assert_eq!(fork.engine.as_ref(), Some(&engine));
        assert_eq!(
            store.get_thread(fork.id).await.unwrap().engine.as_ref(),
            Some(&engine)
        );
        assert_eq!(store.get_external_session(fork.id).await.unwrap(), None);
    }

    /// An exported chat says which engine it ran on, without the name the
    /// person gave the entry when the export is sanitized, and an import
    /// starts no session.
    #[tokio::test]
    async fn an_archive_carries_the_engine_and_no_session() {
        let store = SqliteStore::in_memory().unwrap();
        let engine = Box::new(external("acme-work", "claude-code"));
        let chat = store
            .create_thread(CreateThreadRequest {
                engine: Some(engine.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        turn(&store, chat.id).await;
        store
            .upsert_external_session(session(chat.id, "s1"))
            .await
            .unwrap();
        let archive = store.export_session_archive(chat.id, false).await.unwrap();
        assert!(!serde_json::to_string(&archive).unwrap().contains("\"s1\""));

        let target = SqliteStore::in_memory().unwrap();
        let imported = target.import_session_archive(archive).await.unwrap();
        assert_eq!(imported.root.engine.as_ref(), Some(&engine));
        let last = target.last_turn(chat.id).await.unwrap().unwrap();
        assert_eq!(last.engine.as_ref(), Some(&engine));
        assert_eq!(last.billing_kind, Some(UsageBillingKind::Unknown));
        assert_eq!(target.get_external_session(chat.id).await.unwrap(), None);

        let clean = store.export_session_archive(chat.id, true).await.unwrap();
        assert!(!serde_json::to_string(&clean).unwrap().contains("acme-work"));
        assert_eq!(
            clean.threads[0].thread.engine,
            Some(Box::new(external("claude-code", "claude-code")))
        );
    }

    #[test]
    fn stored_billing_reads_back_and_a_newer_kind_is_no_spending() {
        for kind in [
            UsageBillingKind::ApiMetered,
            UsageBillingKind::Subscription,
            UsageBillingKind::Unknown,
        ] {
            assert_eq!(billing_kind(billing_text(kind)), kind);
            assert_eq!(serde_json::to_value(kind).unwrap(), billing_text(kind));
        }
        assert!(!billing_kind("credits").counts_as_spend());
    }
}
