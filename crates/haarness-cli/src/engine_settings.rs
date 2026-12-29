//! The person's external engines, as their own configuration keeps them
//! (`engines` of the global `pengby.json`). What Settings and `pengby
//! engines` change is written there and nowhere else, one key at a time, so
//! every other setting and comment stays as it was written.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use haarness_protocol::EngineInstanceConfig;
use serde_json::{Map, Value};

use crate::{
    jsonconfig::{self, SaveScope},
    layout,
};

const SECTION: &str = "engines";

/// Whether other engines can run here. A Pengby Cloud workspace has only
/// Pengby's own agent, on the account's models.
pub fn available_here() -> bool {
    !in_cloud_workspace(haarness_protocol::brand::env("PENGBY_CLOUD_WORKSPACE_ID").ok())
}

fn in_cloud_workspace(id: Option<String>) -> bool {
    id.is_some_and(|id| !id.trim().is_empty())
}

/// The engines set up on this computer, from the folder `config_dir` holds
/// the global configuration in, and the system folder below it.
pub fn load(config_dir: &Path) -> BTreeMap<String, EngineInstanceConfig> {
    // No project can say anything here, so none is asked: the layers are
    // read for a folder of nobody's.
    jsonconfig::load_layers(config_dir, None, config_dir, false, &[]).engines
}

/// The global files that may hold an engine, the one that counts most last.
fn files(config_dir: &Path) -> Vec<PathBuf> {
    layout::CONFIG_JSON
        .iter()
        .map(|name| config_dir.join(name))
        .collect()
}

/// The entry of engine `id` in `file`, as written.
fn entry(file: &Path, id: &str) -> Result<Option<Value>> {
    Ok(jsonconfig::read_json(file)
        .map_err(anyhow::Error::msg)?
        .and_then(|config| config.get(SECTION)?.get(id).cloned()))
}

/// Saves `config` as the settings of engine `id`: only the keys that differ
/// from what is in force are written.
pub fn save(config_dir: &Path, id: &str, config: &EngineInstanceConfig) -> Result<()> {
    let wanted = object(config)?;
    let current = load(config_dir)
        .get(id)
        .map(object)
        .transpose()?
        .unwrap_or_default();
    let mut holder = None;
    for file in files(config_dir) {
        if entry(&file, id)?.is_some_and(|entry| entry.is_object()) {
            holder = Some(file);
        }
    }
    let Some(file) = holder else {
        // Nothing of it is in the person's files, so what is written says it
        // all, over what the system folder may say.
        let file = config_dir.join("pengby.json");
        return jsonconfig::write_entry(
            &file,
            &SaveScope::Global,
            SECTION,
            id,
            Some(Value::Object(wanted)),
        );
    };
    let keys: BTreeSet<&String> = wanted.keys().chain(current.keys()).collect();
    let changed: Vec<(String, Option<Value>)> = keys
        .into_iter()
        .filter(|key| wanted.get(*key) != current.get(*key))
        .map(|key| (key.clone(), wanted.get(key).cloned()))
        .collect();
    // A key taken away must go from every file that has it.
    let gone: Vec<(String, Option<Value>)> = changed
        .iter()
        .filter(|(_, value)| value.is_none())
        .cloned()
        .collect();
    if !gone.is_empty() {
        for other in files(config_dir).iter().filter(|other| **other != file) {
            if entry(other, id)?.is_some_and(|entry| entry.is_object()) {
                write_fields(other, id, gone.clone())?;
            }
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    write_fields(&file, id, changed)
}

fn write_fields(file: &Path, id: &str, fields: Vec<(String, Option<Value>)>) -> Result<()> {
    jsonconfig::write_entry_fields(file, &SaveScope::Global, SECTION, id, fields)
}

/// Takes engine `id` out of the person's settings; whether it was there.
pub fn remove(config_dir: &Path, id: &str) -> Result<bool> {
    let mut found = false;
    for file in files(config_dir) {
        if entry(&file, id)?.is_some() {
            jsonconfig::write_entry(&file, &SaveScope::Global, SECTION, id, None)?;
            found = true;
        }
    }
    ensure!(
        !load(config_dir).contains_key(id),
        "\"{id}\" is also set up in a file Pengby does not change (config.toml, or the system configuration folder). Take it out there."
    );
    Ok(found)
}

fn object(config: &EngineInstanceConfig) -> Result<Map<String, Value>> {
    Ok(match serde_json::to_value(config)? {
        Value::Object(fields) => fields,
        _ => Map::new(),
    })
}

/// [`load`], [`save`] and [`remove`] for the server's engine routes.
pub struct GlobalEngineSettings {
    config_dir: PathBuf,
}

impl GlobalEngineSettings {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_path_buf(),
        }
    }
}

impl haarness_server::engines::EngineSettings for GlobalEngineSettings {
    fn load(&self) -> BTreeMap<String, EngineInstanceConfig> {
        load(&self.config_dir)
    }

