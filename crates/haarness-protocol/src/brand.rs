//! Pengby's names, beside the ones it had as Haarness.
//!
//! The product was called Haarness first. What a person set up then goes on
//! working: their environment variables, folders, project files and saved
//! sign-ins, and the programs of either name that talk to each other. A new
//! name is what Pengby writes and shows; the former one is always read too.
//! Nothing here moves or rewrites a file.
use std::{
    env::VarError,
    ffi::OsString,
    path::{Path, PathBuf},
};

/// What the product's variables start with (`PENGBY_DATA_DIR`).
pub const ENV_PREFIX: &str = "PENGBY_";
/// What they started with before (`HAARNESS_DATA_DIR`); still read.
pub const FORMER_ENV_PREFIX: &str = "HAARNESS_";

/// The command's name, and the name of its folders (`~/.config/pengby`).
pub const COMMAND: &str = "pengby";
/// The former one: a command that still works, folders that are still used.
pub const FORMER_COMMAND: &str = "haarness";

/// A project's own folder.
pub const PROJECT_FOLDER: &str = ".pengby";
/// The former one, read as well.
pub const FORMER_PROJECT_FOLDER: &str = ".haarness";

/// The project folders of both names, the one that decides last.
pub const PROJECT_FOLDERS: [&str; 2] = [FORMER_PROJECT_FOLDER, PROJECT_FOLDER];

/// The settings files Pengby reads in one folder, in the order they apply:
/// what a later one says replaces what an earlier one said.
pub const SETTINGS_FILES: [&str; 4] = [
    "haarness.jsonc",
    "haarness.json",
    "pengby.jsonc",
    "pengby.json",
];

/// The production Cloud's address.
pub const CLOUD_URL: &str = "https://pengby.com";
/// The hosts that are one and the same production Cloud.
pub const CLOUD_HOSTS: [&str; 2] = ["pengby.com", "haarness.ai"];

/// The former name of the variable `name` (`HAARNESS_DATA_DIR` for
/// `PENGBY_DATA_DIR`), if it is one of Pengby's.
#[must_use]
pub fn former_env_name(name: &str) -> Option<String> {
    name.strip_prefix(ENV_PREFIX)
        .map(|rest| format!("{FORMER_ENV_PREFIX}{rest}"))
}

/// `name` and its former name, for taking a variable out of an environment.
#[must_use]
pub fn env_names(name: &str) -> Vec<String> {
    std::iter::once(name.to_owned())
        .chain(former_env_name(name))
        .collect()
}

/// `value` under `name` and its former name, for the environment of a program
/// that may know either: a hook, a plugin, another version of Pengby.
#[must_use]
pub fn env_pairs<V: Clone>(name: &str, value: V) -> Vec<(String, V)> {
    env_names(name)
        .into_iter()
        .map(|name| (name, value.clone()))
        .collect()
}

/// The variable `name` as `read` finds it, or its former name's value where
/// it is unset or blank.
pub fn env_from(read: impl Fn(&str) -> Option<OsString>, name: &str) -> Option<OsString> {
    let current = read(name);
    if current.as_ref().is_some_and(|value| !value.is_empty()) {
        return current;
    }
    former_env_name(name)
        .and_then(|former| read(&former))
        .filter(|value| current.is_none() || !value.is_empty())
        .or(current)
}

/// [`env_from`] this process's environment.
#[must_use]
pub fn env_os(name: &str) -> Option<OsString> {
    env_from(|name| std::env::var_os(name), name)
}

/// [`env_os`] as text, as [`std::env::var`] gives it.
pub fn env(name: &str) -> Result<String, VarError> {
    env_os(name)
        .ok_or(VarError::NotPresent)?
        .into_string()
        .map_err(VarError::NotUnicode)
}

/// Whether the switch `name` is on under either of its names. For a switch
/// that takes something away: one name saying so is enough, so a value the
/// other name was given elsewhere never turns it back off.
#[must_use]
pub fn env_switch(name: &str) -> bool {
    env_switch_from(&|name| std::env::var_os(name), name)
}

/// [`env_switch`] for an environment.
pub fn env_switch_from(read: &dyn Fn(&str) -> Option<OsString>, name: &str) -> bool {
    env_names(name).iter().any(|name| {
        read(name).is_some_and(|value| {
            !matches!(
                value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "no" | "off" | "n" | "f"
            )
        })
    })
}

/// Pengby's folder in `base` (`~/.config`, `$XDG_DATA_HOME`): `pengby`, or the
/// `haarness` one an earlier install keeps its files in, so that both names
/// lead to the same database, locks and sign-ins. `pengby` decides once it
/// holds something of its own; one that is empty, or only links to the former
/// folder, does not.
#[must_use]
pub fn app_folder(base: &Path) -> PathBuf {
    kept_folder(base, COMMAND, FORMER_COMMAND)
}

