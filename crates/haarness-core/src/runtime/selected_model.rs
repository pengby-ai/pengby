//! Which model a new chat gets on this computer when nothing names one, as
//! every client of the server is told it.
//!
//! A person picks models in Desktop, the terminal UI or on a phone. The last
//! pick is kept in one small file beside the configuration, which all the
//! servers of this computer read, so it holds in every project and survives
//! a restart.

use std::{
    io,
    path::{Path, PathBuf},
};

use haarness_protocol::{ModelPreference, ProviderInfo};
use serde::Deserialize;

use super::{AgentRuntime, CoreError, CoreResult, catalog_default_model};
use crate::ProviderRegistry;

/// The model last picked in any client.
const FILE: &str = "selected-model.json";
/// The terminal UI's own state. Its recent models tell what was picked on a
/// computer where nothing has been kept in [`FILE`] yet.
const TUI_STATE: &str = "tui-state.toml";

impl AgentRuntime {
    /// Keep the picked model in `folder` rather than beside the global
    /// configuration. The first call wins.
    pub fn set_preferences_dir(&self, folder: PathBuf) {
        let _ = self.preferences_dir.set(folder);
    }

    fn preferences_dir(&self) -> Option<PathBuf> {
        self.preferences_dir.get().cloned().or_else(default_folder)
    }

    /// The model last picked on this computer, listed now or not.
    #[must_use]
    pub fn model_preference(&self) -> Option<ModelPreference> {
        read_preference(&self.preferences_dir()?)
    }

    /// Keep `picked` as the model of this computer; what was kept.
    pub fn set_model_preference(&self, picked: &ModelPreference) -> CoreResult<ModelPreference> {
        let picked = picked.checked().map_err(CoreError::Invalid)?;
        let folder = self.preferences_dir().ok_or_else(|| {
            CoreError::Storage("there is no configuration folder to keep the model in".into())
        })?;
        write_preference(&folder, &picked).map_err(|error| {
            CoreError::Storage(format!("the picked model could not be saved: {error}"))
        })?;
        Ok(picked)
    }

    /// The provider and model a new chat gets when nothing names one, always
    /// one that a signed-in provider lists now: the configured default, else
    /// the model last picked here, else the terminal UI's most recent one,
    /// else the automatic choice. `None` while no provider can answer.
    #[must_use]
    pub fn selected_model(&self) -> Option<(String, String)> {
        let components = self.components();
        select(
            components.providers.as_ref(),
            components.config.default_provider.as_deref(),
            components.config.default_model.as_deref(),
            self.preferences_dir().as_deref(),
        )
    }
}

/// Beside the global configuration; for a test binary a folder of its own,
/// unless its environment names one.
fn default_folder() -> Option<PathBuf> {
    let named = ["PENGBY_DATA_DIR", "PENGBY_HOME"]
        .iter()
        .any(|name| haarness_protocol::brand::env_os(name).is_some_and(|value| !value.is_empty()));
    if !named && (cfg!(test) || haarness_protocol::test_binary()) {
        return Some(haarness_protocol::test_folder().join("config"));
    }
    crate::global_config_dir()
}

fn select(
    registry: &dyn ProviderRegistry,
    provider: Option<&str>,
    model: Option<&str>,
    folder: Option<&Path>,
) -> Option<(String, String)> {
    let providers = registry.list();
    let listed = |(provider, model): &(String, String)| lists(&providers, provider, model);
    let configured = || {
        (provider.is_some() || model.is_some())
            .then(|| catalog_default_model(registry, provider, model))
            .flatten()
    };
    let picked = || {
        read_preference(folder?)
            .map(|kept| (kept.provider, kept.model))
            .filter(listed)
    };
    let recent = || tui_recents(folder?).into_iter().find(listed);
    configured()
        .filter(listed)
        .or_else(picked)
        .or_else(recent)
        .or_else(|| catalog_default_model(registry, None, None).filter(listed))
}

/// Whether a signed-in provider lists the model now.
fn lists(providers: &[ProviderInfo], provider: &str, model: &str) -> bool {
    providers.iter().any(|info| {
        info.authenticated && info.id == provider && info.models.iter().any(|m| m.id == model)
    })
}

