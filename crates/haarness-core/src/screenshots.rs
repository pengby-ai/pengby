//! Pictures of a screen that a tool took, kept beside a chat's other attachments. Every action looks again, so they add
//! up: a project keeps the newest [`KEPT`] of each family for [`KEPT_FOR`]. A transcript row whose picture went shows
//! none, and the model hears that it was left out.

use crate::{CoreError, CoreResult};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncWriteExt as _;

const KEPT: usize = 200;
const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Saves a picture in a folder `<family>-<id>` of its own and returns its path. Only this user can read it, and Git
/// leaves it out.
///
/// # Errors
/// When it cannot be written.
pub async fn save(
    workspace: &Path,
    family: &str,
    extension: &str,
    bytes: &[u8],
) -> CoreResult<String> {
    let failed = |error: std::io::Error| {
        CoreError::Tool(format!("The screenshot could not be saved: {error}."))
    };
    let root = workspace.join(".haarness-chat-attachments");
    tokio::fs::create_dir_all(&root).await.map_err(failed)?;
    let ignore = root.join(".gitignore");
    if tokio::fs::metadata(&ignore).await.is_err() {
        let _ = tokio::fs::write(&ignore, "*\n").await;
    }
    let directory = root.join(format!("{family}-{}", uuid::Uuid::now_v7()));
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(failed)?;
    let path = directory.join(format!("screen.{extension}"));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&path).await.map_err(failed)?;
    file.write_all(bytes).await.map_err(failed)?;
    file.flush().await.map_err(failed)?;
    let prefix = format!("{family}-");
    tokio::task::spawn_blocking(move || prune(&root, &prefix, KEPT, KEPT_FOR));
    Ok(path.to_string_lossy().into_owned())
}

/// Removes the folders named `<prefix><id>` beyond the newest `keep`, and those older than `age`.
fn prune(root: &Path, prefix: &str, keep: usize, age: Duration) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut shots: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    shots.sort_by(|a, b| b.0.cmp(&a.0));
    let now = std::time::SystemTime::now();
    for (index, (modified, path)) in shots.iter().enumerate() {
        let old = now
            .duration_since(*modified)
            .is_ok_and(|elapsed| elapsed > age);
        if index >= keep || old {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("haarness-shots-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn a_picture_is_kept_out_of_git_and_away_from_other_users() {
        let root = Folder::new();
        let path = save(root.path(), "phone", "png", b"picture").await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"picture");
        let folder = root.path().join(".haarness-chat-attachments");
        assert!(Path::new(&path).starts_with(&folder) && path.ends_with("screen.png"));
        assert_eq!(
            std::fs::read_to_string(folder.join(".gitignore")).unwrap(),
            "*\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn old_and_surplus_screenshots_are_removed() {
        let root = Folder::new();
        for index in 0..5 {
            let folder = root.path().join(format!("mac-{index}"));
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("screen.jpg"), b"x").unwrap();
            std::thread::sleep(Duration::from_millis(15));
        }
        std::fs::create_dir(root.path().join("photo-1")).unwrap();
        prune(root.path(), "mac-", 3, Duration::from_secs(3600));
        let mut left: Vec<String> = std::fs::read_dir(root.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        // The three newest screenshots stay, and other attachments are never touched.
        assert_eq!(left, ["mac-2", "mac-3", "mac-4", "photo-1"]);
        prune(root.path(), "mac-", 3, Duration::ZERO);
        assert!(!root.path().join("mac-4").exists());
        assert!(root.path().join("photo-1").exists());
    }
}
