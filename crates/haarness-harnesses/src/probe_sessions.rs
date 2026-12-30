//! The session each agent is looked at through.
//!
//! An agent that speaks ACP tells its models and modes only in a session,
//! and some keep every session they open, with no way to delete one. So the
//! first probe of an engine opens a session, and each later one goes back to
//! it: however often a person refreshes their engines, there is one empty
//! conversation for each account, not one for each look.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{env, instance::EngineInstance};

/// An engine's id, and the folder its account is in (empty for the usual).
type Key = (String, String);

/// By engine id, then by its account's folder.
type Written = BTreeMap<String, BTreeMap<String, ProbeSession>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProbeSession {
    pub session: String,
    /// It told models or modes when it was opened, so an answer without any
    /// means the agent does not tell them again for a session it has.
    pub told_settings: bool,
}

/// Remembers the probe sessions, in a file when there is one, so that a
/// restarted Pengby goes back to them too.
#[derive(Default)]
pub(crate) struct ProbeSessions {
    file: Option<PathBuf>,
    known: Mutex<Written>,
    looking: Mutex<HashMap<Key, Arc<tokio::sync::Mutex<()>>>>,
}

fn key(instance: &EngineInstance) -> Key {
    let home = haarness_protocol::home_dir();
    let folder = instance.config.config_dir.as_deref().map(|folder| {
        env::expand_home(folder, home.as_deref())
            .display()
            .to_string()
    });
    (instance.id.clone(), folder.unwrap_or_default())
}

impl ProbeSessions {
    pub fn in_file(file: PathBuf) -> Self {
        Self {
            file: Some(file),
            ..Self::default()
        }
    }

    /// Two looks at one engine take turns: the second finds the session the
    /// first opened.
    pub fn turn(&self, instance: &EngineInstance) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(self.looking.lock().entry(key(instance)).or_default())
    }

    pub fn get(&self, instance: &EngineInstance) -> Option<ProbeSession> {
        let mut known = self.known.lock();
        self.read_into(&mut known);
        let (id, folder) = key(instance);
        known.get(&id)?.get(&folder).cloned()
    }

    pub fn set(&self, instance: &EngineInstance, session: ProbeSession) {
        let mut known = self.known.lock();
        self.read_into(&mut known);
        let (id, folder) = key(instance);
        known.entry(id).or_default().insert(folder, session);
        if let Some(file) = &self.file
            && let Err(error) = write(file, &known)
        {
            tracing::warn!(%error, "an engine's probe session could not be kept");
        }
    }

    /// The file is read each time: another Pengby of this person's (the
    /// command line beside the server) may have opened a session since. What
    /// cannot be read leaves what is known as it is.
    fn read_into(&self, known: &mut Written) {
        let Some(file) = &self.file else { return };
        let read = fs::read(file)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok());
        if let Some(read) = read {
            *known = read;
        }
    }
}

fn write(file: &Path, known: &Written) -> io::Result<()> {
    let folder = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(&mut new, known)?;
    new.persist(file).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(id: &str, config_dir: Option<&str>) -> EngineInstance {
        let config = serde_json::json!({"driver": "antigravity", "configDir": config_dir});
        EngineInstance::new(id, serde_json::from_value(config).unwrap()).unwrap()
    }

    fn opened(session: &str) -> ProbeSession {
        ProbeSession {
            session: session.into(),
            told_settings: true,
        }
    }

    #[test]
    fn each_engine_and_account_has_a_session_of_its_own_across_restarts() {
        let data = tempfile::tempdir().unwrap();
        let file = data.path().join("not-there-yet/sessions.json");
        let sessions = ProbeSessions::in_file(file.clone());
        let (usual, work) = (
            engine("antigravity", None),
            engine("antigravity", Some("~/.gemini/work")),
        );
        assert_eq!(sessions.get(&usual), None);
        sessions.set(&usual, opened("one"));
        sessions.set(&work, opened("two"));

        let restarted = ProbeSessions::in_file(file.clone());
        assert_eq!(restarted.get(&usual), Some(opened("one")));
        assert_eq!(restarted.get(&work), Some(opened("two")));
        assert_eq!(restarted.get(&engine("second", None)), None);
        // The one still running sees what the other opened.
        restarted.set(&usual, opened("three"));
        assert_eq!(sessions.get(&usual), Some(opened("three")));

        fs::write(&file, "not json").unwrap();
        assert_eq!(sessions.get(&work), Some(opened("two")));
    }

    #[test]
    fn a_folder_is_one_account_however_it_is_written() {
        let Some(home) = haarness_protocol::home_dir() else {
            return;
        };
        let sessions = ProbeSessions::default();
        sessions.set(&engine("antigravity", Some("~/agy")), opened("one"));
        let whole = home.join("agy").display().to_string();
        let same = engine("antigravity", Some(&whole));
        assert_eq!(sessions.get(&same), Some(opened("one")));
    }
}
