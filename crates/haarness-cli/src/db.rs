//! `pengby db`: a look at the database that holds a project's chats, and its
//! upkeep. It opens the file itself, so it also works on one a server cannot
//! start with.
use std::{fmt::Write as _, path::Path};

use anyhow::Result;
use clap::Subcommand;
use haarness_store::{DatabaseCheck, DatabaseStatus, DatabaseVacuum};

/// How many damaged chats `check` names before it only counts the rest.
const NAMED_CHATS: usize = 20;

#[derive(Subcommand)]
pub enum DbCommand {
    /// Show the size of this project's chat database and what it holds.
    Status {
        /// Print the size and the counts as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Look for damage: in the file, between its records and in each chat.
    /// Changes nothing, and fails when it finds any.
    Check {
        /// Print what was found as JSON, with every damaged chat named.
        #[arg(long)]
        json: bool,
    },
    /// Give back the disk space deleted chats left. Needs as much free space
    /// as the database takes; safe while Pengby runs.
    Vacuum {
        /// Print the size before and after as JSON.
        #[arg(long)]
        json: bool,
    },
}

pub fn run(database: &Path, registered: bool, command: &DbCommand) -> Result<()> {
    if !database.is_file() {
        anyhow::bail!(
            "{}",
            if registered {
                "This project has no chats yet, so there is no database to look at."
            } else {
                "This folder is not a Pengby project yet, so it has no chat database. Name one with --workspace."
            }
        );
    }
    match command {
        DbCommand::Status { json } => {
            let status = haarness_store::database_status(database)
                .map_err(super::management::plain_error)?;
            print(*json, &status, status_text)
        }
        DbCommand::Check { json } => {
            let check =
                haarness_store::check_database(database).map_err(super::management::plain_error)?;
            print(*json, &check, check_text)?;
            anyhow::ensure!(check.ok, "The chat database is damaged.");
            Ok(())
        }
        DbCommand::Vacuum { json } => {
            let vacuum = haarness_store::vacuum_database(database)
                .map_err(super::management::plain_error)?;
            print(*json, &vacuum, vacuum_text)
        }
    }
}

fn print<T: serde::Serialize>(json: bool, value: &T, text: impl Fn(&T) -> String) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        print!("{}", text(value));
    }
    Ok(())
}

fn status_text(status: &DatabaseStatus) -> String {
    let mut text = format!(
        "{}\nSize: {}",
        status.path.display(),
        size(status.size_bytes)
    );
    if status.wal_bytes > 0 {
        let _ = write!(
            text,
            ", and {} not written back yet",
            size(status.wal_bytes)
        );
    }
    let _ = writeln!(
        text,
        "\nUnused: {}\nChats: {} ({} archived, {} pinned, {} by subagents)\nTurns: {}\nMessages and tool results: {}\nSchema: {}",
        size(status.reclaimable_bytes),
        status.threads,
        status.archived_threads,
        status.pinned_threads,
        status.subagent_threads,
        status.turns,
        status.items,
        status.schema_version,
    );
    text
}

fn check_text(check: &DatabaseCheck) -> String {
    let mut text = format!("{}\n", check.path.display());
    if check.ok {
        text.push_str("No damage found.\n");
        return text;
    }
    for problem in &check.problems {
        let _ = writeln!(text, "File: {problem}");
    }
    if check.orphaned_rows > 0 {
        let _ = writeln!(
            text,
            "{} {} to a chat or turn that is gone.",
            check.orphaned_rows,
            if check.orphaned_rows == 1 {
                "record belongs"
            } else {
                "records belong"
            }
        );
    }
    if check.damaged_items > 0 {
        let _ = writeln!(
            text,
            "{} {} be read.",
            check.damaged_items,
            if check.damaged_items == 1 {
                "message cannot"
            } else {
                "messages cannot"
            }
        );
    }
    for chat in check.damaged_chats.iter().take(NAMED_CHATS) {
        let _ = writeln!(text, "Chat {}: {}", chat.id, chat.reason);
    }
    let more = check.damaged_chats.len().saturating_sub(NAMED_CHATS);
    if more > 0 {
        let _ = writeln!(text, "{more} more damaged chats (--json names all).");
    }
    if check.problems.is_empty() {
        text.push_str("Pengby leaves out what it cannot read and opens the rest.\n");
    }
    text
}

fn vacuum_text(vacuum: &DatabaseVacuum) -> String {
    let mut text = format!(
        "{}\nReclaimed {}: {} before, {} now.\n",
        vacuum.path.display(),
        size(vacuum.reclaimed_bytes),
        size(vacuum.before_bytes),
        size(vacuum.after_bytes),
    );
    if !vacuum.checkpointed {
        text.push_str(
            "A running Pengby is reading the database; the rest is given back when it is done.\n",
        );
    }
    text
}

/// `bytes` in the largest unit it fills.
#[allow(clippy::cast_precision_loss)]
fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_core::ThreadRepository as _;
    use haarness_protocol::CreateThreadRequest;

    #[test]
    fn sizes_read_in_the_largest_unit_they_fill() {
        assert_eq!(size(0), "0 bytes");
        assert_eq!(size(1023), "1023 bytes");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(size(3 << 40), "3.0 TB");
    }

    #[tokio::test]
    async fn a_damaged_chat_is_named_and_fails_the_check_alone() {
        let root = std::env::temp_dir().join(format!("haarness-db-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("haarness.db");
        for registered in [true, false] {
            let error = run(&path, registered, &DbCommand::Status { json: false }).unwrap_err();
            assert_eq!(
                error.to_string().contains("--workspace"),
                !registered,
                "{error}"
            );
        }
        let store = haarness_store::SqliteStore::open(&path).unwrap();
        let kept = store
            .create_thread(CreateThreadRequest::default())
            .await
            .unwrap();
        let broken = store
            .create_thread(CreateThreadRequest::default())
            .await
            .unwrap();
        run(&path, true, &DbCommand::Check { json: false }).unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE threads SET engine_json='{' WHERE id=?1",
                [broken.id.to_string()],
            )
            .unwrap();
        let check = haarness_store::check_database(&path).unwrap();
        let text = check_text(&check);
        assert!(text.contains(&format!("Chat {}: ", broken.id)), "{text}");
        assert!(!text.contains(&kept.id.to_string()), "{text}");
        assert!(run(&path, true, &DbCommand::Check { json: true }).is_err());
        run(&path, true, &DbCommand::Vacuum { json: false }).unwrap();
        let status = haarness_store::database_status(&path).unwrap();
        assert_eq!(status.threads, 2);
        assert!(status_text(&status).contains("Chats: 2 (0 archived, 0 pinned, 0 by subagents)"));
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}
