use super::*;

fn packaged(publisher: &str, version: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(
        "extension/package.json",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    let manifest = json!({"publisher": publisher, "name": "pengby-vscode", "version": version});
    zip.write_all(manifest.to_string().as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn an_editors_list_names_the_extension_whatever_else_it_holds() {
    let listed = "Extensions installed on this computer:\nother.pengby-vscode@9.9.9\nPengby.pengby-vscode@0.1.30\n";
    assert_eq!(version_in(listed).as_deref(), Some("0.1.30"));
    assert_eq!(version_in("other.tool@1.0.0\n"), None);
    assert_eq!(version_in(""), None);
}

#[test]
fn only_pengbys_own_package_is_taken() {
    assert_eq!(version_of(&packaged("pengby", "1.2.3")).unwrap(), "1.2.3");
    let error = version_of(&packaged("someone", "1.2.3")).unwrap_err();
    assert!(
        error.to_string().contains("someone.pengby-vscode"),
        "{error}"
    );
    assert!(version_of(b"no archive").is_err());
}

#[test]
fn the_extension_comes_from_the_file_named_then_the_program_then_its_folder() {
    static BUILT_IN: &[u8] = b"PK";
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("pengby");
    assert_eq!(Package::find(None, None, Some(&program)), None);
    let beside = folder.path().join(PACKAGE);
    fs::write(&beside, packaged("pengby", "1.0.0")).unwrap();
    assert_eq!(
        Package::find(None, None, Some(&program)),
        Some(Package::File(beside))
    );
    assert_eq!(
        Package::find(None, Some(BUILT_IN), Some(&program)),
        Some(Package::BuiltIn(BUILT_IN))
    );
    let given = Path::new("mine.vsix");
    assert_eq!(
        Package::find(Some(given), Some(BUILT_IN), Some(&program)),
        Some(Package::File(given.into()))
    );
}

#[test]
fn a_checkouts_package_is_built_again_once_its_sources_change() {
    let checkout = tempfile::tempdir().unwrap();
    let program = checkout.path().join("target/debug/pengby");
    let sources = checkout.path().join("sdks/vscode");
    fs::create_dir_all(sources.join("src/webview")).unwrap();
    assert_eq!(Package::find(None, None, Some(&program)), None);
    fs::write(sources.join("package.json"), "{}").unwrap();
    let source = sources.join("src/webview/main.ts");
    fs::write(&source, "").unwrap();
    assert_eq!(
        Package::find(None, None, Some(&program)),
        Some(Package::ToBuild(sources.clone()))
    );
    let file = sources.join(PACKAGE);
    fs::write(&file, packaged("pengby", "1.0.0")).unwrap();
    let at = |file: &Path, seconds: u64| {
        fs::File::options()
            .append(true)
            .open(file)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(seconds))
            .unwrap();
    };
    at(&file, 60);
    assert_eq!(
        Package::find(None, None, Some(&program)),
        Some(Package::File(file))
    );
    at(&source, 120);
    assert_eq!(
        Package::find(None, None, Some(&program)),
        Some(Package::ToBuild(sources))
    );
}

#[test]
fn a_missing_editor_is_explained() {
    let error = found(&Places::default(), Choice::Cursor)
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("Cursor was not found.") && error.contains("https://cursor.com"),
        "{error}"
    );
    assert!(!error.contains("Windsurf"), "{error}");
    let error = found(&Places::default(), Choice::All)
        .unwrap_err()
        .to_string();
    assert_eq!(error.lines().count(), 3, "{error}");
}

#[cfg(unix)]
mod with_editors {
    use super::*;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    /// Stands in for an editor's command line: keeps its extensions in a file beside itself, and every call's
    /// arguments, one a line, in another.
    const EDITOR: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
printf '%s\n' "$@" >> "$here/calls"
touch "$here/list"
case "$1" in
  --list-extensions) echo "other.tool@4.5.6"; cat "$here/list" ;;
  --install-extension)
    [ -e "$here/broken" ] && { echo "Error: the disk is full" >&2; exit 1; }
    [ -e "$here/silent" ] && exit 0
    cp "$2" "$here/received"
    echo "pengby.pengby-vscode@$(cat "$here/version")" > "$here/list" ;;
  --uninstall-extension) : > "$here/list" ;;