/// [`app_folder`] for a folder of another name.
#[must_use]
pub fn kept_folder(base: &Path, name: &str, former: &str) -> PathBuf {
    adopted(base.join(name), base.join(former))
}

/// `current`, or `former` where that is the folder in use (see
/// [`app_folder`]).
#[must_use]
pub fn adopted(current: PathBuf, former: PathBuf) -> PathBuf {
    if former.is_dir() && !holds_its_own(&current, &former) {
        former
    } else {
        current
    }
}

/// Whether `current` is a folder with something in it that is not `former`
/// under another name. One that cannot be read counts as holding something.
fn holds_its_own(current: &Path, former: &Path) -> bool {
    if !current.exists() {
        return false;
    }
    if let (Ok(current), Ok(former)) = (current.canonicalize(), former.canonicalize())
        && current == former
    {
        return false;
    }
    std::fs::read_dir(current).map_or(true, |mut entries| entries.next().is_some())
}

/// The folder beside `folder` that has its other name (`haarness` beside
/// `pengby`, and the other way round), whether it exists or not. What guards
/// one of them guards both: either may be a link to the other.
#[must_use]
pub fn other_name(folder: &Path) -> Option<PathBuf> {
    let name = folder.file_name()?.to_str()?;
    let other = if let Some(rest) = name.strip_prefix(COMMAND) {
        format!("{FORMER_COMMAND}{rest}")
    } else {
        format!("{COMMAND}{}", name.strip_prefix(FORMER_COMMAND)?)
    };
    Some(folder.with_file_name(other))
}

/// The folder in `directory` that Pengby writes a project's own files to:
/// `.pengby`, or the `.haarness` a project already has.
#[must_use]
pub fn project_folder(directory: &Path) -> PathBuf {
    let current = directory.join(PROJECT_FOLDER);
    let former = directory.join(FORMER_PROJECT_FOLDER);
    if !current.exists() && former.is_dir() {
        former
    } else {
        current
    }
}

/// `path` as it is under the other name of the folder of ours it is in
/// (`~/.config/haarness/auth.json` for `~/.config/pengby/auth.json`).
#[must_use]
pub fn under_other_name(path: &Path) -> Option<PathBuf> {
    path.ancestors().skip(1).find_map(|folder| {
        let name = folder.file_name()?.to_str()?;
        if !matches!(
            name,
            "pengby" | "haarness" | "pengby-cloud" | "haarness-cloud"
        ) {
            return None;
        }
        Some(other_name(folder)?.join(path.strip_prefix(folder).ok()?))
    })
}

/// The project folders of `directory`, the one new files go to first.
#[must_use]
pub fn project_folders(directory: &Path) -> [PathBuf; 2] {
    let first = project_folder(directory);
    let second = directory.join(if first.ends_with(PROJECT_FOLDER) {
        FORMER_PROJECT_FOLDER
    } else {
        PROJECT_FOLDER
    });
    [first, second]
}

/// The settings a Cloud session leaves in the project in `directory`, in the
/// order they apply.
#[must_use]
pub fn cloud_settings(directory: &Path) -> Vec<PathBuf> {
    PROJECT_FOLDERS
        .iter()
        .flat_map(|folder| {
            ["haarness.json", "pengby.json"]
                .map(|name| directory.join(folder).join("cloud").join(name))
        })
        .collect()
}

/// The file `name` of the project in `directory`: where it is, in the folder
/// of either name, else where [`project_folder`] would put it.
#[must_use]
pub fn project_file(directory: &Path, name: &str) -> PathBuf {
    [PROJECT_FOLDER, FORMER_PROJECT_FOLDER]
        .into_iter()
        .map(|folder| directory.join(folder).join(name))
        .find(|path| path.symlink_metadata().is_ok())
        .unwrap_or_else(|| project_folder(directory).join(name))
}

/// The settings file to write in `directory`: the one of [`SETTINGS_FILES`]
/// that decides there, else a new `pengby.json`. A link decides also while
/// what it leads to is not there yet (dotfiles kept elsewhere).
#[must_use]
pub fn settings_file(directory: &Path) -> PathBuf {
    SETTINGS_FILES
        .into_iter()
        .rev()
        .map(|name| directory.join(name))
        .find(|path| path.symlink_metadata().is_ok())
        .unwrap_or_else(|| directory.join("pengby.json"))
}

