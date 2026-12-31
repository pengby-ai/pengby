//! Records the commit this binary was built from as `PENGBY_BUILD_COMMIT`
//! (`<short sha>`, plus `-dirty` when tracked files had uncommitted changes)
//! for the startup log line. Without git, or outside this repository's own
//! checkout, the variable is left unset and the binary logs `unknown`. That
//! part never fails the build.
//!
//! A release build (`PENGBY_RELEASE_BUILD=1`) from a clean checkout also
//! names itself as `PENGBY_BUILD_ID` (`<version>+<short sha>`). Every copy
//! of that binary, the CLI's and the one inside Desktop alike, is then the
//! same build to the others, though each is a file of its own. Any other
//! build has no name and is known by its executable file alone, so a
//! development rebuild still counts as a new build.
//!
//! Release builds also set `PENGBY_EMBED_BROWSER_EXTENSION` to the built
//! Pengby for Chrome (`apps/browser-extension/dist/chrome`), which is then
//! included in the binary for `pengby browser setup`. A folder that cannot
//! be embedded fails the build. Without the variable nothing is embedded and
//! nothing about the extension makes a build run again.
//!
//! `PENGBY_EMBED_VSCODE_EXTENSION` does the same with the packaged extension
//! for VS Code, Cursor and Windsurf (`sdks/vscode/pengby-vscode.vsix`), for
//! `pengby ide install`.

#[path = "build/browser_extension.rs"]
mod browser_extension;

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/browser_extension.rs");
    embed_browser_extension();
    embed_vscode_extension();
    let Some(manifest) = env::var_os("CARGO_MANIFEST_DIR").map(PathBuf::from) else {
        return;
    };
    if let Some(commit) = commit(&manifest) {
        println!("cargo:rustc-env=HAARNESS_BUILD_COMMIT={commit}");
        // A tree with uncommitted changes is no release, whatever it is called.
        if release_build() && !commit.ends_with("-dirty") {
            let version = env::var("CARGO_PKG_VERSION").expect("Cargo sets CARGO_PKG_VERSION");
            println!("cargo:rustc-env=HAARNESS_BUILD_ID={version}+{commit}");
        }
    }
}

/// A setting of the build: `PENGBY_<name>`, or the former `HAARNESS_<name>`.
fn setting(name: &str) -> Option<std::ffi::OsString> {
    ["PENGBY", "HAARNESS"]
        .into_iter()
        .map(|prefix| format!("{prefix}_{name}"))
        .inspect(|name| println!("cargo:rerun-if-env-changed={name}"))
        .filter_map(env::var_os)
        .find(|value| !value.is_empty())
}

fn release_build() -> bool {
    setting("RELEASE_BUILD").is_some_and(|value| value != "0")
}

/// Writes `$OUT_DIR/browser_extension.rs` for `src/browser/embedded.rs`.
fn embed_browser_extension() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"))
        .join("browser_extension.rs");
    let source = match setting("EMBED_BROWSER_EXTENSION") {
        Some(folder) => {
            let folder = PathBuf::from(folder);
            // A directory is scanned whole: any file added, removed or rebuilt.
            println!("cargo:rerun-if-changed={}", folder.display());
            browser_extension::source(&folder).unwrap_or_else(|error| {
                panic!("cannot embed Pengby for Chrome: {error}");
            })
        }
        None => browser_extension::empty(),
    };
    write_if_new(&out, &source);
}

/// Writes `$OUT_DIR/vscode_extension.rs` for `src/ide.rs`.
fn embed_vscode_extension() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"))
        .join("vscode_extension.rs");
    let value = match setting("EMBED_VSCODE_EXTENSION").map(PathBuf::from) {
        Some(file) => {
            println!("cargo:rerun-if-changed={}", file.display());
            let packaged = file.is_absolute()
                && fs::read(&file).is_ok_and(|bytes| bytes.starts_with(b"PK\x03\x04"));
            assert!(
                packaged,
                "cannot embed the VS Code extension: {} must be the absolute path of a .vsix \
                 (npm run package in sdks/vscode)",
                file.display()
            );
            format!("Some(include_bytes!({:?}))", file.display().to_string())
        }
        None => "None".into(),
    };
    write_if_new(
        &out,
        &format!("pub(super) static VSIX: Option<&[u8]> = {value};\n"),
    );
}

fn write_if_new(out: &Path, source: &str) {
    if fs::read_to_string(out).ok().as_deref() != Some(source) {
        fs::write(out, source).expect("cannot write the source of an embedded extension");
    }
}

fn commit(manifest: &Path) -> Option<String> {
    // A source tree without a `.git` of its own, unpacked inside another
    // repository, would read that repository's commit. Only this workspace's
    // own checkout counts.
    let top = git(manifest, &["rev-parse", "--show-toplevel"])?;
    let workspace = manifest.parent()?.parent()?;
    if fs::canonicalize(top).ok()? != fs::canonicalize(workspace).ok()? {
        return None;
    }
    watch_head(manifest);
    let sha = git(manifest, &["rev-parse", "--short=12", "HEAD"])?;
    // `--no-optional-locks` keeps the probe from rewriting the index under a
    // concurrent git command. The flag reflects the tree when this script last
    // ran: HEAD moves rerun it, file edits alone do not.
    let dirty = git(
        manifest,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=no",
        ],
    )
    .is_some();
    Some(if dirty { format!("{sha}-dirty") } else { sha })
}

/// Rerun when HEAD moves: a checkout rewrites HEAD, a commit rewrites the
/// branch ref, and `git pack-refs` moves refs into `packed-refs`. Worktrees
/// keep HEAD per worktree and refs in the common directory; `--git-path`
/// resolves both. Only existing paths are watched, since Cargo reruns a
/// script on every build for a missing one.
fn watch_head(manifest: &Path) {
    let path = |name: &str| {
        git(manifest, &["rev-parse", "--git-path", name])
            .map(|path| manifest.join(path))
            .filter(|path| path.exists())
    };
    let mut watched = vec![path("HEAD"), path("packed-refs")];
    if let Some(reference) = git(manifest, &["symbolic-ref", "-q", "HEAD"]) {
        // A packed branch has no loose file until its next commit; its folder
        // changes when that file appears.
        let loose =
            git(manifest, &["rev-parse", "--git-path", &reference]).map(|path| manifest.join(path));
        watched.push(loose.and_then(|loose| {
            loose
                .ancestors()
                .find(|ancestor| ancestor.exists())
                .map(Path::to_path_buf)
        }));
    }
    for path in watched.into_iter().flatten() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

/// Trimmed standard output of a successful, non-empty git command.
fn git(manifest: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(manifest)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}