/// What `folder` keeps; a file that is missing or damaged keeps nothing.
fn read_preference(folder: &Path) -> Option<ModelPreference> {
    let body = std::fs::read(folder.join(FILE)).ok()?;
    serde_json::from_slice::<ModelPreference>(&body)
        .ok()?
        .checked()
        .ok()
}

/// Written beside the file and moved into place, so no reader ever finds
/// half of it and of two picks at once one is kept whole.
fn write_preference(folder: &Path, picked: &ModelPreference) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join(FILE);
    // A file kept elsewhere through a link is replaced there; the link stays.
    let path = dunce::canonicalize(&path).unwrap_or(path);
    let partial = path.with_file_name(format!("{FILE}.{}.partial", uuid::Uuid::now_v7()));
    let mut body = serde_json::to_vec_pretty(picked)?;
    body.push(b'\n');
    let written = std::fs::write(&partial, body)
        .and_then(|()| haarness_protocol::files::replace_file(&partial, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// The terminal UI's recent models, the newest first.
fn tui_recents(folder: &Path) -> Vec<(String, String)> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct State {
        model_recents: Vec<String>,
    }
    std::fs::read_to_string(folder.join(TUI_STATE))
        .ok()
        .and_then(|body| toml::from_str::<State>(&body).ok())
        .unwrap_or_default()
        .model_recents
        .iter()
        .filter_map(|model| model.split_once('/'))
        .map(|(provider, model)| {
            (
                haarness_protocol::provider_storage_id(provider).to_owned(),
                model.to_owned(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use haarness_protocol::ModelInfo;
    use std::sync::Arc;

    /// Providers by id: whether they are signed in, and their models.
    struct Catalog(Vec<(&'static str, bool, &'static [&'static str])>);
    impl ProviderRegistry for Catalog {
        fn get(&self, _: &str) -> Option<Arc<dyn crate::ModelProvider>> {
            None
        }
        fn list(&self) -> Vec<ProviderInfo> {
            self.0
                .iter()
                .map(|(id, authenticated, models)| {
                    serde_json::from_value(serde_json::json!({
                        "id": id,
                        "name": id,
                        "authenticated": authenticated,
                        "models": models.iter().map(|id| model(id)).collect::<Vec<_>>(),
                    }))
                    .unwrap()
                })
                .collect()
        }
        fn models(&self, provider: &str) -> Vec<ModelInfo> {
            self.list()
                .into_iter()
                .find(|info| info.id == provider)
                .map_or_else(Vec::new, |info| info.models)
        }
    }
    fn model(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "displayName": id, "tools": true, "reasoning": false, "images": false,
        })
    }

    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pengby-model-{}", uuid::Uuid::now_v7()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn pick(&self, provider: &str, model: &str) {
            write_preference(
                &self.0,
                &ModelPreference {
                    provider: provider.into(),
                    model: model.into(),
                },
            )
            .unwrap();
        }
        fn recents(&self, models: &[&str]) {
            let body = format!("theme = \"dark\"\nmodel_recents = {models:?}\n");
            std::fs::write(self.0.join(TUI_STATE), body).unwrap();
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const CATALOG: &[(&str, bool, &[&str])] = &[
        ("anthropic", true, &["claude-a", "claude-b"]),
        ("gemini", false, &["gemini-a"]),
        ("haarness", true, &["openai/gpt-a"]),
        ("openai", true, &["gpt-a", "gpt-b"]),
    ];
    fn chosen(folder: &Folder, provider: Option<&str>, model: Option<&str>) -> Option<String> {
        select(&Catalog(CATALOG.to_vec()), provider, model, Some(&folder.0))
            .map(|(provider, model)| format!("{provider}/{model}"))
    }

    #[test]
    fn the_configured_default_comes_before_a_pick_and_a_pick_before_the_tuis_recents() {
        let folder = Folder::new();
        assert_eq!(chosen(&folder, None, None).unwrap(), "openai/gpt-a");
        folder.recents(&["anthropic/claude-b", "openai/gpt-b"]);
        assert_eq!(chosen(&folder, None, None).unwrap(), "anthropic/claude-b");
        folder.pick("openai", "gpt-b");
        assert_eq!(chosen(&folder, None, None).unwrap(), "openai/gpt-b");
        assert_eq!(
            chosen(&folder, Some("anthropic"), Some("claude-a")).unwrap(),
            "anthropic/claude-a"
        );
        // Half a default is completed as a new chat completes it.
        assert_eq!(
            chosen(&folder, Some("anthropic"), None).unwrap(),
            "anthropic/claude-a"
        );
        assert_eq!(
            chosen(&folder, None, Some("claude-b")).unwrap(),
            "anthropic/claude-b"
        );
    }

    #[test]
    fn a_model_no_signed_in_provider_lists_is_passed_over() {
        let folder = Folder::new();
        folder.recents(&[
            "gemini/gemini-a",
            "openai/retired",
            "no-slash",
            "pengby-cloud/openai/gpt-a",
        ]);
        folder.pick("gemini", "gemini-a");
        // Signed out, retired and malformed entries; then the Cloud's, under
        // the name it is shown by and with a slash in the model's id.
        assert_eq!(
            chosen(&folder, None, None).unwrap(),
            "haarness/openai/gpt-a"
        );
        assert_eq!(
            chosen(&folder, Some("openai"), Some("retired")).unwrap(),
            "haarness/openai/gpt-a"
        );
        assert_eq!(
            chosen(&folder, Some("gemini"), None).unwrap(),
            "haarness/openai/gpt-a"
        );
        folder.recents(&["openai/retired"]);
        assert_eq!(chosen(&folder, None, None).unwrap(), "openai/gpt-a");
    }

    #[test]
    fn nothing_is_selected_while_no_provider_can_answer() {
        let folder = Folder::new();
        folder.pick("gemini", "gemini-a");
        folder.recents(&["gemini/gemini-a"]);
        for catalog in [
            vec![],
            vec![("gemini", false, &["gemini-a"][..])],
            vec![("openai", true, &[][..])],
        ] {
            assert_eq!(
                select(
                    &Catalog(catalog),
                    Some("gemini"),
                    Some("gemini-a"),
                    Some(&folder.0)
                ),
                None
            );
        }
    }

    #[test]
    fn a_pick_replaces_the_last_whole_and_damaged_files_keep_nothing() {
        let folder = Folder::new();
        assert_eq!(read_preference(&folder.0), None);
        folder.pick("openai", "gpt-a");
        folder.pick("anthropic", "claude-a");
        assert_eq!(read_preference(&folder.0).unwrap().model, "claude-a");
        let names: Vec<_> = std::fs::read_dir(&folder.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [FILE], "nothing half written stays behind");
        for damaged in ["", "{", "[]", r#"{"provider":"","model":"x"}"#] {
            std::fs::write(folder.0.join(FILE), damaged).unwrap();
            assert_eq!(read_preference(&folder.0), None, "{damaged}");
        }
        std::fs::write(folder.0.join(TUI_STATE), "model_recents = 7").unwrap();
        assert!(tui_recents(&folder.0).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_replaced_where_the_link_leads() {
        let (folder, elsewhere) = (Folder::new(), Folder::new());
        elsewhere.pick("openai", "gpt-a");
        std::os::unix::fs::symlink(elsewhere.0.join(FILE), folder.0.join(FILE)).unwrap();
        folder.pick("openai", "gpt-b");
        assert!(folder.0.join(FILE).is_symlink());
        assert_eq!(read_preference(&elsewhere.0).unwrap().model, "gpt-b");
    }

    #[test]
    fn a_test_run_never_keeps_a_pick_in_the_persons_own_folder() {
        let folder = default_folder().unwrap();
        if std::env::var_os("PENGBY_DATA_DIR").is_none()
            && std::env::var_os("HAARNESS_DATA_DIR").is_none()
            && std::env::var_os("PENGBY_HOME").is_none()
            && std::env::var_os("HAARNESS_HOME").is_none()
        {
            assert!(folder.starts_with(haarness_protocol::test_folder()));
        }
    }
}
