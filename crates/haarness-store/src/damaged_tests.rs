//! A record that cannot be read costs itself, never the chats around it.
use haarness_core::{CoreError, ThreadRepository as _};
use haarness_protocol::{
    CreateThreadRequest, ItemData, RequestId, StartTurnRequest, Thread, UpdateThreadRequest,
};
use rusqlite::params;

use super::*;

struct Folder(std::path::PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("haarness-damaged-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn database(&self) -> std::path::PathBuf {
        self.0.join("haarness.db")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn chat(store: &SqliteStore, title: &str) -> Thread {
    store
        .create_thread(CreateThreadRequest {
            title: Some(title.into()),
            ..CreateThreadRequest::default()
        })
        .await
        .unwrap()
}

/// Write `value` over `column` of a chat, past everything that checks it.
fn damage(store: &SqliteStore, chat: &Thread, column: &str, value: impl rusqlite::ToSql) {
    let connection = store.connection.lock();
    connection
        .execute_batch("PRAGMA foreign_keys=OFF; PRAGMA ignore_check_constraints=ON;")
        .unwrap();
    let changed = connection
        .execute(
            &format!("UPDATE threads SET {column}=?1 WHERE id=?2"),
            params![value, chat.id.to_string()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

fn titles(threads: &[Thread]) -> Vec<&str> {
    let mut titles: Vec<_> = threads.iter().map(|thread| thread.title.as_str()).collect();
    titles.sort_unstable();
    titles
}

#[tokio::test]
async fn a_damaged_chat_is_left_out_of_the_list_and_the_rest_is_shown() {
    for (column, value) in [
        ("engine_json", "{\"kind\":"),
        ("id", "not-a-chat-id"),
        ("parent_id", "nobody"),
    ] {
        let store = SqliteStore::in_memory().unwrap();
        chat(&store, "before").await;
        let broken = chat(&store, "broken").await;
        chat(&store, "after").await;
        damage(&store, &broken, column, value);
        for archived in [false, true] {
            assert_eq!(
                titles(&store.list_threads(archived).await.unwrap()),
                ["after", "before"],
                "{column}"
            );
        }
        // Asked for by itself, it says so rather than reading as gone.
        if column != "id" {
            assert!(matches!(
                store.get_thread(broken.id).await,
                Err(CoreError::Storage(_))
            ));
        }
    }
    // A value of a kind the column never holds, and both times at once.
    let store = SqliteStore::in_memory().unwrap();
    chat(&store, "kept").await;
    let blob = chat(&store, "blob").await;
    damage(&store, &blob, "title", vec![0xff_u8, 0xfe]);
    let timeless = chat(&store, "timeless").await;
    damage(&store, &timeless, "created_at", "yesterday");
    damage(&store, &timeless, "updated_at", "");
    assert_eq!(titles(&store.list_threads(false).await.unwrap()), ["kept"]);
}

#[tokio::test]
async fn a_damaged_detail_costs_the_detail_and_not_the_chat() {
    let store = SqliteStore::in_memory().unwrap();
    let first = chat(&store, "first").await;
    let scheduled = chat(&store, "scheduled").await;
    damage(&store, &scheduled, "schedule_json", "{");
    let forked = chat(&store, "forked").await;
    damage(&store, &forked, "fork_origin_json", "[1,2");
    let dated = chat(&store, "dated").await;
    damage(&store, &dated, "updated_at", "2026-13-45T99:00:00Z");
    let listed = store.list_threads(false).await.unwrap();
    assert_eq!(titles(&listed), ["dated", "first", "forked", "scheduled"]);
    let read = store.get_thread(scheduled.id).await.unwrap();
    assert!(read.schedule.is_none());
    assert!(
        store
            .get_thread(forked.id)
            .await
            .unwrap()
            .fork_origin
            .is_none()
    );
    // The time that is left stands in, and still orders the list.
    let read = store.get_thread(dated.id).await.unwrap();
    assert_eq!(read.updated_at, read.created_at);
    assert_eq!(listed[0].id, dated.id);
    assert_eq!(listed.last().unwrap().id, first.id);
    // What is stored stays, for whoever repairs it.
    let stored: String = store
        .connection
        .lock()
        .query_row(
            "SELECT schedule_json FROM threads WHERE id=?1",
            [scheduled.id.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, "{");
}

/// A list that cannot be read at all is an error, never an empty list.
#[tokio::test]
async fn a_failing_query_is_still_an_error() {
    let store = SqliteStore::in_memory().unwrap();
    chat(&store, "kept").await;
    store
        .connection
        .lock()
        .execute_batch("ALTER TABLE threads RENAME TO elsewhere;")
        .unwrap();
    assert!(matches!(
        store.list_threads(false).await,
        Err(CoreError::Storage(_))
    ));
}

/// Pages of the file overwritten: the list fails or says what is still
/// there, and the check names the damage.
#[tokio::test]
async fn a_damaged_file_is_named_by_the_check_and_refused_by_the_vacuum() {
    let folder = Folder::new();
    let path = folder.database();
    {
        let store = SqliteStore::open(&path).unwrap();
        for index in 0..200 {
            chat(&store, &format!("{index} {}", "x".repeat(400))).await;
        }
    }
    vacuum_database(&path).unwrap();
    assert!(check_database(&path).unwrap().ok);
    let sound = std::fs::read(&path).unwrap();
    let page = 4096;
    let last = sound.len() / page;
    // The chats' own pages; every page past the first, the list of tables
    // among them; and the first, which says it is a database at all.
    for pages in [last - 1..last, 1..last, 0..1] {
        let mut bytes = sound.clone();
        for index in pages.clone() {
            bytes[index * page..index * page + 64].fill(0xa5);
        }
        std::fs::write(&path, &bytes).unwrap();
        let check = check_database(&path).unwrap();
        assert!(!check.ok, "{pages:?}");
        assert!(!check.problems.is_empty(), "{pages:?}");
        assert!(
            matches!(vacuum_database(&path), Err(CoreError::Conflict(_))),
            "{pages:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{pages:?}");
    }
}

#[tokio::test]
async fn an_export_leaves_out_what_cannot_be_read() {
    let store = SqliteStore::in_memory().unwrap();
    let root = chat(&store, "root").await;
    let child = |title: &'static str| {
        let store = store.clone();
        let parent = root.id;
        async move {
            store
                .fork_thread(parent, Some(title.into()), None)
                .await
                .unwrap()
        }
    };
    let kept = child("kept").await;
    let broken = child("broken").await;
    let (turn, _, _) = store
        .start_turn(
            root.id,
            StartTurnRequest {
                request_id: RequestId::new(),
                text: "hello".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let reply = store
        .append_item(
            root.id,
            Some(turn.id),
            ItemData::AssistantMessage {
                text: "damaged".into(),
                note: false,
            },
        )
        .await
        .unwrap();
    store
        .append_item(
            root.id,
            Some(turn.id),
            ItemData::AssistantMessage {
                text: "readable".into(),
                note: false,
            },
        )
        .await
        .unwrap();
    damage(&store, &broken, "engine_json", "{");
    store
        .connection
        .lock()
        .execute(
            "UPDATE items SET data_json='{\"type\":' WHERE id=?1",
            [reply.id.to_string()],
        )
        .unwrap();
    let archive = store.export_session_archive(root.id, false).await.unwrap();
    let exported: std::collections::HashSet<_> = archive
        .threads
        .iter()
        .map(|exported| exported.thread.id)
        .collect();
    assert_eq!(exported, [root.id, kept.id].into());
    let text = serde_json::to_string(&archive).unwrap();
    assert!(text.contains("readable") && text.contains("hello"));
    assert!(!text.contains(&reply.id.to_string()));
    // What came out goes in elsewhere.
    let target = SqliteStore::in_memory().unwrap();
    target.import_session_archive(archive).await.unwrap();
    assert_eq!(
        titles(&target.list_threads(true).await.unwrap()),
        ["kept", "root"]
    );
    // The chat asked for is the one thing an export cannot do without.
    damage(&store, &root, "engine_json", "{");
    assert!(store.export_session_archive(root.id, false).await.is_err());
}

#[tokio::test]
async fn status_check_and_vacuum_read_the_database_a_server_has_open() {
    let folder = Folder::new();
    let path = folder.database();
    assert!(matches!(
        database_status(&path),
        Err(CoreError::NotFound(_))
    ));
    assert!(!path.exists(), "a look made a database");
    let store = SqliteStore::open(&path).unwrap();
    let kept = chat(&store, "kept").await;
    let broken = chat(&store, "broken").await;
    let detail = chat(&store, "detail").await;
    let dated = chat(&store, "dated").await;
    store
        .update_thread(
            kept.id,
            UpdateThreadRequest {
                pinned: Some(true),
                ..UpdateThreadRequest::default()
            },
        )
        .await
        .unwrap();
    let status = database_status(&path).unwrap();
    assert_eq!((status.threads, status.pinned_threads), (4, 1));
    assert!(status.size_bytes > 0);
    assert!(check_database(&path).unwrap().ok);

    damage(&store, &broken, "engine_json", "{");
    damage(&store, &detail, "schedule_json", "{");
    damage(&store, &dated, "created_at", "yesterday");
    let check = check_database(&path).unwrap();
    assert!(!check.ok && check.problems.is_empty());
    let mut named: Vec<_> = check
        .damaged_chats
        .iter()
        .map(|chat| chat.id.clone())
        .collect();
    named.sort();
    let mut expected = [broken.id, detail.id, dated.id].map(|id| id.to_string());
    expected.sort();
    assert_eq!(named, expected);

    // Space that deleted rows left comes back, and the chats stay.
    {
        let connection = store.connection.lock();
        connection
            .execute_batch("CREATE TABLE filler(data BLOB); INSERT INTO filler VALUES(zeroblob(3000000)); DROP TABLE filler;")
            .unwrap();
    }
    assert!(database_status(&path).unwrap().reclaimable_bytes > 2_000_000);
    let vacuum = vacuum_database(&path).unwrap();
    assert!(vacuum.reclaimed_bytes > 2_000_000, "{vacuum:?}");
    assert!(vacuum.checkpointed);
    assert_eq!(database_status(&path).unwrap().reclaimable_bytes, 0);
    assert_eq!(
        titles(&store.list_threads(false).await.unwrap()),
        ["dated", "detail", "kept"]
    );
}

/// A database of the version before pins gets them, none set.
#[tokio::test]
async fn pins_are_kept_and_move_no_chat() {
    let folder = Folder::new();
    let path = folder.database();
    let (older, newer) = {
        let store = SqliteStore::open(&path).unwrap();
        (chat(&store, "older").await, chat(&store, "newer").await)
    };
    {
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch("ALTER TABLE threads DROP COLUMN pinned;")
            .unwrap();
        assert_eq!(database_status(&path).unwrap().pinned_threads, 0);
        assert!(check_database(&path).unwrap().ok);
    }
    let store = SqliteStore::open(&path).unwrap();
    assert!(!store.get_thread(older.id).await.unwrap().pinned);
    let pin = |pinned| UpdateThreadRequest {
        pinned: Some(pinned),
        ..UpdateThreadRequest::default()
    };
    let pinned = store.update_thread(older.id, pin(true)).await.unwrap();
    assert!(pinned.pinned);
    assert_eq!(pinned.updated_at, older.updated_at);
    // The list stays by time: whoever shows pins first asks for that.
    let listed = store.list_threads(false).await.unwrap();
    assert_eq!(listed[0].id, newer.id);
    assert!(listed[1].pinned);
    // A rename leaves the pin, and moves the chat as it always has.
    let renamed = store
        .update_thread(
            older.id,
            UpdateThreadRequest {
                title: Some("renamed".into()),
                ..UpdateThreadRequest::default()
            },
        )
        .await
        .unwrap();
    assert!(renamed.pinned && renamed.updated_at > older.updated_at);
    drop(store);
    let store = SqliteStore::open(&path).unwrap();
    assert!(store.get_thread(older.id).await.unwrap().pinned);
    assert!(
        !store
            .update_thread(older.id, pin(false))
            .await
            .unwrap()
            .pinned
    );
}
