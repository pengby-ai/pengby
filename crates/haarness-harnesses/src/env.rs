//! The environment an engine is started with: the person's own, without what
//! is Pengby's, without marks of a session Pengby itself was started from,
//! and with the account the engine entry names.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
};

use crate::{
    catalog::{CatalogEntry, ConfigDir},
    error::{HarnessError, HarnessResult},
};

/// What to change in the inherited environment.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EnvPlan {
    pub remove: Vec<OsString>,
    pub set: BTreeMap<String, OsString>,
}

impl EnvPlan {
    pub(crate) fn apply(&self, command: &mut tokio::process::Command) {
        for name in &self.remove {
            command.env_remove(name);
        }
        command.envs(&self.set);
    }
}

/// Names only: values often are keys.
impl fmt::Debug for EnvPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvPlan")
            .field("remove", &self.remove)
            .field("set", &self.set.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Variables an agent sets for what it starts. An engine that inherits them
/// takes itself for a part of that agent's session.
const SESSION_MARKS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
    "CODEX_THREAD_ID",
];
const SESSION_MARK_PREFIXES: &[&str] = &[
    "ANTIGRAVITY_",
    "CLAUDE_CODE_CHILD_",
    "CLAUDE_CODE_MESSAGING_",
    "CODEX_SANDBOX",
];

fn session_mark(name: &str) -> bool {
    SESSION_MARKS.contains(&name)
        || (SESSION_MARK_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && !name.ends_with("_API_KEY"))
}

/// The account settings of an engine entry.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Account<'a> {
    pub entry: Option<&'static CatalogEntry>,
    pub config_dir: Option<&'a str>,
    pub env: &'a BTreeMap<String, String>,
}

/// Plans the environment of `program` from the inherited `ambient` one.
/// Returns the arguments that go with it.
pub(crate) fn plan(
    ambient: impl IntoIterator<Item = (OsString, OsString)>,
    account: Account<'_>,
    program: &Path,
    home: Option<&Path>,
) -> HarnessResult<(EnvPlan, Vec<String>)> {
    if let Some(name) = account
        .env
        .keys()
        .find(|name| haarness_core::private_env_name(name))
    {
        return Err(HarnessError::Settings(format!(
            "An engine's env cannot set {name}: it would let the engine act as Pengby."
        )));
    }
    let ambient: BTreeMap<OsString, OsString> = ambient.into_iter().collect();
    let own_marks = haarness_core::own_agent_markers(
        ambient.get(OsStr::new("AI_AGENT")).map(OsString::as_os_str),
    );
    // An entry with an account of its own must not be billed to another by
    // a key that happens to be in Pengby's environment.
    let account_env = account.entry.map_or(&[][..], |entry| entry.account_env);
    let own_account = account.config_dir.is_some()
        || account_env
            .iter()
            .any(|name| account.env.contains_key(*name));
    let mut plan = EnvPlan {
        remove: ambient
            .keys()
            .filter(|name| {
                name.to_str().is_some_and(|name| {
                    haarness_core::private_env_name(name)
                        || own_marks.contains(&name)
                        || session_mark(name)
                        || (own_account && account_env.contains(&name))
                })
            })
            .cloned()
            .collect(),
        set: BTreeMap::new(),
    };
    for (name, value) in account.entry.map_or(&[][..], |entry| entry.default_env) {
        if !ambient.contains_key(OsStr::new(name)) {
            plan.set.insert((*name).into(), value.into());
        }
    }
    plan.set.insert(
        "PATH".into(),
        search_path(ambient.get(OsStr::new("PATH")), program, home),
    );
    let mut args = Vec::new();
    if let Some(folder) = account.config_dir {
        match account.entry.map(|entry| (entry, entry.config_dir)) {
            Some((_, ConfigDir::Variable(name))) => {
                let folder = expand_home(folder, home);
                if !folder.is_absolute() {
                    return Err(HarnessError::Settings(format!(
                        "configDir must be a full path or start with ~/, not {}.",
                        folder.display()
                    )));
                }
                plan.set.insert(name.into(), folder.into_os_string());
            }
            Some((entry, ConfigDir::Argument { flag, inside })) => {
                args.push(flag.to_owned());
                args.push(relative_folder(entry, folder, inside, home)?);
            }
            Some((_, ConfigDir::Unknown)) | None => {
                return Err(HarnessError::Settings(format!(
                    "Pengby does not know how to give {} another configDir. Set the variable it reads under env instead.",
                    account
                        .entry
                        .map_or("this engine", |entry| entry.display_name)
                )));
            }
        }
    }
    plan.set.extend(
        account
            .env
            .iter()
            .map(|(name, value)| (name.clone(), value.into())),
    );
    Ok((plan, args))
}