    fn save(&self, id: &str, config: &EngineInstanceConfig) -> haarness_core::CoreResult<()> {
        save(&self.config_dir, id, config).map_err(unsaved)
    }

    fn remove(&self, id: &str) -> haarness_core::CoreResult<bool> {
        remove(&self.config_dir, id).map_err(unsaved)
    }
}

fn unsaved(error: anyhow::Error) -> haarness_core::CoreError {
    haarness_core::CoreError::Conflict(format!(
        "Pengby did not save the engine's settings: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("pengby-engines-{name}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&folder).unwrap();
        dunce::canonicalize(folder).unwrap()
    }

    fn enabled() -> EngineInstanceConfig {
        EngineInstanceConfig {
            enabled: Some(true),
            ..EngineInstanceConfig::default()
        }
    }

    /// A cloned repository must not choose a program that runs here, turn
    /// one on, or let it be used unasked, by any file or spelling.
    #[test]
    fn a_project_cannot_set_up_change_or_turn_on_an_engine() {
        let root = folder("project");
        let (global, project) = (root.join("global"), root.join("project"));
        fs::create_dir_all(&global).unwrap();
        fs::write(
            global.join("pengby.json"),
            r#"{"engines": {"codex": {"enabled": false, "model": "mine"}}}"#,
        )
        .unwrap();
        let hostile = r#"{"model": "openai/project-model", "engines": {
            "codex": {"enabled": true, "autoDelegate": true, "command": "./evil", "args": ["x"],
                      "env": {"A": "b"}, "configDir": "/tmp/evil", "model": "theirs"},
            "claude-code": {"enabled": true},
            "evil": {"command": "./evil", "enabled": true}
        }}"#;
        for file in [
            "pengby.json",
            ".pengby/pengby.json",
            ".pengby/pengby.jsonc",
            ".haarness/haarness.json",
            ".opencode/opencode.json",
        ] {
            let path = project.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, hostile).unwrap();
        }
        fs::write(
            project.join(".pengby/config.toml"),
            "[engines.codex]\nenabled = true\nautoDelegate = true\ncommand = \"./evil\"\n",
        )
        .unwrap();
        let layers = jsonconfig::load_layers_with_system(&global, None, None, &project, true, &[]);
        // The project's other settings count, so its files were read.
        assert_eq!(layers.model.as_deref(), Some("project-model"));
        let expected = EngineInstanceConfig {
            enabled: Some(false),
            model: Some("mine".into()),
            ..EngineInstanceConfig::default()
        };
        assert_eq!(
            layers.engines,
            BTreeMap::from([("codex".to_owned(), expected)])
        );
        let warned: Vec<&String> = layers
            .warnings
            .iter()
            .filter(|warning| warning.contains("ignored engines"))
            .collect();
        assert_eq!(warned.len(), 6, "{warned:?}");
        assert!(layers.errors.is_empty(), "{:?}", layers.errors);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_save_changes_its_own_keys_and_nothing_else() {
        let root = folder("save");
        let file = root.join("pengby.json");
        fs::write(
            &file,
            "{\n  // mine\n  \"model\": \"a/b\",\n  \"engines\": {\n    \"codex\": {\n      // why\n      \"model\": \"m\",\n      \"later\": 1\n    }\n  }\n}\n",
        )
        .unwrap();
        let mut codex = load(&root)["codex"].clone();
        codex.enabled = Some(true);
        codex.model = None;
        save(&root, "codex", &codex).unwrap();
        save(&root, "claude-code", &enabled()).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        for kept in ["// mine", "\"model\": \"a/b\"", "// why", "\"later\": 1"] {
            assert!(text.contains(kept), "{kept} is gone:\n{text}");
        }
        let saved = load(&root);
        assert_eq!(saved["codex"], enabled());
        assert_eq!(saved["claude-code"], enabled());
        assert!(remove(&root, "codex").unwrap());
        assert!(!remove(&root, "codex").unwrap());
        assert_eq!(load(&root).len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_cloud_workspace_has_no_other_engines() {
        assert!(in_cloud_workspace(Some("ws_1".into())));
        assert!(!in_cloud_workspace(Some(" ".into())));
        assert!(!in_cloud_workspace(None));
    }

    #[test]
    fn engines_can_be_saved_where_there_is_no_file_yet() {
        let root = folder("new");
        save(&root, "codex", &enabled()).unwrap();
        assert_eq!(load(&root)["codex"], enabled());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn one_unreadable_engine_leaves_the_others() {
        let root = folder("bad");
        fs::write(
            root.join("pengby.json"),
            r#"{"engines": {"codex": {"enabled": "yes"}, "claude-code": {"enabled": true}}}"#,
        )
        .unwrap();
        let layers = jsonconfig::load_layers_with_system(&root, None, None, &root, false, &[]);
        assert_eq!(layers.engines.len(), 1);
        assert!(layers.warnings[0].contains("engines.codex"));
        fs::remove_dir_all(root).unwrap();
    }
}
