//! Putting a finished file in its place.

use std::{fs, io, path::Path, time::Duration};

/// How long to wait before each further try of [`replace_file`]: a quarter of
/// a second in all.
const PAUSES: [Duration; 5] = [
    Duration::from_millis(10),
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
    Duration::from_millis(100),
];

/// Moves `from` to `to`, over a file already there. On Windows a virus
/// scanner or the search indexer opens a file for a moment right after it was
/// written, and a rename of it, or over it, is refused meanwhile: it is tried
/// again for a quarter of a second before the refusal counts.
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    let replace = || fs::rename(from, to);
    if cfg!(windows) {
        retry_transient_replace(replace, std::thread::sleep)
    } else {
        replace()
    }
}

/// Runs `replace` again, after a `pause`, for as long as Windows says that
/// another program has the file open.
fn retry_transient_replace(
    mut replace: impl FnMut() -> io::Result<()>,
    mut pause: impl FnMut(Duration),
) -> io::Result<()> {
    for wait in PAUSES {
        match replace() {
            Err(error) if held_open(&error) => pause(wait),
            result => return result,
        }
    }
    replace()
}

/// `ERROR_ACCESS_DENIED` and `ERROR_SHARING_VIOLATION`, which is what a
/// rename gets for a file another program has open.
fn held_open(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32))
}

#[cfg(test)]
mod tests {
    use super::{PAUSES, replace_file, retry_transient_replace};
    use std::{fs, io, time::Duration};

    /// Runs a replace that fails with each of `errors` in turn, then works:
    /// what it came to, how often it was tried, and the waits between.
    fn tried(errors: &[i32]) -> (io::Result<()>, usize, Vec<Duration>) {
        let mut tries = 0;
        let mut waits = Vec::new();
        let result = retry_transient_replace(
            || {
                tries += 1;
                errors
                    .get(tries - 1)
                    .map_or(Ok(()), |code| Err(io::Error::from_raw_os_error(*code)))
            },
            |wait| waits.push(wait),
        );
        (result, tries, waits)
    }

    #[test]
    fn a_file_held_open_for_a_moment_is_replaced_once_it_is_free() {
        let (result, tries, waits) = tried(&[5, 32, 5]);
        assert!(result.is_ok());
        assert_eq!(tries, 4);
        assert_eq!(waits, PAUSES[..3]);
        let (result, tries, waits) = tried(&[]);
        assert!(result.is_ok() && tries == 1 && waits.is_empty());
    }

    #[test]
    fn any_other_failure_counts_at_once() {
        let (result, tries, waits) = tried(&[2]);
        assert_eq!(result.unwrap_err().raw_os_error(), Some(2));
        assert!(tries == 1 && waits.is_empty());
        // Also one that comes after a file was held open.
        let (result, tries, waits) = tried(&[32, 2]);
        assert_eq!(result.unwrap_err().raw_os_error(), Some(2));
        assert!(tries == 2 && waits.len() == 1);
    }

    #[test]
    fn a_file_that_stays_open_fails_after_a_quarter_of_a_second() {
        let (result, tries, waits) = tried(&[32; 20]);
        assert_eq!(result.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(tries, PAUSES.len() + 1);
        assert_eq!(waits, PAUSES);
        assert_eq!(waits.iter().sum::<Duration>(), Duration::from_millis(250));
    }

    #[test]
    fn a_file_takes_the_place_of_the_one_there() {
        let folder =
            std::env::temp_dir().join(format!("haarness-replace-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&folder).unwrap();
        let (from, to) = (folder.join("new"), folder.join("kept"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        replace_file(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        assert!(!from.exists());
        assert!(replace_file(&from, &to).is_err());
        fs::remove_dir_all(folder).unwrap();
    }
}
