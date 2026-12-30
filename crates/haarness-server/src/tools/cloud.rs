//! Files a cloud drive (iCloud Drive, OneDrive, Dropbox) keeps elsewhere.
//!
//! To free space such a drive leaves only a file's name and size on the
//! computer and fetches the rest when something reads it. That read waits
//! inside the system for as long as the download takes, which offline is
//! forever, and nothing can call it off. So the wait happens on a thread of
//! its own, a tool waits for it only so long, and the download goes on
//! behind it for the next read to find done.

use haarness_core::{CoreError, CoreResult};
use std::collections::HashMap;
use std::fs::Metadata;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// How long a tool waits for a file to arrive.
const ARRIVES_WITHIN: Duration = Duration::from_secs(15);

/// A file that did not arrive in time, inside an [`io::Error`].
/// [`super::io_error`] gives it its words.
#[derive(Debug)]
pub(super) struct NotArrived;

impl std::fmt::Display for NotArrived {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("still on its way from the cloud")
    }
}

impl std::error::Error for NotArrived {}

/// The refusal of a file that did not arrive, which the call named `named`.
pub(super) fn not_arrived(named: &str) -> CoreError {
    CoreError::Tool(format!(
        "{named} is kept in cloud storage and did not reach this computer within {} seconds. Its download goes on, so try again in a little while; if it still does not arrive, ask the person to check that the cloud drive is online and to download the file there",
        ARRIVES_WITHIN.as_secs()
    ))
}

/// Whether the system says a file's contents are elsewhere.
#[cfg(target_os = "macos")]
fn elsewhere(metadata: &Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as _;
    // `SF_DATALESS` of `sys/stat.h`.
    metadata.is_file() && metadata.st_flags() & 0x4000_0000 != 0
}

#[cfg(windows)]
fn elsewhere(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    // `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`.
    metadata.is_file() && metadata.file_attributes() & 0x0040_0000 != 0
}

#[cfg(not(any(target_os = "macos", windows)))]
fn elsewhere(_: &Metadata) -> bool {
    false
}

/// Waits until the contents of `path` are on this computer, if a cloud drive
/// keeps them elsewhere; an [`io::Error`] holding [`NotArrived`] when that
/// takes too long. Any other file, and a path with nothing at it, passes at
/// once.
pub(super) async fn arrived(path: &Path) -> io::Result<()> {
    let placeholder = tokio::fs::metadata(path)
        .await
        .is_ok_and(|metadata| elsewhere(&metadata));
    if placeholder {
        wait_for(path, ARRIVES_WITHIN, fetch).await
    } else {
        Ok(())
    }
}

/// [`arrived`] for a tool call, which Stop ends.
pub(super) async fn arrived_for(
    path: &Path,
    named: &str,
    cancel: &CancellationToken,
) -> CoreResult<()> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(CoreError::Cancelled),
        arrived = arrived(path) => {
            arrived.map_err(|error| super::io_error(named, path, &error))
        }
    }
}

/// Reads a file only to have its drive bring it here. The first bytes bring
/// all of it from most; from others it takes reading on.
fn fetch(path: &Path) -> io::Result<()> {
    let mut file = std::fs::File::open(path)?;
    let mut chunk = vec![0_u8; 64 * 1024];
    while file.read(&mut chunk)? > 0 && elsewhere(&file.metadata()?) {}
    Ok(())
}

/// How a download that is under way ended, once it has.
type Outcome = watch::Receiver<Option<Result<(), (io::ErrorKind, String)>>>;

/// The downloads under way: a file asked for again joins its own instead of
/// starting one more thread that may wait forever.
static UNDER_WAY: LazyLock<Mutex<HashMap<PathBuf, Outcome>>> = LazyLock::new(Mutex::default);

async fn wait_for(
    path: &Path,
    limit: Duration,
    fetch: impl FnOnce(&Path) -> io::Result<()> + Send + 'static,
) -> io::Result<()> {
    let mut outcome = {
        let mut under_way = UNDER_WAY.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(outcome) = under_way.get(path) {
            outcome.clone()
        } else {
            let (done, outcome) = watch::channel(None);
            let path = path.to_path_buf();
            let name = path.clone();
            // Not one of the runtime's threads, which it waits for when it
            // shuts down.
            std::thread::Builder::new()
                .name("cloud-file".into())
                .spawn(move || {
                    let fetched = fetch(&path).map_err(|error| (error.kind(), error.to_string()));
                    UNDER_WAY
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&path);
                    let _ = done.send(Some(fetched));
                })?;
            under_way.insert(name, outcome.clone());
            outcome
        }
    };
    let ended = tokio::time::timeout(limit, outcome.wait_for(Option::is_some)).await;
    match ended {
        Ok(Ok(fetched)) => match &*fetched {
            Some(Err((kind, message))) => Err(io::Error::new(*kind, message.clone())),
            _ => Ok(()),
        },
        Ok(Err(_)) => Err(io::Error::other("the download ended without a result")),
        Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, NotArrived)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn somewhere() -> PathBuf {
        std::env::temp_dir().join(format!("haarness-cloud-{}.txt", uuid::Uuid::now_v7()))
    }

    #[tokio::test]
    async fn a_file_on_this_computer_is_not_waited_for() {
        let path = somewhere();
        arrived(&path).await.expect("nothing there is no download");
        std::fs::write(&path, "here").unwrap();
        assert!(!elsewhere(&std::fs::metadata(&path).unwrap()));
        arrived(&path).await.unwrap();
        fetch(&path).unwrap();
        std::fs::remove_file(path).unwrap();
    }

    /// A download that hangs ends the wait in time, a second call waits for
    /// the same one, and what it ends with reaches whoever still waits.
    #[tokio::test]
    async fn a_download_that_hangs_is_waited_for_only_so_long_and_only_once() {
        let path = somewhere();
        let started = Arc::new(AtomicUsize::new(0));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let first = {
            let started = started.clone();
            move |_: &Path| {
                started.fetch_add(1, Ordering::SeqCst);
                let _ = held.recv();
                Ok(())
            }
        };
        let limit = Duration::from_millis(50);
        let error = wait_for(&path, limit, first).await.unwrap_err();
        assert!(
            error
                .get_ref()
                .is_some_and(<dyn std::error::Error + Send + Sync>::is::<NotArrived>)
        );
        let words = super::super::io_error("notes.txt", &path, &error).to_string();
        assert!(
            words.contains("notes.txt is kept in cloud storage and did not reach this computer within 15 seconds"),
            "{words}"
        );
        let again = {
            let started = started.clone();
            move |_: &Path| {
                started.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        };
        let joined = wait_for(&path, Duration::from_secs(20), again);
        let (joined, ()) = tokio::join!(joined, async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            release.send(()).unwrap();
        });
        joined.unwrap();
        assert_eq!(started.load(Ordering::SeqCst), 1);
        // Done, so the next one starts anew, and its failure is told.
        let offline = |_: &Path| Err(io::Error::new(io::ErrorKind::NetworkDown, "offline"));
        let error = wait_for(&path, Duration::from_secs(20), offline)
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NetworkDown);
    }
}
