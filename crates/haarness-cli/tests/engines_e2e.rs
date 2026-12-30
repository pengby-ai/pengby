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
        // Only these engines are here, wherever this runs.
        .env("PENGBY_CLAUDE_CODE_PATH", root.join("claude"))
        .env("PENGBY_CODEX_PATH", root.join("codex"))
        .env("PENGBY_ANTIGRAVITY_PATH", root.join("agy"))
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

#[cfg(unix)]
#[test]
fn engines_found_signed_in_are_on_without_any_settings() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let home = root.join("home");
    for folder in ["work", "home/.codex", "data"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for program in ["claude", "codex"] {
        let program = root.join(program);
        fs::write(&program, "#!/bin/sh\necho 'engine 1.2.3'\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // Codex is signed in; Claude Code is only installed.
    fs::write(home.join(".codex/auth.json"), "{}").unwrap();
    fs::write(home.join(".claude.json"), r#"{"projects": {}}"#).unwrap();
    let done = |args: &[&str]| {
        let (worked, text) = pengby(root, args);
        assert!(worked, "{args:?}: {text}");
        text
    };
    let state = |id: &str| {
        let listed = done(&["engines", "list"]);
        let row = listed.lines().find(|row| row.starts_with(id)).unwrap();
        // The id, the state, then the engine's name and what is known of it.
        row[id.len()..].trim_start()[..10].trim_end().to_owned()
    };
    assert_eq!(state("codex"), "on (auto)");
    assert_eq!(state("claude-code"), "off");
    assert_eq!(state("antigravity"), "not found");
    let listed = done(&["engines", "list"]);
    assert!(
        listed.contains("pengby engines disable codex") && !listed.contains("engines enable"),
        "{listed}"
    );
    let settings = root.join("data/config/pengby.json");
    assert!(!settings.exists(), "listing them writes nothing");

    done(&["engines", "disable", "codex"]);
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(written["engines"]["codex"]["enabled"], false);
    assert_eq!(state("codex"), "off");
    done(&["engines", "enable", "codex"]);
    assert_eq!(state("codex"), "on");
}

#[test]
fn an_agent_set_to_run_on_an_engine_opens_nothing_and_says_what_does_not_hold() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let agents = root.join("work/.pengby/agents");
    for folder in [agents.clone(), root.join("home"), root.join("data")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(
        agents.join("gardener.md"),
        "---\ndescription: Prunes\nengine: codex\ncommand: touch opened\nenabled: true\nsteps: 4\n---\nPrune.\n",
    )
    .unwrap();
    let done = |args: &[&str]| {
        let (worked, text) = pengby(root, args);
        assert!(worked, "{args:?}: {text}");
        text
    };
    let row = |name: &str| {
        let listed = done(&["agent", "list"]);
        let row = listed.lines().find(|row| row.starts_with(name));
        row.unwrap_or_else(|| panic!("no {name} in {listed}"))
            .to_owned()
    };
    assert!(row("gardener").contains("engine=codex"));
    let checked = done(&["doctor"]);
    assert!(
        checked
            .lines()
            .any(|line| line.starts_with("config notice: agent ")
                && line.contains("runs on codex")
                && line.ends_with(" steps")),
        "{checked}"
    );

    // The file turns nothing on, and nothing answers in the engine's place.
    // What stands in the way is that Codex is not here, not that it is off.
    let (worked, text) = pengby(root, &["run", "--agent", "gardener", "Prune the roses"]);
    assert!(
        !worked && text.contains("Agent \"gardener\" runs on Codex, which was not found"),
        "{text}"
    );
    assert!(!root.join("work/opened").exists());
    let (worked, text) = pengby(root, &["run", "--engine", "codex", "Prune the roses"]);
    assert!(
        !worked && text.contains("Codex is not installed") && !text.contains("engines enable"),
        "{text}"
    );

    // `doctor` says so before anyone runs into it, and of a name no engine has.
    fs::write(
        agents.join("typist.md"),
        "---\ndescription: Types\nengine: codxe\n---\nType.\n",
    )
    .unwrap();
    let checked = done(&["doctor"]);
    let notice = |agent: &str| {
        let opening = format!("config notice: agent \"{agent}\" cannot run: ");
        let line = checked.lines().find_map(|line| line.strip_prefix(&opening));
        line.unwrap_or_else(|| panic!("nothing of {agent} in {checked}"))
            .to_owned()
    };
    assert!(notice("gardener").starts_with("Codex is not installed"));
    assert!(notice("typist").starts_with("There is no engine \"codxe\" here."));
    fs::remove_file(agents.join("typist.md")).unwrap();

    done(&[
        "agent",
        "create",
        "second-look",
        "--description",
        "Looks again",
        "--runs-on",
        "codex",
        "--prompt",
        "Look again.",
    ]);
    assert!(row("second-look").contains("engine=codex"));
    let _ = pengby(root, &["serve", "--stop"]);
}