/// The request headers Pengby's programs send each other, each under its new
/// and its former name. The program at the other end may be of either version
/// and know one name only, so both are sent, and either one counts.
pub mod headers {
    /// Confines a request to one published chat.
    pub const REMOTE_THREAD: [&str; 2] = ["x-pengby-remote-thread", "x-haarness-remote-thread"];
    /// Marks a request a front admitted without credentials.
    pub const ANONYMOUS: [&str; 2] = ["x-pengby-anonymous", "x-haarness-anonymous"];
    /// A forwarder's word for who sent the request.
    pub const SENDER: [&str; 2] = ["x-pengby-sender", "x-haarness-sender"];
    /// The key that vouches for [`SENDER`].
    pub const FORWARDER: [&str; 2] = ["x-pengby-forwarder", "x-haarness-forwarder"];
    /// Marks an answer to a request whose sender could not be found.
    pub const UNKNOWN_SENDER: [&str; 2] = ["x-pengby-unknown-sender", "x-haarness-unknown-sender"];
    /// The workspace a marketplace request is for.
    pub const WORKSPACE: [&str; 2] = ["x-pengby-workspace", "x-haarness-workspace"];
    /// The part of Pengby a request comes from (see
    /// [`crate::ClientSurface`]).
    pub const SURFACE: [&str; 2] = ["x-pengby-surface", "x-haarness-surface"];
    /// The relay features a connector understands.
    pub const RELAY_FEATURES: [&str; 2] = ["x-pengby-relay-features", "x-haarness-relay-features"];
}

/// `text`, in lowercase, with the product's former name replaced by its name:
/// for reading a message that may be stored, or come from another version.
#[must_use]
pub fn in_current_words(text: &str) -> String {
    text.replace(FORMER_COMMAND, COMMAND)
}

/// What a server calls itself at `/v1/info`. It stays the former name: a
/// program that knows no other would refuse the server.
pub const SERVER_NAME: &str = FORMER_COMMAND;

/// Whether a server that calls itself `name` is one of ours.
#[must_use]
pub fn is_own_server(name: &str) -> bool {
    name == COMMAND || name == FORMER_COMMAND
}

/// Whether `host` is the production Cloud, under either of its names.
#[must_use]
pub fn is_cloud_host(host: &str) -> bool {
    CLOUD_HOSTS
        .iter()
        .any(|known| host.eq_ignore_ascii_case(known))
}

/// Whether `left` and `right` are the same Cloud service: the same address,
/// or the production one under its two names.
#[must_use]
pub fn same_cloud(left: &url::Url, right: &url::Url) -> bool {
    left == right || (is_production_cloud(left) && is_production_cloud(right))
}

