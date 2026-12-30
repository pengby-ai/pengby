//! How much memory running language servers may hold (`lsp.max_memory_mb`),
//! read and saved for the clients' settings. The clients save it for every
//! project; a project's own file, or a team's, may set another, which `get`
//! names so nobody wonders why a saved value does nothing.
use crate::jsonconfig::{self, SaveScope};
use crate::layout::{self, SystemFolder};
use anyhow::{Context, Result, bail, ensure};
use haarness_language::{DEFAULT_MAX_MEMORY_MB, LspConfig};
use haarness_protocol::brand;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Both ways the limit is written: as `config.toml` does, and as JSON does.
const SPELLINGS: [&str; 2] = ["max_memory_mb", "maxMemoryMb"];
/// More than any computer has, in MiB: past it the value is a slip.
const MOST: u64 = 1_048_576;

/// `lsp` / `[lsp]` of one configuration file.
#[derive(Clone, Debug, Default)]
pub(super) struct LspSection {
    pub config: LspConfig,
    /// It says nothing but the memory limit, or nothing at all.
    only_memory: bool,
}

impl<'de> Deserialize<'de> for LspSection {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let section = Value::deserialize(deserializer)?;
        let only_memory = section
            .as_object()
            .is_some_and(|section| section.keys().all(|key| SPELLINGS.contains(&key.as_str())));
        Ok(Self {
            config: serde_json::from_value(section).map_err(serde::de::Error::custom)?,
            only_memory,
        })
    }
}

impl LspSection {
    /// This section over `below`, the one of the layers before it. It takes
    /// that one's place, servers and all, unless it only sets the memory
    /// limit; a limit set below stands until another one is set.
    pub(super) fn over(self, below: Option<Self>) -> Self {
        let Some(below) = below else {
            return self;
        };
        let limit = self.config.max_memory_mb.or(below.config.max_memory_mb);
        let mut section = if self.only_memory { below } else { self };
        section.config.max_memory_mb = limit;
        section
    }
}

/// The limit `path` sets, if it sets one.
fn limit(path: &Path) -> Result<Option<u64>> {
    let file = if path
        .extension()
        .is_some_and(|extension| extension == "toml")
    {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let table: toml::Table =
            toml::from_str(&text).with_context(|| format!("cannot read {}", path.display()))?;
        Some(serde_json::to_value(table)?)
    } else {
        jsonconfig::read_json(path).map_err(anyhow::Error::msg)?
    };
    let Some(value) = file
        .as_ref()
        .and_then(|file| file.get("lsp"))
        .and_then(|lsp| {
            SPELLINGS
                .iter()
                .find_map(|spelling| lsp.get(spelling))
                .filter(|value| !value.is_null())
        })
    else {
        return Ok(None);
    };
    value.as_u64().map(Some).with_context(|| {
        format!(
            "lsp.max_memory_mb must be a whole number of megabytes in {}",
            path.display()
        )
    })
}

fn global_files(global: &Path) -> Vec<PathBuf> {
    std::iter::once(global.join("config.toml"))
        .chain(crate::input_settings::files(global))
        .collect()
}

/// Every file that may set the limit, each after the ones it overrides, with
/// where it stands.
fn files(
    system: Option<&SystemFolder>,
    global: &Path,
    workspace: &Path,
    project_config: bool,
) -> Vec<(PathBuf, &'static str)> {
    let shipped = system.into_iter().flat_map(|folder| {
        brand::SETTINGS_FILES
            .iter()
            .filter_map(|name| folder.entry(name))
    });
    let project = layout::project_directories(workspace)
        .into_iter()
        .filter(|_| project_config)
        .flat_map(|directory| {
            let mut files = brand::cloud_settings(&directory);
            files.extend(
                brand::PROJECT_FOLDERS.map(|folder| directory.join(folder).join("config.toml")),
            );
            for root in layout::config_json_roots(&directory) {
                files.extend(crate::input_settings::files(&root));
            }
            files
        });
    shipped
        .map(|file| (file, "system"))
        .chain(
            global_files(global)
                .into_iter()
                .map(|file| (file, "global")),
        )
        .chain(project.map(|file| (file, "project")))
        .collect()
}