/// `folder` as a name inside `~/<inside>`, the only place the engine keeps
/// such folders.
fn relative_folder(
    entry: &CatalogEntry,
    folder: &str,
    inside: &str,
    home: Option<&Path>,
) -> HarnessResult<String> {
    let full = expand_home(folder, home);
    let relative = if full.is_absolute() {
        home.and_then(|home| full.strip_prefix(home.join(inside)).ok())
            .map(Path::to_path_buf)
    } else {
        Some(full)
    };
    relative
        .filter(|relative| {
            relative.components().next().is_some()
                && relative
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
        })
        .map(|relative| relative.to_string_lossy().into_owned())
        .ok_or_else(|| {
            HarnessError::Settings(format!(
                "{} keeps its accounts in ~/{inside}, so its configDir must be a folder in there.",
                entry.display_name
            ))
        })
}

pub(crate) fn expand_home(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if path == "~" => home.map_or_else(|| path.into(), Path::to_path_buf),
        _ => path.into(),
    }
}

/// Folders people install engines into, looked in after `PATH`. An app
/// started from the desktop often has a `PATH` without them.
pub(crate) fn usual_folders(home: Option<&Path>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = home
        .into_iter()
        .flat_map(|home| {
            [
                ".local/bin",
                ".npm-global/bin",
                ".bun/bin",
                ".volta/bin",
                ".cargo/bin",
                ".opencode/bin",
                ".claude/local",
            ]
            .map(|folder| home.join(folder))
        })
        .collect();
    if cfg!(windows) {
        for (variable, inside) in [
            ("LOCALAPPDATA", "Programs"),
            ("LOCALAPPDATA", "Microsoft/WinGet/Links"),
            ("APPDATA", "npm"),
        ] {
            if let Some(folder) = std::env::var_os(variable) {
                folders.push(Path::new(&folder).join(inside));
            }
        }
    } else {
        folders.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    folders
}

/// The inherited `PATH`, then the program's own folder and the usual ones:
/// an engine that is a script finds its interpreter there.
fn search_path(ambient: Option<&OsString>, program: &Path, home: Option<&Path>) -> OsString {
    let mut folders: Vec<PathBuf> = ambient
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    let more = program
        .parent()
        .filter(|folder| folder.is_absolute())
        .map(Path::to_path_buf)
        .into_iter()
        .chain(
            usual_folders(home)
                .into_iter()
                .filter(|folder| folder.is_dir()),
        );
    for folder in more {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    std::env::join_paths(folders)
        .ok()
        .or_else(|| ambient.cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::by_id;

    // Full paths, which start with a drive on Windows.
    const HOME: &str = if cfg!(windows) {
        "C:/home/sam"
    } else {
        "/home/sam"
    };
    const TOOLS: &str = if cfg!(windows) {
        "C:/opt/tools"
    } else {
        "/opt/tools"
    };

    fn ambient(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect()
    }

    fn planned(
        driver: &str,
        config_dir: Option<&str>,
        env: &[(&str, &str)],
        inherited: &[(&str, &str)],
    ) -> HarnessResult<(EnvPlan, Vec<String>)> {
        let env = env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        plan(
            ambient(inherited),
            Account {
                entry: by_id(driver),
                config_dir,
                env: &env,
            },
            &Path::new(TOOLS).join("engine"),
            Some(Path::new(HOME)),
        )
    }

    #[test]
    fn pengbys_secrets_and_other_sessions_marks_stay_out() {
        let (plan, _) = planned(
            "claude-code",
            None,
            &[],
            &[
                ("PENGBY_SERVER_TOKEN", "t"),
                ("PENGBY_SERVER_PASSWORD", "p"),
                ("HAARNESS_SERVER_TOKEN", "t"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "k"),
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_MESSAGING_TOKEN", "t"),
                ("ANTIGRAVITY_CSRF_TOKEN", "t"),
                ("CLAUDE_CODE_USE_BEDROCK", "1"),
                ("ANTHROPIC_API_KEY", "k"),
                ("HOME", HOME),
            ],
        )
        .unwrap();
        let removed: Vec<_> = plan
            .remove
            .iter()
            .filter_map(|name| name.to_str())
            .collect();
        for name in [
            "PENGBY_SERVER_TOKEN",
            "PENGBY_SERVER_PASSWORD",
            "HAARNESS_SERVER_TOKEN",
            "OTEL_EXPORTER_OTLP_HEADERS",
            "CLAUDECODE",
            "CLAUDE_CODE_MESSAGING_TOKEN",
            "ANTIGRAVITY_CSRF_TOKEN",
        ] {
            assert!(removed.contains(&name), "{name} is inherited");
        }
        // The person's own settings for the engine stay.
        for name in ["CLAUDE_CODE_USE_BEDROCK", "ANTHROPIC_API_KEY", "HOME"] {
            assert!(!removed.contains(&name), "{name} is dropped");
        }
        assert!(!format!("{plan:?}").contains(TOOLS));
    }

    #[test]
    fn an_account_of_its_own_inherits_no_other_accounts_key() {
        let inherited = [
            ("ANTHROPIC_API_KEY", "ambient"),
            ("OPENAI_API_KEY", "other"),
        ];
        let (plan, args) = planned("claude-code", Some("~/.claude-work"), &[], &inherited).unwrap();
        assert!(plan.remove.contains(&"ANTHROPIC_API_KEY".into()));
        assert!(!plan.remove.contains(&"OPENAI_API_KEY".into()));
        assert_eq!(
            plan.set["CLAUDE_CONFIG_DIR"],
            Path::new(HOME).join(".claude-work")
        );
        assert!(args.is_empty());
        // A key in the entry itself is the account.
        let (plan, _) = planned(
            "claude-code",
            None,
            &[("ANTHROPIC_API_KEY", "mine")],
            &inherited,
        )
        .unwrap();
        assert_eq!(plan.set["ANTHROPIC_API_KEY"], "mine");
    }

    #[test]
    fn antigravity_accounts_are_folders_beside_its_usual_one() {
        let full = format!("{HOME}/.gemini/work");
        for folder in ["work", "~/.gemini/work", &full] {
            let (_, args) = planned("antigravity", Some(folder), &[], &[]).unwrap();
            assert_eq!(args, ["--app-data-dir", "work"], "{folder}");
        }
        for folder in ["/srv/work", "../work", "~/.gemini", ""] {
            assert!(
                planned("antigravity", Some(folder), &[], &[]).is_err(),
                "{folder}"
            );
        }
    }

    #[test]
    fn settings_that_cannot_work_say_so() {
        assert!(planned("codex", Some("relative"), &[], &[]).is_err());
        let unknown = planned("opencode", Some("~/x"), &[], &[]).unwrap_err();
        assert!(unknown.to_string().contains("OpenCode"), "{unknown}");
        let secret = planned("codex", None, &[("PENGBY_SERVER_TOKEN", "x")], &[]).unwrap_err();
        assert!(
            secret.to_string().contains("PENGBY_SERVER_TOKEN"),
            "{secret}"
        );
    }

    #[test]
    fn defaults_yield_to_the_person_and_the_programs_folder_is_searched() {
        let (plan, _) = planned("muse", None, &[], &[("PATH", "/usr/bin")]).unwrap();
        assert_eq!(plan.set["MUSE_EXPERIMENTAL_ACP"], "on");
        let folders: Vec<_> = std::env::split_paths(&plan.set["PATH"]).collect();
        assert_eq!(folders[0], Path::new("/usr/bin"));
        assert_eq!(folders[1], Path::new(TOOLS));
        let (plan, _) = planned("muse", None, &[], &[("MUSE_EXPERIMENTAL_ACP", "off")]).unwrap();
        assert!(!plan.set.contains_key("MUSE_EXPERIMENTAL_ACP"));
    }
}
