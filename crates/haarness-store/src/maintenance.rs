//! Looking after a chat database: what it holds, whether it is whole, and
//! giving back the space deleted rows left.
//!
//! These open the file by themselves rather than as a [`SqliteStore`], which
//! would first bring an older database up to date: a look at a damaged file
//! must not write to it.
//!
//! [`SqliteStore`]: crate::SqliteStore

use std::path::{Path, PathBuf};
use std::time::Duration;

use haarness_core::{CoreError, CoreResult};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::{parse_time, storage, stored_text, thread_rows};

/// How many problems `PRAGMA integrity_check` names before it stops.
const MAX_PROBLEMS: u32 = 100;

/// The size of a database and what is in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseStatus {
    pub path: PathBuf,
    /// The database file alone.
    pub size_bytes: u64,
    /// Writes not folded into the file yet.
    pub wal_bytes: u64,
    /// What a vacuum would give back: pages nothing uses.
    pub reclaimable_bytes: u64,
    pub schema_version: i64,
    /// Every chat, the archived ones and subagents' included.
    pub threads: u64,
    pub archived_threads: u64,
    pub subagent_threads: u64,
    pub pinned_threads: u64,
    pub turns: u64,
    pub items: u64,
}

/// A chat whose record cannot be read, which lists leave out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DamagedChat {
    pub id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseCheck {
    pub path: PathBuf,
    /// Nothing below was found.
    pub ok: bool,
    /// What SQLite says is wrong with the file.
    pub problems: Vec<String>,
    /// Rows that belong to a chat or turn that is not there.
    pub orphaned_rows: u64,
    pub damaged_chats: Vec<DamagedChat>,
    /// Messages whose content is not JSON.
    pub damaged_items: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseVacuum {
    pub path: PathBuf,
    /// The file and its write-ahead log.
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub reclaimed_bytes: u64,
    /// Whether the write-ahead log was folded in whole. A server reading the
    /// database keeps some of it until later.
    pub checkpointed: bool,
}

fn existing(path: &Path) -> CoreResult<()> {
    if path.is_file() {
        return Ok(());
    }
    Err(CoreError::NotFound(format!(
        "chat database {}",
        path.display()
    )))
}

/// Whether SQLite stopped at damage to the file, not at a file it could not
/// get to.
fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    )
}

/// The database at `path`, for reading alone.
fn read_only(path: &Path) -> rusqlite::Result<Connection> {
    let opened = |access: OpenFlags| {
        let connection =
            Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "query_only", "ON")?;
        connection.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |_| Ok(()))?;
        Ok(connection)
    };
    match opened(OpenFlags::SQLITE_OPEN_READ_ONLY) {
        // The files beside a database no server has open may have to be made
        // before it can be read.
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::ReadOnly
            ) =>
        {
            opened(OpenFlags::SQLITE_OPEN_READ_WRITE)
        }
        opened => opened,
    }
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |metadata| metadata.len())
}

fn wal_size(path: &Path) -> u64 {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    file_size(Path::new(&wal))
}

/// One number of a query. SQLite counts and pragmas are never negative.
fn number(connection: &Connection, sql: &str) -> CoreResult<u64> {
    let value: i64 = connection
        .query_row(sql, [], |row| row.get(0))
        .map_err(storage)?;
    Ok(u64::try_from(value).unwrap_or(0))
}

fn has_column(connection: &Connection, table: &str, column: &str) -> CoreResult<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
            [table, column],
            |row| row.get(0),
        )
        .map_err(storage)
}

