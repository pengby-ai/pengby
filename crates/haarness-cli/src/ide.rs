//! `pengby ide`: puts the Pengby extension into VS Code, Cursor and Windsurf, and takes it out again. Everything goes
//! through each editor's own command line (`code`, `cursor`, `windsurf`), with arguments passed as a list and a limit
//! on how long it may take; Pengby never writes into an editor's folders itself.
//!
//! The extension comes from the first of: `--vsix`, the copy a release build carries (`build.rs` embeds the file
//! `PENGBY_EMBED_VSCODE_EXTENSION` names), `pengby-vscode.vsix` beside this program, and, for a program built in a
//! checkout, that checkout's `sdks/vscode`, packaged first when its sources are newer than its package.

use anyhow::{Context as _, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{Cursor, Read as _, Write as _},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime},
};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/vscode_extension.rs"));
}

const EXTENSION: &str = "pengby.pengby-vscode";
const PACKAGE: &str = "pengby-vscode.vsix";
/// Listing starts the editor's program once; a busy computer takes its time over that.
const LIST_LIMIT: Duration = Duration::from_secs(60);
const CHANGE_LIMIT: Duration = Duration::from_secs(180);
const BUILD_LIMIT: Duration = Duration::from_secs(600);
/// The extension is well under a megabyte; anything near this is another file.
const MOST_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Args)]
pub struct IdeArgs {
    #[command(subcommand)]
    command: Option<IdeCommand>,
}