esac
"#;

    fn editor(folder: &Path, name: &str) -> PathBuf {
        fs::create_dir_all(folder).unwrap();
        let file = folder.join(name);
        fs::write(&file, EDITOR).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(folder.join("version"), "1.2.3").unwrap();
        file
    }

    fn on_path(folders: &[&Path]) -> Places {
        Places {
            path: folders.iter().map(|folder| folder.to_path_buf()).collect(),
            ..Places::default()
        }
    }

    #[test]
    fn editors_are_found_on_path_and_inside_their_apps() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let bin = root.join("bin");
        let apps = root.join("Applications");
        let inside = |app: &str| apps.join(app).join("Contents/Resources/app/bin");
        let cursor = editor(&inside("Cursor.app"), "cursor");
        fs::create_dir_all(&bin).unwrap();
        // Cursor's own `code`, as its installer can put it on PATH.
        symlink(editor(&inside("Cursor.app"), "code"), bin.join("code")).unwrap();
        // Not a program.
        fs::write(bin.join("windsurf"), "").unwrap();
        let places = Places {
            path: vec![bin.clone()],
            applications: vec![apps.clone()],
            programs: Vec::new(),
        };
        let [vscode, cursor_editor, windsurf] = &EDITORS;
        assert_eq!(places.find(vscode), None);
        assert_eq!(places.find(cursor_editor), Some(cursor));
        assert_eq!(places.find(windsurf), None);
        let code = editor(&inside("Visual Studio Code.app"), "code");
        assert_eq!(places.find(vscode), Some(code));
        fs::remove_file(bin.join("code")).unwrap();
        let first = editor(&bin, "code");
        assert_eq!(places.find(vscode), Some(first));
    }

    #[tokio::test]
    async fn installing_updating_and_removing_go_through_the_editor() {
        let root = tempfile::tempdir().unwrap();
        // The name would do harm in a shell.
        let odd = root.path().join("a $(touch gone) 'b'");
        fs::create_dir_all(&odd).unwrap();
        let vsix = odd.join("the package.vsix");
        let bytes = packaged("pengby", "1.2.3");
        fs::write(&vsix, &bytes).unwrap();
        let bin = root.path().join("bin");
        editor(&bin, "code");
        let places = on_path(&[&bin]);
        let package = || Some(Package::File(vsix.clone()));
        let mut said = Vec::new();
        let mut say = |line: String| said.push(line);
        install(&places, Choice::All, package(), &mut say)
            .await
            .unwrap();
        install(&places, Choice::Vscode, package(), &mut say)
            .await
            .unwrap();
        fs::write(bin.join("list"), "pengby.pengby-vscode@1.0.0\n").unwrap();
        install(&places, Choice::Vscode, package(), &mut say)
            .await
            .unwrap();
        assert_eq!(fs::read(bin.join("received")).unwrap(), bytes);
        let calls = fs::read_to_string(bin.join("calls")).unwrap();
        assert!(
            calls.contains(&format!(
                "--install-extension\n{}\n--force\n",
                vsix.display()
            )),
            "{calls}"
        );
        uninstall(&places, Choice::All, &mut say).await.unwrap();
        uninstall(&places, Choice::All, &mut say).await.unwrap();
        said.retain(|line| line.starts_with("VS Code"));
        assert_eq!(
            said,
            [
                "VS Code: added Pengby 1.2.3.",
                "VS Code: Pengby 1.2.3 installed again.",
                "VS Code: Pengby 1.0.0 replaced with 1.2.3.",
                "VS Code: removed Pengby 1.2.3.",
                "VS Code: Pengby was not installed.",
            ]
        );
        assert!(!root.path().join("gone").exists() && !Path::new("gone").exists());
    }

    #[tokio::test]
    async fn one_editor_that_fails_does_not_keep_the_others_from_it() {
        static BUILT_IN: std::sync::LazyLock<Vec<u8>> =
            std::sync::LazyLock::new(|| packaged("pengby", "1.2.3"));
        let root = tempfile::tempdir().unwrap();
        let (one, two, three) = (
            root.path().join("1"),
            root.path().join("2"),
            root.path().join("3"),
        );
        editor(&one, "code");
        editor(&two, "cursor");
        editor(&three, "windsurf");
        fs::write(one.join("broken"), "").unwrap();
        fs::write(three.join("silent"), "").unwrap();
        let mut said = Vec::new();
        let error = install(
            &on_path(&[&one, &two, &three]),
            Choice::All,
            Some(Package::BuiltIn(BUILT_IN.as_slice())),
            &mut |line| said.push(line),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Pengby could not be added to VS Code and Windsurf."
        );
        assert_eq!(
            said[..3],
            [
                "VS Code: Error: the disk is full",
                "Cursor: added Pengby 1.2.3.",
                "Windsurf: the editor reported no error, but does not list Pengby 1.2.3.",
            ]
        );
        // The copy written for the editors is gone again.
        let calls = fs::read_to_string(two.join("calls")).unwrap();
        let file = calls.lines().find(|line| line.ends_with(PACKAGE)).unwrap();
        assert!(!Path::new(file).parent().unwrap().exists(), "{file}");
        assert_eq!(fs::read(two.join("received")).unwrap(), *BUILT_IN);
    }

    #[tokio::test]
    async fn status_tells_an_editor_without_the_extension_from_one_that_is_behind() {
        let root = tempfile::tempdir().unwrap();
        let (one, two) = (root.path().join("1"), root.path().join("2"));
        editor(&one, "code");
        editor(&two, "cursor");
        fs::write(two.join("list"), "pengby.pengby-vscode@1.0.0\n").unwrap();
        let vsix = root.path().join(PACKAGE);
        fs::write(&vsix, packaged("pengby", "1.2.3")).unwrap();
        let places = on_path(&[&one, &two]);
        let found = status(&places, Some(&Package::File(vsix.clone()))).await;
        assert_eq!(found["extension"]["version"], "1.2.3");
        assert_eq!(found["editors"][0]["extensionVersion"], Value::Null);
        assert_eq!(found["editors"][1]["extensionVersion"], "1.0.0");
        assert_eq!(found["editors"][2]["commandLine"], Value::Null);
        assert_eq!(
            status_lines(&found),
            [
                format!("Extension  1.2.3, from {}", vsix.display()),
                format!(
                    "VS Code    Pengby is not installed ({})",
                    one.join("code").display()
                ),
                format!(
                    "Cursor     Pengby 1.0.0, not the version offered here ({})",
                    two.join("cursor").display()
                ),
                "Windsurf   not found".into(),
                String::new(),
                "Add it with: pengby ide install".into(),
            ]
        );
        let bare = status_lines(&status(&Places::default(), None).await);
        assert_eq!(
            bare[0],
            "Extension  not part of this Pengby; install one with --vsix"
        );
        assert_eq!(bare.len(), 4);
    }

    #[tokio::test]
    async fn an_editor_that_hangs_is_given_up_on() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("code");
        fs::write(&file, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let error = output(&file, &[], None, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("did not finish"), "{error}");
    }
}