/// Reads the size of the database at `path` and what it holds.
pub fn database_status(path: &Path) -> CoreResult<DatabaseStatus> {
    existing(path)?;
    let connection = read_only(path).map_err(storage)?;
    let count = |sql: &str| number(&connection, sql);
    // Columns an older version's database does not have yet.
    let flagged = |column: &str| -> CoreResult<u64> {
        if has_column(&connection, "threads", column)? {
            count(&format!("SELECT COUNT(*) FROM threads WHERE {column}<>0"))
        } else {
            Ok(0)
        }
    };
    Ok(DatabaseStatus {
        path: path.to_owned(),
        size_bytes: file_size(path),
        wal_bytes: wal_size(path),
        reclaimable_bytes: count("PRAGMA freelist_count")?
            .saturating_mul(count("PRAGMA page_size")?),
        schema_version: connection
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(storage)?,
        threads: count("SELECT COUNT(*) FROM threads")?,
        archived_threads: flagged("archived")?,
        subagent_threads: flagged("is_subagent")?,
        pinned_threads: flagged("pinned")?,
        turns: count("SELECT COUNT(*) FROM turns")?,
        items: count("SELECT COUNT(*) FROM items WHERE deleted=0")?,
    })
}

/// Reads the whole database at `path` for damage: to the file, to the links
/// between its rows, and to what the chats in it hold.
pub fn check_database(path: &Path) -> CoreResult<DatabaseCheck> {
    existing(path)?;
    let damaged_file = |problems| DatabaseCheck {
        path: path.to_owned(),
        ok: false,
        problems,
        orphaned_rows: 0,
        damaged_chats: Vec::new(),
        damaged_items: 0,
    };
    let (connection, problems) = match file_problems(path) {
        Ok(read) => read,
        // Damage where SQLite keeps the list of tables, or to the first page,
        // ends the check before it starts.
        Err(error) if is_damage(&error) => return Ok(damaged_file(vec![error.to_string()])),
        Err(error) => return Err(storage(error)),
    };
    // Past damage to the file, what its rows seem to say means nothing.
    if !problems.is_empty() {
        return Ok(damaged_file(problems));
    }
    let orphaned_rows = {
        let mut statement = connection
            .prepare("PRAGMA foreign_key_check")
            .map_err(storage)?;
        let mut rows = statement.query([]).map_err(storage)?;
        let mut found = 0;
        while rows.next().map_err(storage)?.is_some() {
            found += 1;
        }
        found
    };
    let damaged_items = number(
        &connection,
        "SELECT COUNT(*) FROM items WHERE typeof(data_json)<>'text' OR NOT json_valid(data_json)",
    )?;
    let damaged_chats = damaged_threads(&connection)?;
    Ok(DatabaseCheck {
        path: path.to_owned(),
        ok: orphaned_rows == 0 && damaged_items == 0 && damaged_chats.is_empty(),
        problems,
        orphaned_rows,
        damaged_chats,
        damaged_items,
    })
}