#[derive(Debug, Clone, Subcommand)]
enum IdeCommand {
    /// Add the Pengby extension to your editors, or update it.
    Install {
        /// The editor to add it to; every one found when left out.
        #[arg(long, value_enum, default_value_t)]
        editor: Choice,
        /// Install this .vsix file instead of the extension that came with Pengby.
        #[arg(long, value_name = "FILE")]
        vsix: Option<PathBuf>,
    },
    /// Show which editors are here and which have the extension.
    Status {
        /// Print the status as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Remove the Pengby extension from your editors.
    Uninstall {
        /// The editor to remove it from; every one that has it when left out.
        #[arg(long, value_enum, default_value_t)]
        editor: Choice,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
enum Choice {
    Vscode,
    Cursor,
    Windsurf,
    #[default]
    All,
}

#[derive(Debug, PartialEq, Eq)]
struct Editor {
    choice: Choice,
    id: &'static str,
    name: &'static str,
    /// Its command line's name.
    command: &'static str,
    mac_app: &'static str,
    /// Its command line inside a Windows programs folder.
    windows: &'static str,
    website: &'static str,
}

const EDITORS: [Editor; 3] = [
    Editor {
        choice: Choice::Vscode,
        id: "vscode",
        name: "VS Code",
        command: "code",
        mac_app: "Visual Studio Code.app",
        windows: "Microsoft VS Code/bin/code.cmd",
        website: "https://code.visualstudio.com",
    },
    Editor {
        choice: Choice::Cursor,
        id: "cursor",
        name: "Cursor",
        command: "cursor",
        mac_app: "Cursor.app",
        windows: "cursor/resources/app/bin/cursor.cmd",
        website: "https://cursor.com",
    },
    Editor {
        choice: Choice::Windsurf,
        id: "windsurf",
        name: "Windsurf",
        command: "windsurf",
        mac_app: "Windsurf.app",
        windows: "Windsurf/bin/windsurf.cmd",
        website: "https://windsurf.com",
    },
];

impl Editor {
    fn chosen(choice: Choice) -> impl Iterator<Item = &'static Self> {
        EDITORS
            .iter()
            .filter(move |editor| choice == Choice::All || editor.choice == choice)
    }

    /// What to do when its command line is not here.
    fn missing(&self) -> String {
        let Self {
            name,
            command,
            website,
            ..
        } = self;
        let have = if cfg!(target_os = "macos") {
            format!(
                "move it to Applications, or run \"Shell Command: Install '{command}' command in PATH\" from its Command Palette"
            )
        } else {
            format!("put the folder with its `{command}` command on PATH")
        };
        format!("{name} was not found. Get it from {website}; if you have it already, {have}.")
    }

    /// Whether `path` lies in another editor's own folder: Cursor and Windsurf can put a `code` of theirs on PATH.
    fn is_anothers(&self, path: &Path) -> bool {
        let parts: Vec<String> = fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_owned())
            .components()
            .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
            .collect();
        EDITORS
            .iter()
            .filter(|other| other.id != self.id)
            .any(|other| {
                parts.windows(2).any(|pair| {
                    pair[0] == other.mac_app.to_lowercase()
                        || (pair[0] == other.id && matches!(pair[1].as_str(), "resources" | "bin"))
                })
            })
    }
}

/// The folders editors are looked for in.
#[derive(Debug, Default)]
struct Places {
    path: Vec<PathBuf>,
    /// macOS application folders.
    applications: Vec<PathBuf>,
    /// Windows programs folders.
    programs: Vec<PathBuf>,
}

impl Places {
    fn here() -> Self {
        let folder = |name: &str| env::var_os(name).map(PathBuf::from);
        Self {
            path: env::var_os("PATH")
                .iter()
                .flat_map(env::split_paths)
                .filter(|folder| folder.is_absolute())
                .collect(),
            applications: if cfg!(target_os = "macos") {
                std::iter::once(PathBuf::from("/Applications"))
                    .chain(haarness_protocol::home_dir().map(|home| home.join("Applications")))
                    .collect()
            } else {
                Vec::new()
            },
            programs: if cfg!(windows) {
                folder("LOCALAPPDATA")
                    .map(|local| local.join("Programs"))
                    .into_iter()
                    .chain(folder("ProgramFiles"))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    /// The editor's command line: the one on PATH, else the one inside the installed app.
    fn find(&self, editor: &Editor) -> Option<PathBuf> {
        let name = if cfg!(windows) {
            format!("{}.cmd", editor.command)
        } else {
            editor.command.to_owned()
        };
        self.path
            .iter()
            .map(|folder| folder.join(&name))
            .chain(self.applications.iter().map(|folder| {
                folder
                    .join(editor.mac_app)
                    .join("Contents/Resources/app/bin")
                    .join(editor.command)
            }))
            .chain(
                self.programs
                    .iter()
                    .map(|folder| folder.join(editor.windows)),
            )
            .find(|file| runnable(file) && !editor.is_anothers(file))
    }
}

fn runnable(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(file)
            .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    file.is_file()
}

/// Runs a program to its end; its output, or an error with what it said.
async fn output(
    program: &Path,
    args: &[&OsStr],
    folder: Option<&Path>,
    limit: Duration,
) -> Result<String> {
    let name = program
        .file_stem()
        .unwrap_or(program.as_os_str())
        .to_string_lossy()
        .into_owned();
    let mut command = tokio::process::Command::new(program);
    haarness_protocol::process::without_window(command.as_std_mut());
    if let Some(folder) = folder {
        command.current_dir(folder);
    }
    let ran = command
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let ran = tokio::time::timeout(limit, ran)
        .await
        .map_err(|_| {
            anyhow!(
                "{name} did not finish within {} seconds and was stopped.",
                limit.as_secs()
            )
        })?
        .with_context(|| format!("{} could not be started", program.display()))?;
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    if ran.status.success() {
        return Ok(said);
    }
    let complaint = String::from_utf8_lossy(&ran.stderr);
    let lines: Vec<&str> = complaint
        .lines()
        .chain(said.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        bail!("{name} failed and gave no reason ({}).", ran.status);
    }
    bail!("{}", lines[lines.len().saturating_sub(12)..].join("\n"));
}

/// The version of the extension an editor has.
async fn installed(cli: &Path) -> Result<Option<String>> {
    let listed = output(
        cli,
        &["--list-extensions", "--show-versions"].map(OsStr::new),
        None,
        LIST_LIMIT,
    )
    .await?;
    Ok(version_in(&listed))
}

fn version_in(listed: &str) -> Option<String> {
    listed.lines().find_map(|line| {
        let (id, version) = line.trim().split_once('@')?;
        id.eq_ignore_ascii_case(EXTENSION)
            .then(|| version.to_owned())
    })
}

/// Where the extension comes from.
#[derive(Debug, PartialEq, Eq)]
enum Package {
    File(PathBuf),
    BuiltIn(&'static [u8]),
    /// A checkout's `sdks/vscode` whose package is missing or older than its sources.
    ToBuild(PathBuf),
}

impl Package {
    fn find(
        given: Option<&Path>,
        built_in: Option<&'static [u8]>,
        program: Option<&Path>,
    ) -> Option<Self> {
        if let Some(file) = given {
            return Some(Self::File(file.to_owned()));
        }
        if let Some(bytes) = built_in {
            return Some(Self::BuiltIn(bytes));
        }
        let program = program?;
        let beside = program.with_file_name(PACKAGE);
        if beside.is_file() {
            return Some(Self::File(beside));
        }
        let sources = program
            .ancestors()
            .find(|folder| folder.file_name() == Some(OsStr::new("target")))?
            .with_file_name("sdks")
            .join("vscode");
        if !sources.join("package.json").is_file() {
            return None;
        }
        let packaged = sources.join(PACKAGE);
        let current = modified(&packaged).is_some_and(|built| {
            [
                "src",
                "media",
                "build",
                "package.json",
                "README.md",
                "LICENSE",
                "../typescript/src",
            ]
            .iter()
            .filter_map(|part| newest(&sources.join(part)))
            .all(|changed| changed <= built)
        });
        Some(if current {
            Self::File(packaged)
        } else {
            Self::ToBuild(sources)
        })
    }

    /// Its version, when it is a package already.
    fn version(&self) -> Result<Option<String>> {
        match self {
            Self::File(file) => {
                let size = fs::metadata(file)
                    .with_context(|| format!("cannot read {}", file.display()))?
                    .len();
                if size > MOST_BYTES {
                    bail!(
                        "{} is too large to be the Pengby extension.",
                        file.display()
                    );
                }
                let bytes =
                    fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
                version_of(&bytes)
                    .with_context(|| format!("{} is not the Pengby extension", file.display()))
                    .map(Some)
            }
            Self::BuiltIn(bytes) => version_of(bytes).map(Some),
            Self::ToBuild(_) => Ok(None),
        }
    }
}

fn modified(file: &Path) -> Option<SystemTime> {
    fs::metadata(file).ok()?.modified().ok()
}

/// When anything at or below `path` last changed.
fn newest(path: &Path) -> Option<SystemTime> {
    let own = modified(path);
    if !path.is_dir() {
        return own;
    }
    fs::read_dir(path)
        .ok()?
        .flatten()
        .filter_map(|entry| newest(&entry.path()))
        .chain(own)
        .max()
}

/// The version of the packaged extension in `bytes`.
fn version_of(bytes: &[u8]) -> Result<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("not a .vsix file")?;
    let mut manifest = String::new();
    archive
        .by_name("extension/package.json")
        .context("no extension/package.json in it")?
        .take(1024 * 1024)
        .read_to_string(&mut manifest)?;
    let manifest: Value = serde_json::from_str(&manifest)?;
    let word = |key: &str| manifest[key].as_str().unwrap_or_default();
    let id = format!("{}.{}", word("publisher"), word("name"));
    if !id.eq_ignore_ascii_case(EXTENSION) {
        bail!("it holds the extension {id}");
    }
    Ok(word("version").to_owned())
}

async fn build(sources: &Path) -> Result<PathBuf> {
    let npm = npm().ok_or_else(|| {
        anyhow!(
            "The extension in {} has to be built first, which needs Node.js (https://nodejs.org).",
            sources.display()
        )
    })?;
    println!("Building the extension from {}…", sources.display());
    let steps: [&[&str]; 2] = [&["ci", "--no-audit", "--no-fund"], &["run", "package"]];
    let skip = usize::from(sources.join("node_modules").is_dir());
    for step in &steps[skip..] {
        let args: Vec<&OsStr> = step.iter().map(OsStr::new).collect();
        output(&npm, &args, Some(sources), BUILD_LIMIT)
            .await
            .context("the extension could not be built")?;
    }
    Ok(sources.join(PACKAGE))
}

fn npm() -> Option<PathBuf> {
    let name = if cfg!(windows) { "npm.cmd" } else { "npm" };
    env::split_paths(&env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|file| runnable(file))
}

/// A file an editor can install from; one written for this run goes with the value.
struct Ready {
    file: PathBuf,
    version: String,
    written: Option<PathBuf>,
}

impl Drop for Ready {
    fn drop(&mut self) {
        if let Some(folder) = &self.written {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

async fn ready(package: Package) -> Result<Ready> {
    let package = match package {
        Package::ToBuild(sources) => Package::File(build(&sources).await?),
        other => other,
    };
    let version = package.version()?.unwrap_or_default();
    match package {
        Package::BuiltIn(bytes) => {
            let folder = env::temp_dir().join(format!("pengby-ide-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&folder)
                .with_context(|| format!("cannot create {}", folder.display()))?;
            let made = Ready {
                file: folder.join(PACKAGE),
                version,
                written: Some(folder),
            };
            fs::File::create_new(&made.file)?.write_all(bytes)?;
            Ok(made)
        }
        // The editor may not run in this folder.
        Package::File(file) => Ok(Ready {
            file: std::path::absolute(&file)?,
            version,
            written: None,
        }),
        Package::ToBuild(_) => unreachable!("built above"),
    }
}

/// Adds the extension to one editor and checks that the editor lists it.
async fn add(cli: &Path, ready: &Ready) -> Result<String> {
    let before = installed(cli).await?;
    output(
        cli,
        &[
            OsStr::new("--install-extension"),
            ready.file.as_os_str(),
            OsStr::new("--force"),
        ],
        None,
        CHANGE_LIMIT,
    )
    .await?;
    let version = &ready.version;
    if installed(cli).await?.as_ref() != Some(version) {
        bail!("the editor reported no error, but does not list Pengby {version}.");
    }
    Ok(match before {
        None => format!("added Pengby {version}."),
        Some(before) if before == *version => format!("Pengby {version} installed again."),
        Some(before) => format!("Pengby {before} replaced with {version}."),
    })
}

/// Removes the extension from one editor; `None` when it was not there.
async fn remove(cli: &Path) -> Result<Option<String>> {
    let Some(version) = installed(cli).await? else {
        return Ok(None);
    };
    output(
        cli,
        &["--uninstall-extension", EXTENSION].map(OsStr::new),
        None,
        CHANGE_LIMIT,
    )
    .await?;
    if installed(cli).await?.is_some() {
        bail!("the editor reported no error, but still lists Pengby {version}.");
    }
    Ok(Some(format!("removed Pengby {version}.")))
}

/// The chosen editors that are here. Naming one that is not is an error; so is finding none at all.
fn found(places: &Places, choice: Choice) -> Result<Vec<(&'static Editor, PathBuf)>> {
    let found: Vec<_> = Editor::chosen(choice)
        .filter_map(|editor| Some((editor, places.find(editor)?)))
        .collect();
    if found.is_empty() {
        let missing: Vec<String> = Editor::chosen(choice).map(Editor::missing).collect();
        bail!("{}", missing.join("\n"));
    }
    Ok(found)
}

fn finish(failed: &[&str], what: &str) -> Result<()> {
    if failed.is_empty() {
        return Ok(());
    }
    bail!("Pengby could not be {what} {}.", failed.join(" and "))
}

async fn install(
    places: &Places,
    choice: Choice,
    package: Option<Package>,
    say: &mut (dyn FnMut(String) + Send),
) -> Result<()> {
    let editors = found(places, choice)?;
    let package = package.ok_or_else(|| {
        anyhow!(
            "This copy of Pengby came without the extension. Name a {PACKAGE} with --vsix, or build one with `npm ci && npm run package` in sdks/vscode of Pengby's source."
        )
    })?;
    let ready = ready(package).await?;
    let mut failed = Vec::new();
    for (editor, cli) in &editors {
        match add(cli, &ready).await {
            Ok(done) => say(format!("{}: {done}", editor.name)),
            Err(error) => {
                say(format!("{}: {error:#}", editor.name));
                failed.push(editor.name);
            }
        }
    }
    if failed.len() < editors.len() {
        let keys = if cfg!(target_os = "macos") {
            "⌘⌥L"
        } else {
            "Ctrl+Alt+L"
        };
        say(format!(
            "\nOpen a folder and click the Pengby icon in the side bar, or select some code and press {keys}. A window that is already open may have to be reloaded first."
        ));
    }
    finish(&failed, "added to")
}

async fn uninstall(
    places: &Places,
    choice: Choice,
    say: &mut (dyn FnMut(String) + Send),
) -> Result<()> {
    let mut failed = Vec::new();
    for (editor, cli) in found(places, choice)? {
        match remove(&cli).await {
            Ok(done) => say(format!(
                "{}: {}",
                editor.name,
                done.as_deref().unwrap_or("Pengby was not installed.")
            )),
            Err(error) => {
                say(format!("{}: {error:#}", editor.name));
                failed.push(editor.name);
            }
        }
    }
    finish(&failed, "removed from")
}

/// What `pengby ide status --json` prints.
async fn status(places: &Places, package: Option<&Package>) -> Value {
    let editors = futures::future::join_all(EDITORS.iter().map(|editor| async move {
        let cli = places.find(editor);
        let (version, error) = match &cli {
            Some(cli) => match installed(cli).await {
                Ok(version) => (version, None),
                Err(error) => (None, Some(format!("{error:#}"))),
            },
            None => (None, None),
        };
        json!({
            "id": editor.id,
            "name": editor.name,
            "commandLine": cli,
            "extensionVersion": version,
            "error": error,
        })
    }))
    .await;
    let (version, error) = match package.map(Package::version) {
        Some(Ok(version)) => (version, None),
        Some(Err(error)) => (None, Some(format!("{error:#}"))),
        None => (None, None),
    };
    json!({
        "extension": {
            "id": EXTENSION,
            "version": version,
            "source": match package {
                Some(Package::File(file)) => json!(file),
                Some(Package::BuiltIn(_)) => json!("built-in"),
                Some(Package::ToBuild(folder)) => json!(folder),
                None => Value::Null,
            },
            "needsBuild": matches!(package, Some(Package::ToBuild(_))),
            "error": error,
        },
        "editors": editors,
    })
}

fn status_lines(status: &Value) -> Vec<String> {
    let extension = &status["extension"];
    let offered = extension["version"].as_str();
    let source = extension["source"].as_str();
    let row = |name: &str, text: String| format!("{name:<11}{text}");
    let mut lines = vec![row(
        "Extension",
        match (offered, source) {
            (Some(version), Some("built-in")) => format!("{version}, part of this Pengby"),
            (Some(version), Some(file)) => format!("{version}, from {file}"),
            (_, Some(folder)) if extension["needsBuild"] == true => {
                format!("built from {folder} when you install it")
            }
            _ => extension["error"].as_str().map_or_else(
                || "not part of this Pengby; install one with --vsix".into(),
                str::to_owned,
            ),
        },
    )];
    let (mut absent, mut behind) = (false, false);
    for editor in status["editors"].as_array().into_iter().flatten() {
        let has = editor["extensionVersion"].as_str();
        let text = if let Some(error) = editor["error"].as_str() {
            format!("could not be asked: {}", error.replace('\n', " "))
        } else if let Some(cli) = editor["commandLine"].as_str() {
            match has {
                None => {
                    absent = true;
                    format!("Pengby is not installed ({cli})")
                }
                Some(has) if offered.is_some_and(|offered| offered != has) => {
                    behind = true;
                    format!("Pengby {has}, not the version offered here ({cli})")
                }
                Some(has) => format!("Pengby {has} ({cli})"),
            }
        } else {
            "not found".into()
        };
        lines.push(row(editor["name"].as_str().unwrap_or_default(), text));
    }
    if absent || behind {
        lines.push(String::new());
        lines.push(format!(
            "{} it with: pengby ide install",
            if absent { "Add" } else { "Update" }
        ));
    }
    lines
}

pub async fn run(args: &IdeArgs) -> Result<()> {
    let places = Places::here();
    let program = env::current_exe()
        .and_then(fs::canonicalize)
        .unwrap_or_default();
    let package =
        |given: Option<&Path>| Package::find(given, generated::VSIX, Some(program.as_path()));
    let mut say = |line: String| println!("{line}");
    match args
        .command
        .clone()
        .unwrap_or(IdeCommand::Status { json: false })
    {
        IdeCommand::Install { editor, vsix } => {
            install(&places, editor, package(vsix.as_deref()), &mut say).await
        }
        IdeCommand::Uninstall { editor } => uninstall(&places, editor, &mut say).await,
        IdeCommand::Status { json } => {
            let status = status(&places, package(None).as_ref()).await;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!("{}", status_lines(&status).join("\n"));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