/// Whether `url` is the production Cloud's address, under either name.
#[must_use]
pub fn is_production_cloud(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.path() == "/"
        && url.host_str().is_some_and(is_cloud_host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("brand-{name}-{}", uuid::Uuid::now_v7()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_variable_is_read_under_its_former_name_where_the_new_one_says_nothing() {
        let read = |pairs: &'static [(&str, &str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        for (pairs, expected) in [
            (&[][..], None),
            (&[("HAARNESS_DATA_DIR", "/old")], Some("/old")),
            (&[("PENGBY_DATA_DIR", "/new")], Some("/new")),
            (
                &[("PENGBY_DATA_DIR", "/new"), ("HAARNESS_DATA_DIR", "/old")],
                Some("/new"),
            ),
            (
                &[("PENGBY_DATA_DIR", ""), ("HAARNESS_DATA_DIR", "/old")],
                Some("/old"),
            ),
            (&[("PENGBY_DATA_DIR", "")], Some("")),
            (&[("HAARNESS_DATA_DIR", "")], Some("")),
        ] {
            assert_eq!(
                env_from(read(pairs), "PENGBY_DATA_DIR"),
                expected.map(OsString::from),
                "{pairs:?}"
            );
        }
        // Only Pengby's own variables have a former name.
        assert_eq!(former_env_name("PATH"), None);
        assert_eq!(env_names("PATH"), ["PATH"]);
        assert_eq!(
            env_pairs("PENGBY_SESSION_ID", "1"),
            [
                ("PENGBY_SESSION_ID".to_owned(), "1"),
                ("HAARNESS_SESSION_ID".to_owned(), "1")
            ]
        );
    }

    #[test]
    fn a_switch_that_takes_away_is_on_when_either_name_says_so() {
        let on = |pairs: &[(&str, &str)]| {
            env_switch_from(
                &|name| {
                    pairs
                        .iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| OsString::from(value))
                },
                "PENGBY_DISABLE_PROJECT_CONFIG",
            )
        };
        assert!(!on(&[]));
        assert!(on(&[("HAARNESS_DISABLE_PROJECT_CONFIG", "1")]));
        assert!(on(&[("PENGBY_DISABLE_PROJECT_CONFIG", "true")]));
        assert!(on(&[
            ("PENGBY_DISABLE_PROJECT_CONFIG", "0"),
            ("HAARNESS_DISABLE_PROJECT_CONFIG", "1")
        ]));
        assert!(on(&[
            ("PENGBY_DISABLE_PROJECT_CONFIG", "1"),
            ("HAARNESS_DISABLE_PROJECT_CONFIG", "0")
        ]));
        assert!(!on(&[
            ("PENGBY_DISABLE_PROJECT_CONFIG", "0"),
            ("HAARNESS_DISABLE_PROJECT_CONFIG", "false")
        ]));
    }

    #[test]
    fn an_earlier_installs_folder_is_used_until_the_new_one_holds_something() {
        let base = Folder::new("folders");
        let (current, former) = (base.0.join("pengby"), base.0.join("haarness"));
        assert_eq!(app_folder(&base.0), current, "a fresh install");
        fs::create_dir_all(&former).unwrap();
        fs::write(former.join("haarness.db"), "live").unwrap();
        assert_eq!(app_folder(&base.0), former);
        // An empty folder of the new name hides nothing.
        fs::create_dir_all(&current).unwrap();
        assert_eq!(app_folder(&base.0), former);
        fs::remove_dir(&current).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&former, &current).unwrap();
            assert_eq!(app_folder(&base.0), former, "a link to the former folder");
            fs::remove_file(&current).unwrap();
            std::os::unix::fs::symlink(base.0.join("gone"), &current).unwrap();
            assert_eq!(app_folder(&base.0), former, "a link to nothing");
            fs::remove_file(&current).unwrap();
        }
        // Someone who started afresh with Pengby keeps what they have there.
        fs::create_dir_all(&current).unwrap();
        fs::write(current.join("config.toml"), "").unwrap();
        assert_eq!(app_folder(&base.0), current);
        assert_eq!(other_name(&current), Some(former.clone()));
        assert_eq!(other_name(&former), Some(current));
        assert_eq!(
            other_name(Path::new("/c/haarness-cloud")),
            Some(PathBuf::from("/c/pengby-cloud"))
        );
        assert_eq!(other_name(Path::new("/c/config")), None);
        assert_eq!(
            under_other_name(Path::new("/c/pengby/auth.json")),
            Some(PathBuf::from("/c/haarness/auth.json"))
        );
        assert_eq!(
            under_other_name(Path::new("/c/haarness-cloud/services/x/credentials.json")),
            Some(PathBuf::from("/c/pengby-cloud/services/x/credentials.json"))
        );
        assert_eq!(under_other_name(Path::new("/c/config/auth.json")), None);
    }

    #[test]
    fn a_project_keeps_the_folder_and_files_it_has() {
        let project = Folder::new("project");
        let root = &project.0;
        assert_eq!(project_folder(root), root.join(".pengby"));
        assert_eq!(settings_file(root), root.join("pengby.json"));
        fs::create_dir_all(root.join(".haarness")).unwrap();
        fs::write(root.join(".haarness/capabilities.json"), "{}").unwrap();
        fs::write(root.join("haarness.jsonc"), "{}").unwrap();
        assert_eq!(project_folder(root), root.join(".haarness"));
        assert_eq!(settings_file(root), root.join("haarness.jsonc"));
        // A new folder beside it does not hide a file only the former one has.
        fs::create_dir_all(root.join(".pengby")).unwrap();
        assert_eq!(project_folder(root), root.join(".pengby"));
        assert_eq!(
            project_file(root, "capabilities.json"),
            root.join(".haarness/capabilities.json")
        );
        assert_eq!(
            project_file(root, "extensions.json"),
            root.join(".pengby/extensions.json")
        );
        fs::write(root.join("pengby.json"), "{}").unwrap();
        assert_eq!(settings_file(root), root.join("pengby.json"));
    }

    #[test]
    fn the_production_cloud_is_one_service_under_both_names() {
        let url = |text: &str| url::Url::parse(text).unwrap();
        assert!(same_cloud(
            &url("https://haarness.ai"),
            &url("https://pengby.com/")
        ));
        assert!(same_cloud(
            &url("http://127.0.0.1:18080"),
            &url("http://127.0.0.1:18080/")
        ));
        for other in [
            "http://haarness.ai",
            "https://haarness.ai:8443",
            "https://haarness.ai/other",
            "https://staging.haarness.ai",
            "https://pengby.com.example.com",
            "https://notpengby.com",
        ] {
            assert!(
                !same_cloud(&url("https://pengby.com"), &url(other)),
                "{other}"
            );
        }
    }
}
