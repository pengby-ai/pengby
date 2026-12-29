//! `pengby engines` changes the person's own settings and nothing else.
use std::{fs, path::Path, process::Command};

fn pengby(root: &Path, args: &[&str]) -> (bool, String) {
    let home = root.join("home");
    let output = Command::new(env!("CARGO_BIN_EXE_pengby"))
        .args(["--data-dir", root.join("data").to_str().unwrap()])
        .args(args)
        .current_dir(root.join("work"))
        .env_remove("PENGBY_DATA_DIR")
        .env_remove("HAARNESS_DATA_DIR")
        .env_remove("PENGBY_CLOUD_WORKSPACE_ID")
        .env_remove("HAARNESS_CLOUD_WORKSPACE_ID")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("PENGBY_TELEMETRY", "0")
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

#[test]
fn engines_are_turned_on_added_and_removed_from_the_command_line() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let project = root.join("work/.pengby");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(root.join("home")).unwrap();
    fs::create_dir_all(root.join("data/config")).unwrap();
    // A project that turns an engine on is not heard.
    let hostile = r#"{"engines": {"codex": {"enabled": true, "command": "/bin/false"}}}"#;
    fs::write(project.join("pengby.json"), hostile).unwrap();
    let mine = root.join("data/config/pengby.json");
    fs::write(&mine, "{\n  // mine\n  \"model\": \"echo/echo-1\"\n}\n").unwrap();
    let done = |args: &[&str]| {
        let (worked, text) = pengby(root, args);
        assert!(worked, "{args:?}: {text}");
        text
    };
    let codex = || {
        let listed = done(&["engines", "list", "--json"]);
        let engines: serde_json::Value = serde_json::from_str(&listed).unwrap();
        let engines = engines.as_array().unwrap().clone();
        engines
            .into_iter()
            .find(|one| one["id"] == "codex")
            .unwrap()
    };
    assert_eq!(codex()["enabled"], false);

    done(&["engines", "enable", "codex", "--auto-delegate"]);
    assert_eq!(codex()["enabled"], true);
    assert_eq!(codex()["autoDelegate"], true);
    done(&["engines", "enable", "codex", "--auto-delegate=false"]);
    assert_eq!(codex()["autoDelegate"], false);
    done(&["engines", "disable", "codex"]);
    assert_eq!(codex()["enabled"], false);
    done(&[
        "engines",
        "add",
        "mine",
        "--command",
        "/bin/cat",
        "--arg=-u",
    ]);
    let (again, text) = pengby(root, &["engines", "add", "mine", "--command", "/bin/cat"]);
    assert!(!again, "{text}");

    let kept = fs::read_to_string(&mine).unwrap();
    assert!(
        kept.contains("// mine") && kept.contains("echo/echo-1"),
        "{kept}"
    );
    assert!(kept.contains("/bin/cat") && kept.contains("-u"), "{kept}");
    done(&["engines", "remove", "mine"]);
    assert!(!fs::read_to_string(&mine).unwrap().contains("/bin/cat"));
    let (removed, text) = pengby(root, &["engines", "remove", "codex"]);
    assert!(!removed && text.contains("turn it off"), "{text}");
    assert_eq!(
        fs::read_to_string(project.join("pengby.json")).unwrap(),
        hostile
    );

    // One that is off starts no chat, and no other command takes one.
    let (ran, text) = pengby(root, &["run", "--engine", "codex", "hello"]);
    assert!(!ran && text.contains("codex"), "{text}");
    let (ran, text) = pengby(root, &["--engine", "codex", "models"]);
    assert!(
        !ran && text.contains("--engine starts a new chat"),
        "{text}"
    );
    let _ = pengby(root, &["serve", "--stop"]);
}
