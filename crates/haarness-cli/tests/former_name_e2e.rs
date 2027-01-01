//! What someone set up while Pengby was Haarness goes on working: the
//! command's former name, the variables' and the folders'.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Home(PathBuf);
impl Home {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("former-{name}-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(root.join("project")).unwrap();
        Self(dunce::canonicalize(root).unwrap())
    }

    /// `program` in the project, as a person with this home and no variables
    /// of Pengby's runs it.
    fn run(&self, program: &Path, args: &[&str], env: &[(&str, &Path)]) -> Output {
        let mut command = Command::new(program);
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy();
            if ["PENGBY_", "HAARNESS_", "XDG_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                command.env_remove(&key);
            }
        }
        command
            .args(args)
            .current_dir(self.0.join("project"))
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join(".config"))
            .env("XDG_DATA_HOME", self.0.join(".local/share"))
            .env("XDG_CACHE_HOME", self.0.join(".cache"))
            .env("XDG_STATE_HOME", self.0.join(".local/state"))
            .env("PENGBY_TEST_PROVIDER", "1")
            .env("PENGBY_TELEMETRY", "0")
            .env("PENGBY_CLOUD_API_URL", "http://127.0.0.1:9")
            .env("RUST_LOG", "warn")
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// Asks the test model something, and stops the server that starts.
    fn chat(&self, program: &Path, text: &str, env: &[(&str, &Path)]) {
        let output = self.run(program, &["run", "--model", "echo/echo-1", text], env);
        let _ = self.run(program, &["serve", "--stop"], env);
        assert!(output.status.success(), "{output:?}");
    }
}
impl Drop for Home {
    /// Any command may have started the project's server, which outlives it.
    fn drop(&mut self) {
        let _ = self.run(pengby(), &["serve", "--stop"], &[]);
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The one database below the data folder `data`.
fn database(data: &Path) -> PathBuf {
    let found: Vec<PathBuf> = fs::read_dir(data.join("workspaces"))
        .unwrap()
        .map(|entry| entry.unwrap().path().join("haarness.db"))
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found[0].clone()
}

fn pengby() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_pengby"))
}

fn haarness() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_haarness"))
}

#[test]
fn both_command_names_run_the_same_program() {
    let home = Home::new("command");
    let version = |program: &Path| {
        let output = home.run(program, &["--version"], &[]);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let number = env!("CARGO_PKG_VERSION");
    assert_eq!(version(pengby()), format!("pengby {number}"));
    // An installer or a script that names the former command compares this.
    #[cfg(unix)]
    assert_eq!(version(haarness()), format!("haarness {number}"));
    // It passes arguments and the exit code on.
    let refused = home.run(haarness(), &["--no-such-option"], &[]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
}

/// The installer of an earlier version runs what it downloaded from its own
/// staging folder, and takes no other answer than its command's name.
#[cfg(unix)]
#[test]
fn an_earlier_installer_accepts_the_program_and_it_then_gets_its_new_name() {
    let home = Home::new("installer");
    let stage = home.0.join("bin/.haarness-install.AbCd1234");
    fs::create_dir_all(&stage).unwrap();
    let payload = stage.join("payload");
    fs::copy(pengby(), &payload).unwrap();
    let version = home.run(&payload, &["--version"], &[]);
    assert_eq!(
        String::from_utf8_lossy(&version.stdout).trim(),
        format!("haarness {}", env!("CARGO_PKG_VERSION"))
    );
    let installed = home.0.join("bin/haarness");
    fs::rename(&payload, &installed).unwrap();
    let output = home.run(&installed, &["logs"], &[]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_link(home.0.join("bin/pengby")).unwrap(),
        Path::new("haarness")
    );
}

#[test]
fn an_existing_data_folder_keeps_its_database_under_both_names() {
    let home = Home::new("folders");
    // What the earlier version left: folders with something in them.
    let data = home.0.join(".local/share/haarness");
    fs::create_dir_all(data.join("logs")).unwrap();
    let config = home.0.join(".config/haarness");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("haarness.json"), r#"{"username": "sam"}"#).unwrap();
    home.chat(pengby(), "kept under the former name", &[]);
    let kept = database(&data);
    assert_eq!(
        fs::read_to_string(config.join("haarness.json")).unwrap(),
        r#"{"username": "sam"}"#
    );
    // The new name leads to the same files, never to a second database.
    #[cfg(unix)]
    {
        for (new, former) in [(".local/share/pengby", &data), (".config/pengby", &config)] {
            assert_eq!(&fs::canonicalize(home.0.join(new)).unwrap(), former);
        }
    }
    let listed = home.run(haarness(), &["sessions", "list", "--json"], &[]);
    let chats: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(chats.as_array().map(Vec::len), Some(1), "{listed:?}");
    assert_eq!(database(&data), kept);
}

#[test]
fn a_first_install_uses_the_new_folders() {
    let home = Home::new("fresh");
    home.chat(pengby(), "hello", &[]);
    for folder in [
        ".local/share/pengby",
        ".config/pengby",
        ".cache/pengby",
        ".local/state/pengby",
    ] {
        assert!(home.0.join(folder).is_dir(), "{folder}");
        assert!(
            !home.0.join(folder.replace("pengby", "haarness")).exists(),
            "{folder}"
        );
    }
}

#[test]
fn a_variable_counts_under_its_former_name_until_the_new_one_is_set() {
    let home = Home::new("variables");
    let (former, current) = (home.0.join("former"), home.0.join("current"));
    home.chat(pengby(), "hello", &[("HAARNESS_DATA_DIR", &former)]);
    database(&former.join("data"));
    home.chat(
        pengby(),
        "hello",
        &[
            ("HAARNESS_DATA_DIR", &former),
            ("PENGBY_DATA_DIR", &current),
        ],
    );
    database(&current.join("data"));
    assert!(!home.0.join(".local/share/pengby").exists());
}