fn snapshot(
    system: Option<&SystemFolder>,
    global: &Path,
    workspace: &Path,
    project_config: bool,
) -> Result<Value> {
    let mut effective = DEFAULT_MAX_MEMORY_MB;
    let mut source = "default";
    let mut file = None;
    let mut saved = None;
    // What stands without a value of the person's own.
    let mut inherited = DEFAULT_MAX_MEMORY_MB;
    for (path, scope) in files(system, global, workspace, project_config) {
        let Some(limit) = limit(&path)? else {
            continue;
        };
        match scope {
            "system" => inherited = limit,
            "global" => saved = Some(limit),
            _ => {}
        }
        effective = limit;
        source = scope;
        file = Some(path);
    }
    Ok(json!({
        "maxMemoryMb": effective,
        "globalMaxMemoryMb": saved,
        "inheritedMaxMemoryMb": inherited,
        "source": source,
        "sourceFile": file,
    }))
}

/// Saves `limit` for every project; `None` takes the saved one out again.
fn save(global: &Path, limit_mb: Option<u64>) -> Result<()> {
    fs::create_dir_all(global)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(global.join("language-settings.lock"))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let mut holding = Vec::new();
    for path in crate::input_settings::files(global) {
        let Some(file) = jsonconfig::read_json(&path).map_err(anyhow::Error::msg)? else {
            continue;
        };
        for spelling in SPELLINGS {
            if file.pointer(&format!("/lsp/{spelling}")).is_some() {
                holding.push((path.clone(), spelling));
            }
        }
    }
    if let Some(limit) = limit_mb {
        // The file that decides now, in the spelling it has.
        let (path, spelling) = holding
            .pop()
            .unwrap_or_else(|| (brand::settings_file(global), SPELLINGS[1]));
        return jsonconfig::write_entry(
            &path,
            &SaveScope::Global,
            "lsp",
            spelling,
            Some(json!(limit)),
        );
    }
    for (path, spelling) in holding {
        jsonconfig::write_entry(&path, &SaveScope::Global, "lsp", spelling, None)?;
    }
    Ok(())
}

pub(super) fn request(
    project_config: bool,
    global: &Path,
    workspace: &Path,
    input: &Value,
) -> Result<Value> {
    let system = SystemFolder::for_workspace(workspace);
    request_with(system.as_ref(), project_config, global, workspace, input)
}