/// Opens the database at `path` and has SQLite read all of it: what it finds
/// wrong, which is nothing for a sound file.
fn file_problems(path: &Path) -> rusqlite::Result<(Connection, Vec<String>)> {
    let connection = read_only(path)?;
    let mut problems = {
        let mut statement =
            connection.prepare(&format!("PRAGMA integrity_check({MAX_PROBLEMS})"))?;
        let mut rows = statement.query([])?;
        let mut problems = Vec::new();
        while problems.len() < MAX_PROBLEMS as usize {
            match rows.next() {
                Ok(Some(row)) => problems.push(row.get(0)?),
                Ok(None) => break,
                // A file damaged badly enough ends the check itself.
                Err(error) if is_damage(&error) => {
                    problems.push(error.to_string());
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        problems
    };
    problems.retain(|problem: &String| problem != "ok");
    Ok((connection, problems))
}

/// The chats a list leaves out, and those it shows without a detail.
fn damaged_threads(connection: &Connection) -> CoreResult<Vec<DamagedChat>> {
    const COLUMNS: [&str; 20] = [
        "id",
        "title",
        "parent_id",
        "archived",
        "agent",
        "provider",
        "model",
        "created_at",
        "updated_at",
        "revert_sequence",
        "revert_snapshot",
        "revert_base_snapshot",
        "ultracode",
        "is_subagent",
        "fork_origin_json",
        "schedule_json",
        "directory",
        "revert_unrestored_json",
        "engine_json",
        "pinned",
    ];
    // An older version's database has fewer columns: each missing one reads
    // as this version would add it.
    let mut selected = Vec::with_capacity(COLUMNS.len());
    for column in COLUMNS {
        selected.push(if has_column(connection, "threads", column)? {
            column.to_owned()
        } else if ["ultracode", "is_subagent", "pinned"].contains(&column) {
            "0".into()
        } else {
            "NULL".into()
        });
    }
    let sql = format!("SELECT {} FROM threads ORDER BY id", selected.join(","));
    let mut damaged = thread_rows(connection, &sql, [])?
        .into_iter()
        .filter_map(Result::err)
        .map(|row| DamagedChat {
            id: row.id,
            reason: row.reason,
        })
        .collect::<Vec<_>>();
    // A chat with one time left is shown by that one.
    let mut statement = connection
        .prepare("SELECT id,created_at,updated_at FROM threads ORDER BY id")
        .map_err(storage)?;
    let mut rows = statement.query([]).map_err(storage)?;
    while let Some(row) = rows.next().map_err(storage)? {
        let id = stored_text(row, 0)?;
        let unreadable =
            |column| -> CoreResult<bool> { Ok(parse_time(&stored_text(row, column)?).is_err()) };
        if (unreadable(1)? || unreadable(2)?) && !damaged.iter().any(|chat| chat.id == id) {
            damaged.push(DamagedChat {
                id,
                reason: "one of its times cannot be read".into(),
            });
        }
    }
    for (column, reason) in [
        (
            "schedule_json",
            "the schedule that started it cannot be read",
        ),
        (
            "fork_origin_json",
            "the chat it was forked from cannot be read",
        ),
    ] {
        if !has_column(connection, "threads", column)? {
            continue;
        }
        let mut statement = connection
            .prepare(&format!(
                "SELECT id FROM threads WHERE {column} IS NOT NULL AND NOT json_valid({column}) ORDER BY id"
            ))
            .map_err(storage)?;
        let mut rows = statement.query([]).map_err(storage)?;
        while let Some(row) = rows.next().map_err(storage)? {
            let id = stored_text(row, 0)?;
            if !damaged.iter().any(|chat| chat.id == id) {
                damaged.push(DamagedChat {
                    id,
                    reason: reason.into(),
                });
            }
        }
    }
    Ok(damaged)
}

/// Rewrites the database at `path` without the space deleted rows left, and
/// folds its write-ahead log in. It needs as much free disk as the database
/// takes, and waits a few seconds for a server that is writing.
pub fn vacuum_database(path: &Path) -> CoreResult<DatabaseVacuum> {
    existing(path)?;
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(storage)?;
    connection
        .busy_timeout(Duration::from_secs(10))
        .map_err(storage)?;
    let total = || file_size(path).saturating_add(wal_size(path));
    let before_bytes = total();
    // Rebuilding a damaged file can lose what is still readable in it.
    let found: String = connection
        .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
        .or_else(|error| {
            if is_damage(&error) {
                Ok(error.to_string())
            } else {
                Err(storage(error))
            }
        })?;
    if found != "ok" {
        return Err(CoreError::Conflict(format!(
            "{} is damaged and was left as it is: {found}",
            path.display()
        )));
    }
    connection.execute_batch("VACUUM").map_err(|error| {
        if matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ) {
            CoreError::Conflict(format!(
                "{} is in use; try again when no turn is running",
                path.display()
            ))
        } else {
            storage(error)
        }
    })?;
    // The first column says whether another connection held it up.
    let held: i64 = connection
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
        .map_err(storage)?;
    let after_bytes = total();
    Ok(DatabaseVacuum {
        path: path.to_owned(),
        before_bytes,
        after_bytes,
        reclaimed_bytes: before_bytes.saturating_sub(after_bytes),
        checkpointed: held == 0,
    })
}
