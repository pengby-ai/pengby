//! Which part of Pengby each recorded turn was started from.
use std::path::{Path, PathBuf};

/// What each turn in the history under `data` was started from, oldest first.
pub fn stored(data: &Path) -> Vec<String> {
    fn databases(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).expect("read the data folder") {
            let path = entry.expect("data folder entry").path();
            if path.is_dir() {
                databases(&path, found);
            } else if path.file_name().is_some_and(|name| name == "haarness.db") {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    databases(data, &mut found);
    found
        .iter()
        .flat_map(|path| {
            let history = rusqlite::Connection::open(path).expect("open the history");
            let mut turns = history
                .prepare("SELECT COALESCE(client_surface,'none') FROM turns ORDER BY created_at")
                .expect("read turns");
            let rows = turns
                .query_map([], |row| row.get(0))
                .expect("read surfaces");
            rows.map(|row| row.expect("a turn's surface"))
                .collect::<Vec<String>>()
        })
        .collect()
}