fn request_with(
    system: Option<&SystemFolder>,
    project_config: bool,
    global: &Path,
    workspace: &Path,
    input: &Value,
) -> Result<Value> {
    match input["action"].as_str().unwrap_or("get") {
        "get" => {}
        "set" => {
            let limit = match input.get("maxMemoryMb") {
                Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .context("maxMemoryMb must be a whole number of megabytes, 0 for no limit, or null for the default")?,
                ),
                None => bail!("maxMemoryMb is missing"),
            };
            ensure!(
                limit.is_none_or(|limit| limit <= MOST),
                "maxMemoryMb can be at most {MOST}"
            );
            save(global, limit)?;
        }
        _ => bail!("Language settings take the actions get and set"),
    }
    snapshot(system, global, workspace, project_config)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folders {
        root: PathBuf,
        global: PathBuf,
        project: PathBuf,
    }

    impl Folders {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "haarness-language-settings-{}",
                uuid::Uuid::now_v7()
            ));
            let (global, project) = (root.join("global"), root.join("project"));
            fs::create_dir_all(project.join(".git")).unwrap();
            fs::create_dir_all(&global).unwrap();
            Self {
                root,
                global,
                project,
            }
        }

        fn ask(&self, input: Value) -> Result<Value> {
            request_with(None, true, &self.global, &self.project, &input)
        }

        fn get(&self) -> Value {
            self.ask(json!({"action": "get"})).unwrap()
        }

        fn set(&self, limit: Value) -> Value {
            self.ask(json!({"action": "set", "maxMemoryMb": limit}))
                .unwrap()
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_memory_limit_is_saved_for_every_project_and_taken_out_again() {
        let folders = Folders::new();
        let first = folders.get();
        assert_eq!(first["maxMemoryMb"], 2_048);
        assert_eq!(first["source"], "default");
        assert_eq!(first["globalMaxMemoryMb"], Value::Null);

        let saved = folders.set(json!(4_096));
        assert_eq!(saved["maxMemoryMb"], 4_096);
        assert_eq!(saved["source"], "global");
        let file = brand::settings_file(&folders.global);
        let written: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(written["lsp"], json!({"maxMemoryMb": 4_096}));
        // No limit is a value of its own, not the default.
        assert_eq!(folders.set(json!(0))["maxMemoryMb"], 0);

        let reset = folders.set(Value::Null);
        assert_eq!(reset["maxMemoryMb"], 2_048);
        assert_eq!(reset["globalMaxMemoryMb"], Value::Null);
        // Taking out what is not there is no error.
        folders.set(Value::Null);
    }

    #[test]
    fn a_saved_limit_keeps_the_spelling_comments_and_servers_of_its_file() {
        let folders = Folders::new();
        let file = brand::settings_file(&folders.global);
        fs::write(
            &file,
            "{\n  // ours\n  \"lsp\": {\"max_memory_mb\": 512, \"max_clients\": 3}\n}\n",
        )
        .unwrap();
        assert_eq!(folders.get()["maxMemoryMb"], 512);
        folders.set(json!(1_024));
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("// ours") && text.contains("\"max_clients\": 3"),
            "{text}"
        );
        assert!(text.contains("\"max_memory_mb\": 1024"), "{text}");
        assert!(!text.contains("maxMemoryMb"), "{text}");
    }

    #[test]
    fn a_projects_or_a_teams_limit_is_named_as_the_one_in_effect() {
        let folders = Folders::new();
        fs::write(
            folders.global.join("config.toml"),
            "[lsp]\nmax_memory_mb = 1024\n",
        )
        .unwrap();
        assert_eq!(folders.get()["globalMaxMemoryMb"], 1_024);
        // A saved value stands above the one in config.toml.
        assert_eq!(folders.set(json!(3_072))["maxMemoryMb"], 3_072);
        let own = folders.project.join("pengby.json");
        fs::write(&own, r#"{"lsp":{"maxMemoryMb":8192}}"#).unwrap();
        let read = folders.get();
        assert_eq!(read["maxMemoryMb"], 8_192);
        assert_eq!(read["globalMaxMemoryMb"], 3_072);
        assert_eq!(read["source"], "project");
        assert!(
            read["sourceFile"]
                .as_str()
                .unwrap()
                .ends_with("pengby.json")
        );
        // A folder whose configuration is not trusted decides nothing.
        let untrusted =
            request_with(None, false, &folders.global, &folders.project, &json!({})).unwrap();
        assert_eq!(untrusted["maxMemoryMb"], 3_072);

        let shipped = folders.root.join("team");
        fs::create_dir_all(&shipped).unwrap();
        fs::write(
            shipped.join("pengby.json"),
            r#"{"lsp":{"maxMemoryMb":600}}"#,
        )
        .unwrap();
        fs::remove_file(own).unwrap();
        fs::remove_file(folders.global.join("config.toml")).unwrap();
        folders.set(Value::Null);
        let team = SystemFolder::at(shipped, &folders.project);
        let read = request_with(
            Some(&team),
            true,
            &folders.global,
            &folders.project,
            &json!({}),
        )
        .unwrap();
        assert_eq!(read["maxMemoryMb"], 600);
        assert_eq!(read["inheritedMaxMemoryMb"], 600);
        assert_eq!(read["source"], "system");
    }

    #[test]
    fn a_section_with_only_a_memory_limit_keeps_the_servers_of_the_layer_below() {
        let section = |text: &str| Some(toml::from_str::<LspSection>(text).unwrap());
        let below = section("max_memory_mb = 512\n[servers.acme]\ncommand = [\"acme-lsp\"]\n");
        let tuned = section("maxMemoryMb = 4096").unwrap().over(below.clone());
        assert_eq!(tuned.config.max_memory_mb, Some(4_096));
        assert!(tuned.config.servers.contains_key("acme"));
        // An empty section, as a removed limit leaves behind, changes nothing.
        let empty = section("").unwrap().over(below.clone());
        assert_eq!(empty.config.max_memory_mb, Some(512));
        assert!(empty.config.servers.contains_key("acme"));
        // One that says more takes the place of the one below, as ever, but
        // for a limit it does not mention.
        let replaced = section("max_clients = 2").unwrap().over(below);
        assert_eq!(replaced.config.max_clients, 2);
        assert!(replaced.config.servers.is_empty());
        assert_eq!(replaced.config.max_memory_mb, Some(512));
        assert!(serde_json::from_value::<LspSection>(json!({"maxMemoryMb": "big"})).is_err());
    }

    #[test]
    fn a_limit_that_is_no_number_of_megabytes_is_refused() {
        let folders = Folders::new();
        for wrong in [json!(-1), json!("2 GB"), json!(1.5), json!(MOST + 1)] {
            assert!(
                folders
                    .ask(json!({"action": "set", "maxMemoryMb": wrong}))
                    .is_err(),
                "{wrong}"
            );
        }
        assert!(folders.ask(json!({"action": "set"})).is_err());
        assert!(folders.ask(json!({"action": "clear"})).is_err());
        fs::write(
            folders.project.join("pengby.json"),
            r#"{"lsp":{"maxMemoryMb":"lots"}}"#,
        )
        .unwrap();
        let error = folders.ask(json!({})).unwrap_err().to_string();
        assert!(error.contains("pengby.json"), "{error}");
    }
}
