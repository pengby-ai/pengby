//! Engines from the public ACP registry: the list, and installing from it.
//!
//! A program is downloaded into a folder of its own under Pengby's data
//! folder (`engines/<id>/<version>`) and held to the checksum the registry
//! lists. An engine that comes as a package is run through `npx` or `uvx` of
//! this machine; Pengby brings neither.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use chrono::{DateTime, Utc};
use haarness_protocol::{
    EngineInstanceConfig, EngineProtocol, EngineRegistryEntry, EngineRegistryResponse,
    InstallRegistryEngineRequest, InstallRegistryEngineResponse, RegistryDistributionInfo,
    RegistryDistributionKind,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    catalog, detect,
    error::{HarnessError, HarnessResult},
    instance::EngineInstance,
};

/// Where the registry is published.
pub const REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
/// How long a downloaded copy is used without asking for a newer one.
const FRESH_FOR: chrono::Duration = chrono::Duration::hours(6);
const LIST_LIMIT: u64 = 16 * 1024 * 1024;
const DOWNLOAD_LIMIT: u64 = 1024 * 1024 * 1024;

/// The most an archive may unpack to.
#[derive(Clone, Copy)]
struct Limits {
    bytes: u64,
    entries: usize,
}

const UNPACKED: Limits = Limits {
    bytes: 4 * 1024 * 1024 * 1024,
    entries: 100_000,
};

/// The registry as it is published. One entry Pengby cannot read does not
/// hide the others.
#[derive(Debug, Clone, Deserialize)]
struct Published {
    agents: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct Agent {
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    description: String,
    website: Option<String>,
    repository: Option<String>,
    license: Option<String>,
    distribution: Distribution,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Distribution {
    #[serde(default)]
    binary: BTreeMap<String, Binary>,
    npx: Option<Package>,
    uvx: Option<Package>,
}

#[derive(Debug, Clone, Deserialize)]
struct Binary {
    archive: String,
    sha256: Option<String>,
    cmd: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Package {
    #[serde(rename = "package")]
    source: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

/// The copy kept on disk.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    fetched_at: DateTime<Utc>,
    published: serde_json::Value,
}

/// What is noted beside an installed engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Installed {
    version: String,
    kind: RegistryDistributionKind,
    verified: bool,
    at: DateTime<Utc>,
}

pub struct Registry {
    source: Url,
    folder: PathBuf,
    http: reqwest::Client,
    /// One install at a time.
    installing: tokio::sync::Mutex<()>,
}

fn failed(detail: impl Into<String>) -> HarnessError {
    HarnessError::Install(detail.into())
}

impl Registry {
    /// The public registry, installing below Pengby's data folder `data`.
    pub fn new(data: &Path) -> HarnessResult<Self> {
        let source = Url::parse(REGISTRY_URL).map_err(|error| failed(error.to_string()))?;
        Self::from_source(data, source)
    }

    /// A registry at another address. One reached without TLS may name
    /// downloads without it; any other may not.
    pub fn from_source(data: &Path, source: Url) -> HarnessResult<Self> {
        let http = reqwest::Client::builder()
            .https_only(source.scheme() != "http")
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .user_agent(concat!("pengby/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| failed(error.to_string()))?;
        Ok(Self {
            source,
            folder: data.join("engines"),
            http,
            installing: tokio::sync::Mutex::default(),
        })
    }

    /// The engines the registry lists, from the copy on disk while that is
    /// recent. With `refresh` a new one is fetched. An old copy is better
    /// than none when the registry cannot be reached.
    pub async fn list(&self, refresh: bool) -> HarnessResult<EngineRegistryResponse> {
        let (agents, fetched_at, stale) = self.agents(refresh).await?;
        let platforms = platforms();
        let tools = Tools {
            npx: detect::has_tool("npx"),
            uvx: detect::has_tool("uvx"),
        };
        let entries = agents
            .into_iter()
            .map(|agent| EngineRegistryEntry {
                distributions: offers(&agent.distribution, &platforms, tools),
                installed_version: self.installed(&agent.id).map(|installed| installed.version),
                id: agent.id,
                name: agent.name,
                version: agent.version,
                description: agent.description,
                website: agent.website,
                repository: agent.repository,
                license: agent.license,
            })
            .collect();
        Ok(EngineRegistryResponse {
            entries,
            fetched_at,
            stale,
        })
    }

    async fn agents(&self, refresh: bool) -> HarnessResult<(Vec<Agent>, DateTime<Utc>, bool)> {
        let file = self.folder.join("registry.json");
        let kept = fs::read(&file)
            .ok()
            .and_then(|text| serde_json::from_slice::<Kept>(&text).ok())
            .and_then(|kept| Some((read_agents(&kept.published)?, kept.fetched_at)));
        if let Some((agents, fetched_at)) = &kept
            && !refresh
            && (chrono::Duration::zero()..FRESH_FOR).contains(&(Utc::now() - fetched_at))
        {
            return Ok((agents.clone(), *fetched_at, false));
        }
        match self.fetch().await {
            Ok((published, agents)) => {
                let fetched_at = Utc::now();
                let kept = Kept {
                    fetched_at,
                    published,
                };
                if let Err(error) = write_whole(&file, &kept) {
                    tracing::warn!(%error, "the engine registry could not be kept");
                }
                Ok((agents, fetched_at, false))
            }
            Err(error) => match kept {
                Some((agents, fetched_at)) => {
                    tracing::debug!(%error, "using the engine registry fetched earlier");
                    Ok((agents, fetched_at, true))
                }
                None => Err(error),
            },
        }
    }

    async fn fetch(&self) -> HarnessResult<(serde_json::Value, Vec<Agent>)> {
        let mut text = Vec::new();
        self.download(self.source.clone(), LIST_LIMIT, |part| {
            text.extend_from_slice(part);
            Ok(())
        })
        .await?;
        let registry: serde_json::Value = serde_json::from_slice(&text)
            .map_err(|_| failed("The engine registry could not be read."))?;
        let agents = read_agents(&registry)
            .ok_or_else(|| failed("The engine registry could not be read."))?;
        Ok((registry, agents))
    }

    async fn download(
        &self,
        from: Url,
        limit: u64,
        mut each: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> HarnessResult<()> {
        let host = from.host_str().unwrap_or_default().to_owned();
        // The address may hold a signature, so messages name only the host.
        let unreachable = |error: reqwest::Error| {
            let error = error.without_url();
            failed(format!("The download from {host} failed: {error}"))
        };
        let mut response = self
            .http
            .get(from)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(unreachable)?;
        let mut size = 0;
        while let Some(part) = response.chunk().await.map_err(unreachable)? {
            size += part.len() as u64;
            if size > limit {
                return Err(failed(format!("The download from {host} is too large.")));
            }
            each(&part).map_err(|error| failed(format!("The download was not saved: {error}")))?;
        }
        Ok(())
    }

    fn installed(&self, id: &str) -> Option<Installed> {
        if !is_plain_name(id) {
            return None;
        }
        let folder = self.folder.join(id);
        let note = fs::read(folder.join("installed.json")).ok()?;
        let installed: Installed = serde_json::from_slice(&note).ok()?;
        (installed.kind != RegistryDistributionKind::Binary
            || (is_plain_name(&installed.version) && folder.join(&installed.version).is_dir()))
        .then_some(installed)
    }

    /// Installs an engine and returns the settings that run it. They are
    /// switched off: only the person turns an engine on.
    pub async fn install(
        &self,
        request: &InstallRegistryEngineRequest,
    ) -> HarnessResult<InstallRegistryEngineResponse> {
        let _one = self.installing.lock().await;
        let (agents, ..) = self.agents(false).await?;
        let agent = agents
            .into_iter()
            .find(|agent| agent.id == request.id)
            .ok_or_else(|| failed(format!("The registry has no engine \"{}\".", request.id)))?;
        // Both become names of folders.
        if !is_plain_name(&agent.id) || !is_plain_name(&agent.version) {
            return Err(failed("The registry's entry for this engine is not valid."));
        }
        if let Some(seen) = request
            .version
            .as_ref()
            .filter(|seen| **seen != agent.version)
        {
            return Err(failed(format!(
                "The registry now has {} {}, not {seen}. Look at it again before installing.",
                agent.name, agent.version
            )));
        }
        let offers = &agent.distribution;
        let platforms = platforms();
        let binary = platforms
            .iter()
            .find_map(|platform| offers.binary.get(*platform));
        let kind = match request.distribution {
            Some(kind) => kind,
            None if binary.is_some() => RegistryDistributionKind::Binary,
            None if offers.npx.is_some() => RegistryDistributionKind::Npx,
            None => RegistryDistributionKind::Uvx,
        };
        let missing = || {
            failed(format!(
                "{} cannot be installed this way on this computer.",
                agent.name
            ))
        };
        let (id, config, verified) = match kind {
            RegistryDistributionKind::Binary => {
                let binary = binary.ok_or_else(missing)?;
                let program = self
                    .install_binary(&agent, binary, request.allow_unverified)
                    .await?;
                let (id, config) = binary_settings(&agent, binary, &program);
                (id, config, binary.sha256.is_some())
            }
            RegistryDistributionKind::Npx => {
                let package = offers.npx.as_ref().ok_or_else(missing)?;
                let (id, config) = package_settings(&agent, "npx", &["--yes"], package)?;
                (id, config, false)
            }
            RegistryDistributionKind::Uvx => {
                let package = offers.uvx.as_ref().ok_or_else(missing)?;
                let (id, config) = package_settings(&agent, "uvx", &[], package)?;
                (id, config, false)
            }
        };
        // Said now rather than when the engine is first started.
        EngineInstance::new(&id, config.clone())?;
        if let Some(name) = config
            .env
            .iter()
            .flatten()
            .map(|(name, _)| name)
            .find(|name| haarness_core::private_env_name(name))
        {
            return Err(failed(format!(
                "{} wants to set {name}, which belongs to Pengby.",
                agent.name
            )));
        }
        let note = Installed {
            version: agent.version.clone(),
            kind,
            verified,
            at: Utc::now(),
        };
        write_whole(&self.folder.join(&agent.id).join("installed.json"), &note)
            .map_err(|error| failed(format!("The engine could not be saved: {error}")))?;
        Ok(InstallRegistryEngineResponse {
            id,
            version: agent.version,
            config,
            verified,
        })
    }

    async fn install_binary(
        &self,
        agent: &Agent,
        binary: &Binary,
        allow_unverified: bool,
    ) -> HarnessResult<PathBuf> {
        let expected = binary.sha256.as_deref().map(str::to_lowercase);
        if expected.is_none() && !allow_unverified {
            return Err(failed(format!(
                "The registry has no checksum for {}, so Pengby cannot tell whether the download is the right one.",
                agent.name
            )));
        }
        let from = Url::parse(&binary.archive)
            .ok()
            .filter(|from| from.scheme() == "https" || from.scheme() == self.source.scheme())
            .ok_or_else(|| failed("The registry's download address is not valid."))?;
        let folder = self.folder.join(&agent.id);
        let saving = |error: io::Error| failed(format!("The engine could not be saved: {error}"));
        fs::create_dir_all(&folder).map_err(saving)?;
        let mut archive = tempfile::tempfile_in(&folder).map_err(saving)?;
        let mut checksum = Sha256::new();
        self.download(from, DOWNLOAD_LIMIT, |part| {
            checksum.update(part);
            archive.write_all(part)
        })
        .await?;
        let checksum = hex::encode(checksum.finalize());
        if expected.is_some_and(|expected| expected != checksum) {
            return Err(failed(format!(
                "The download of {} does not match the registry's checksum. Nothing was installed.",
                agent.name
            )));
        }
        let (command, version) = (binary.cmd.clone(), agent.version.clone());
        tokio::task::spawn_blocking(move || place(archive, &folder, &version, &command))
            .await
            .map_err(|error| failed(error.to_string()))?
            .map_err(|error| failed(format!("The download could not be unpacked: {error}")))
    }
}

fn read_agents(registry: &serde_json::Value) -> Option<Vec<Agent>> {
    let published = Published::deserialize(registry).ok()?;
    let read = published.agents.into_iter().filter_map(|agent| {
        serde_json::from_value(agent)
            .inspect_err(|error| tracing::debug!(%error, "skipped an engine of the registry"))
            .ok()
    });
    Some(read.collect())
}

/// This machine as the registry names it, best first.
fn platforms() -> Vec<&'static str> {
    let musl_only = || {
        let there = |path: &str| Path::new(path).exists();
        (there("/lib/ld-musl-x86_64.so.1") && !there("/lib64/ld-linux-x86-64.so.2"))
            || (there("/lib/ld-musl-aarch64.so.1") && !there("/lib/ld-linux-aarch64.so.1"))
    };
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => vec!["darwin-aarch64"],
        ("macos", "x86_64") => vec!["darwin-x86_64"],
        // A program linked to glibc does not start without it.
        ("linux", "aarch64") if musl_only() => vec!["linux-aarch64-musl"],
        ("linux", "x86_64") if musl_only() => vec!["linux-x86_64-musl"],
        ("linux", "aarch64") => vec!["linux-aarch64"],
        ("linux", "x86_64") => vec!["linux-x86_64"],
        ("windows", "aarch64") => vec!["windows-aarch64", "windows-x86_64"],
        ("windows", "x86_64") => vec!["windows-x86_64"],
        _ => Vec::new(),
    }
}

#[derive(Clone, Copy)]
struct Tools {
    npx: bool,
    uvx: bool,
}

fn offers(
    distribution: &Distribution,
    platforms: &[&str],
    tools: Tools,
) -> Vec<RegistryDistributionInfo> {
    let binary = platforms
        .iter()
        .find_map(|platform| distribution.binary.get(*platform))
        .map(|binary| RegistryDistributionInfo {
            kind: RegistryDistributionKind::Binary,
            source: binary.archive.clone(),
            checksum: binary.sha256.is_some(),
            ready: true,
        });
    let package = |kind, package: &Option<Package>, ready| {
        package.as_ref().map(|package| RegistryDistributionInfo {
            kind,
            source: package.source.clone(),
            checksum: false,
            ready,
        })
    };
    binary
        .into_iter()
        .chain(package(
            RegistryDistributionKind::Npx,
            &distribution.npx,
            tools.npx,
        ))
        .chain(package(
            RegistryDistributionKind::Uvx,
            &distribution.uvx,
            tools.uvx,
        ))
        .collect()
}

/// A name that is safe as one folder: no separators, no leading dot.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.starts_with(|first: char| first.is_ascii_alphanumeric())
        && !name.ends_with('.')
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.+".contains(character))
}

/// Settings for a downloaded program. One Pengby knows runs as that engine,
/// with its modes and its own arguments; any other as the registry says.
fn binary_settings(
    agent: &Agent,
    binary: &Binary,
    program: &Path,
) -> (String, EngineInstanceConfig) {
    let known = catalog::by_id(&agent.id).filter(|entry| entry.protocol == EngineProtocol::Acp);
    let mut config = settings(agent, program.display().to_string(), &binary.env);
    if known.is_some() {
        config.name = None;
        config.protocol = None;
    } else {
        config.args = Some(binary.args.clone());
    }
    let id = match known {
        Some(entry) => entry.driver_id.to_owned(),
        None => free_id(&agent.id, "acp"),
    };
    (id, config)
}

fn package_settings(
    agent: &Agent,
    tool: &str,
    options: &[&str],
    package: &Package,
) -> HarnessResult<(String, EngineInstanceConfig)> {
    let name = &package.source;
    // It must not read as an option of the tool.
    let valid = name.starts_with(|first: char| first.is_ascii_alphanumeric() || first == '@')
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "@/._-+=~^".contains(character));
    if !valid {
        return Err(failed("The registry's entry for this engine is not valid."));
    }
    if !detect::has_tool(tool) {
        return Err(failed(format!(
            "{} is started with `{tool}`, which is not on this computer.",
            agent.name
        )));
    }
    let mut config = settings(agent, tool.to_owned(), &package.env);
    config.args = Some(
        options
            .iter()
            .map(|option| (*option).to_owned())
            .chain([name.clone()])
            .chain(package.args.iter().cloned())
            .collect(),
    );
    Ok((free_id(&agent.id, tool), config))
}

fn settings(
    agent: &Agent,
    command: String,
    env: &BTreeMap<String, String>,
) -> EngineInstanceConfig {
    EngineInstanceConfig {
        enabled: Some(false),
        name: Some(agent.name.clone()),
        protocol: Some(EngineProtocol::Acp),
        command: Some(command),
        env: (!env.is_empty()).then(|| env.clone()),
        ..EngineInstanceConfig::default()
    }
}

/// `id`, or with `suffix` where Pengby has an engine of that name itself,
/// whose arguments would be added to these.
fn free_id(id: &str, suffix: &str) -> String {
    let id = id.to_lowercase().replace('+', "-");
    if catalog::by_id(&id).is_some() {
        format!("{id}-{suffix}")
    } else {
        id
    }
}

fn write_whole(file: &Path, value: &impl Serialize) -> io::Result<()> {
    let folder = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(&mut new, value)?;
    new.persist(file).map_err(|error| error.error)?;
    Ok(())
}

/// Unpacks `archive` beside its final folder and moves it there only when it
/// is whole and has `command` in it. Returns the program's path.
fn place(archive: File, folder: &Path, version: &str, command: &str) -> io::Result<PathBuf> {
    let staging = tempfile::Builder::new()
        .prefix(".unpacking-")
        .tempdir_in(folder)?;
    let inside = inside_path(Path::new(command))?;
    unpack(archive, staging.path(), &inside, UNPACKED)?;
    let root = dunce::canonicalize(staging.path())?;
    let program = dunce::canonicalize(staging.path().join(&inside))
        .map_err(|_| invalid("its program is missing"))?;
    if !program.starts_with(&root) || !program.is_file() {
        return Err(invalid("its program is missing"));
    }
    set_mode(&program, 0o755)?;

    let place = folder.join(version);
    // An earlier install of this version may be running: it is moved aside,
    // which a running program survives, and then removed.
    let earlier = tempfile::Builder::new()
        .prefix(".replaced-")
        .tempdir_in(folder)?;
    if place.exists() {
        fs::rename(&place, earlier.path().join("old"))?;
    }
    let staging = staging.keep();
    if let Err(error) = fs::rename(&staging, &place) {
        let _ = fs::rename(earlier.path().join("old"), &place);
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    set_mode(&place, 0o755)?;
    Ok(place.join(inside))
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// `path` with nothing in it but names, so it stays below where it is put.
fn inside_path(path: &Path) -> io::Result<PathBuf> {
    let mut inside = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // `:` names a drive or a hidden stream on Windows.
            Component::Normal(name) if !(cfg!(windows) && name.to_string_lossy().contains(':')) => {
                inside.push(name);
            }
            _ => return Err(invalid("a path in it leads outside")),
        }
    }
    if inside.as_os_str().is_empty() {
        return Err(invalid("a path in it is empty"));
    }
    Ok(inside)
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// Unpacks a `.tar.gz`, `.tar.bz2` or `.zip`, going by what the file is and
/// not by its name. Anything else is the program itself, saved as `command`.
fn unpack(mut archive: File, to: &Path, command: &Path, limits: Limits) -> io::Result<()> {
    let mut start = [0_u8; 6];
    archive.rewind()?;
    let read = archive.read(&mut start)?;
    archive.rewind()?;
    let mut unpacked = Unpacked {
        root: to.to_path_buf(),
        limits,
        links: Vec::new(),
    };
    match &start[..read] {
        [0x1f, 0x8b, ..] => unpacked.tar(flate2::read::MultiGzDecoder::new(archive))?,
        [b'B', b'Z', b'h', ..] => unpacked.tar(bzip2::read::MultiBzDecoder::new(archive))?,
        [b'P', b'K', 3, 4, ..] => unpacked.zip(archive)?,
        [0xfd, b'7', b'z', b'X', b'Z', 0] | [0x28, 0xb5, 0x2f, 0xfd, ..] => {
            return Err(invalid("Pengby does not know this kind of archive"));
        }
        [] => return Err(invalid("it is empty")),
        _ => unpacked.file(command, &mut archive, 0o755)?,
    }
    unpacked.link()
}

struct Unpacked {
    root: PathBuf,
    limits: Limits,
    /// Links come last, so that no file is ever written through one.
    links: Vec<(PathBuf, OsString)>,
}

impl Unpacked {
    fn entry(&mut self) -> io::Result<()> {
        self.limits.entries = self
            .limits
            .entries
            .checked_sub(1)
            .ok_or_else(|| invalid("it has too many files"))?;
        Ok(())
    }

    fn folder(&self, inside: &Path) -> io::Result<()> {
        fs::create_dir_all(self.root.join(inside))
    }

    fn file(&mut self, inside: &Path, from: &mut impl Read, mode: u32) -> io::Result<()> {
        if let Some(parent) = inside.parent() {
            self.folder(parent)?;
        }
        let path = self.root.join(inside);
        let mut file = File::create_new(&path)?;
        // One byte more than allowed tells too much from just enough.
        let written = io::copy(&mut from.take(self.limits.bytes + 1), &mut file)?;
        self.limits.bytes = self
            .limits
            .bytes
            .checked_sub(written)
            .ok_or_else(|| invalid("it unpacks to too much"))?;
        drop(file);
        // Only whether it can be run is taken over.
        set_mode(&path, if mode & 0o111 == 0 { 0o644 } else { 0o755 })
    }

    fn tar(&mut self, from: impl Read) -> io::Result<()> {
        let mut archive = tar::Archive::new(from);
        for entry in archive.entries()? {
            let mut entry = entry?;
            self.entry()?;
            let kind = entry.header().entry_type();
            if matches!(
                kind,
                tar::EntryType::XGlobalHeader | tar::EntryType::XHeader
            ) {
                continue;
            }
            let path = entry.path()?.into_owned();
            if kind.is_dir() {
                // `./` is the folder it is unpacked into.
                if path.components().any(|part| part != Component::CurDir) {
                    self.folder(&inside_path(&path)?)?;
                }
                continue;
            }
            let inside = inside_path(&path)?;
            let target = entry.link_name()?.map(std::borrow::Cow::into_owned);
            match (kind, target) {
                (tar::EntryType::Regular | tar::EntryType::Continuous, _) => {
                    let mode = entry.header().mode().unwrap_or(0o644);
                    self.file(&inside, &mut entry, mode)?;
                }
                (tar::EntryType::Symlink, Some(target)) => {
                    self.links.push((inside, target.into_os_string()));
                }
                // The same file under another name: copied.
                (tar::EntryType::Link, Some(target)) => {
                    let original = self.root.join(inside_path(&target)?);
                    let mut from = File::open(&original)?;
                    self.file(&inside, &mut from, mode_of(&original)?)?;
                }
                _ => return Err(invalid("it holds something that is no file")),
            }
        }
        Ok(())
    }

    fn zip(&mut self, from: File) -> io::Result<()> {
        let mut archive = zip::ZipArchive::new(from)?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            self.entry()?;
            let path = PathBuf::from(entry.name());
            let mode = entry.unix_mode();
            if entry.is_dir() {
                self.folder(&inside_path(&path)?)?;
            } else if entry.is_symlink() {
                let mut target = String::new();
                (&mut entry).take(4096).read_to_string(&mut target)?;
                self.links.push((inside_path(&path)?, target.into()));
            } else {
                self.file(&inside_path(&path)?, &mut entry, mode.unwrap_or(0o644))?;
            }
        }
        Ok(())
    }

    /// Makes the links. Each must lead to something that was unpacked.
    fn link(self) -> io::Result<()> {
        if cfg!(not(unix)) && !self.links.is_empty() {
            return Err(invalid("it holds links, which only work elsewhere"));
        }
        #[cfg(unix)]
        for (inside, target) in &self.links {
            if Path::new(target).is_absolute() {
                return Err(invalid("a link in it leads outside"));
            }
            if let Some(parent) = inside.parent() {
                self.folder(parent)?;
            }
            std::os::unix::fs::symlink(target, self.root.join(inside))?;
        }
        let root = dunce::canonicalize(&self.root)?;
        for (inside, _) in &self.links {
            let leads_to = dunce::canonicalize(self.root.join(inside));
            if !leads_to.is_ok_and(|real| real.starts_with(&root)) {
                return Err(invalid("a link in it leads outside"));
            }
        }
        Ok(())
    }
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn mode_of(path: &Path) -> io::Result<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(path.metadata()?.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(0o755)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// What to put in a test archive.
    enum Item<'a> {
        File(&'a str, &'a str, u32),
        Symlink(&'a str, &'a str),
        Hardlink(&'a str, &'a str),
        Folder(&'a str),
        Device(&'a str),
    }

    /// Written by hand: a well-behaved writer refuses the names that matter.
    fn tar(items: &[Item<'_>]) -> Vec<u8> {
        let mut archive = tar::Builder::new(Vec::new());
        for item in items {
            let mut header = tar::Header::new_gnu();
            let (name, target, text, kind, mode) = match item {
                Item::File(name, text, mode) => (name, "", *text, tar::EntryType::Regular, *mode),
                Item::Symlink(name, target) => (name, *target, "", tar::EntryType::Symlink, 0o777),
                Item::Hardlink(name, target) => (name, *target, "", tar::EntryType::Link, 0o644),
                Item::Folder(name) => (name, "", "", tar::EntryType::Directory, 0o755),
                Item::Device(name) => (name, "", "", tar::EntryType::Char, 0o644),
            };
            let old = header.as_old_mut();
            old.name[..name.len()].copy_from_slice(name.as_bytes());
            old.linkname[..target.len()].copy_from_slice(target.as_bytes());
            header.set_entry_type(kind);
            header.set_mode(mode);
            header.set_size(text.len() as u64);
            header.set_cksum();
            archive.append(&header, text.as_bytes()).unwrap();
        }
        archive.into_inner().unwrap()
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap()
    }

    fn bzip(bytes: &[u8]) -> Vec<u8> {
        let mut writer = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap()
    }

    fn zipped(files: &[(&str, &str, u32)]) -> Vec<u8> {
        let mut archive = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, text, mode) in files {
            let options = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
            archive.start_file(*name, options).unwrap();
            archive.write_all(text.as_bytes()).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    fn file(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    fn placed(bytes: &[u8], command: &str) -> (tempfile::TempDir, io::Result<PathBuf>) {
        let folder = tempfile::tempdir().unwrap();
        let program = place(file(bytes), folder.path(), "1.0.0", command);
        (folder, program)
    }

    /// Everything below `folder`, so nothing half-done goes unnoticed.
    fn left(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn every_kind_of_archive_ends_as_a_program_that_runs() {
        let items = [
            Item::Folder("./"),
            Item::Folder("bin/"),
            Item::File("bin/agent", "program", 0o100_644),
            Item::File("notes.md", "notes", 0o6777),
        ];
        let packed = tar(&items);
        let archives = [
            (gzip(&packed), "./bin/agent"),
            (bzip(&packed), "bin/agent"),
            (
                zipped(&[("bin/agent", "program", 0o755), ("notes.md", "n", 0o644)]),
                "./bin/agent",
            ),
            (b"program".to_vec(), "./agent-darwin"),
        ];
        for (bytes, command) in archives {
            let (folder, program) = placed(&bytes, command);
            let program = program.unwrap();
            assert_eq!(fs::read_to_string(&program).unwrap(), "program");
            assert!(program.starts_with(folder.path().join("1.0.0")));
            assert_eq!(left(folder.path()), ["1.0.0"]);
            #[cfg(unix)]
            {
                assert_eq!(mode_of(&program).unwrap() & 0o7777, 0o755);
                let notes = folder.path().join("1.0.0/notes.md");
                if notes.exists() {
                    // No set-user-id, no writing for others.
                    assert!([0o644, 0o755].contains(&(mode_of(&notes).unwrap() & 0o7777)));
                }
            }
        }
    }

    #[test]
    fn an_archive_that_reaches_outside_leaves_nothing() {
        let program = Item::File("agent", "program", 0o755);
        let hostile = [
            tar(&[Item::File("../evil", "x", 0o644)]),
            tar(&[Item::File("a/../../evil", "x", 0o644)]),
            tar(&[Item::File("/tmp/pengby-evil", "x", 0o644)]),
            tar(&[Item::Folder("../evil/")]),
            tar(&[Item::Symlink("out", "/etc")]),
            tar(&[Item::Symlink("out", "../..")]),
            // Written through a link, were links made at once.
            tar(&[
                Item::Symlink("out", ".."),
                Item::File("out/evil", "x", 0o644),
            ]),
            // Each link looks harmless by itself.
            tar(&[Item::Symlink("here", "."), Item::Symlink("out", "here/..")]),
            tar(&[Item::Symlink("nowhere", "missing")]),
            tar(&[Item::Hardlink("copy", "/etc/hosts")]),
            tar(&[Item::Hardlink("copy", "../secret")]),
            tar(&[Item::Device("null")]),
            tar(&[
                Item::File("agent", "again", 0o755),
                Item::File("agent", "x", 0o755),
            ]),
        ];
        for (index, bytes) in hostile.iter().enumerate() {
            // Behind a program that is as it should be.
            let mut both = tar(&[Item::File("real", "program", 0o755)]);
            both.truncate(both.len() - 1024);
            both.extend(bytes);
            let (folder, placed) = placed(&gzip(&both), "real");
            assert!(placed.is_err(), "archive {index} was unpacked");
            assert_eq!(left(folder.path()), Vec::<String>::new(), "archive {index}");
            assert!(!folder.path().parent().unwrap().join("evil").exists());
        }
        for name in ["../evil", "/evil", "a/../../evil"] {
            let bytes = zipped(&[("agent", "program", 0o755), (name, "x", 0o644)]);
            assert!(placed(&bytes, "agent").1.is_err(), "{name}");
        }
        for command in ["../agent", "/bin/sh", "", ".", "missing"] {
            let bytes = gzip(&tar(std::slice::from_ref(&program)));
            assert!(placed(&bytes, command).1.is_err(), "{command}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_inside_an_archive_work() {
        let bytes = gzip(&tar(&[
            // Before what it leads to.
            Item::Symlink("bin/agent", "../lib/agent-1"),
            Item::File("lib/agent-1", "program", 0o755),
            Item::Hardlink("lib/agent-2", "lib/agent-1"),
        ]));
        let (_folder, program) = placed(&bytes, "./bin/agent");
        let program = program.unwrap();
        assert!(program.ends_with("1.0.0/bin/agent"));
        assert_eq!(fs::read_to_string(&program).unwrap(), "program");
        let copy = program.parent().unwrap().join("../lib/agent-2");
        assert_eq!(fs::read_to_string(copy).unwrap(), "program");
    }

    #[test]
    fn an_archive_that_never_ends_is_given_up() {
        let bytes = gzip(&tar(&[
            Item::File("a", "12345", 0o644),
            Item::File("b", "12345", 0o644),
        ]));
        let unpacked = |bytes_allowed, entries| {
            let folder = tempfile::tempdir().unwrap();
            let limits = Limits {
                bytes: bytes_allowed,
                entries,
            };
            unpack(file(&bytes), folder.path(), Path::new("a"), limits)
        };
        assert!(unpacked(10, 2).is_ok());
        assert!(unpacked(9, 2).is_err());
        assert!(unpacked(10, 1).is_err());
    }

    #[test]
    fn installing_again_replaces_the_version() {
        let folder = tempfile::tempdir().unwrap();
        for text in ["first", "second"] {
            let bytes = gzip(&tar(&[Item::File("agent", text, 0o755)]));
            let program = place(file(&bytes), folder.path(), "1.0.0", "agent").unwrap();
            assert_eq!(fs::read_to_string(program).unwrap(), text);
        }
        assert_eq!(left(folder.path()), ["1.0.0"]);
        // A download that is no good leaves what works.
        let broken = gzip(&tar(&[Item::File("../agent", "x", 0o755)]));
        assert!(place(file(&broken), folder.path(), "1.0.0", "agent").is_err());
        let kept = fs::read_to_string(folder.path().join("1.0.0/agent")).unwrap();
        assert_eq!(kept, "second");
    }

    /// Serves `files` by path until the test ends.
    async fn serve(files: Vec<(&'static str, Vec<u8>)>) -> (Url, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/registry.json", listener.local_addr().unwrap());
        let serving = tokio::spawn(async move {
            while let Ok((mut connection, _)) = listener.accept().await {
                let mut request = vec![0; 8192];
                let read = connection.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                let found = files.iter().find(|(name, _)| *name == path);
                let (status, body) =
                    found.map_or(("404 Not Found", &[][..]), |(_, body)| ("200 OK", body));
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = connection.write_all(head.as_bytes()).await;
                let _ = connection.write_all(body).await;
            }
        });
        (Url::parse(&url).unwrap(), serving)
    }

    fn entry(id: &str, origin: &str, sha256: Option<&str>) -> Value {
        let mut binary = json!({
            "archive": format!("{origin}/agent.tar.gz"),
            "cmd": "./agent",
            "args": ["acp"],
            "env": {"AGENT_QUIET": "1"},
        });
        if let Some(sha256) = sha256 {
            binary["sha256"] = json!(sha256);
        }
        let each = platforms()
            .into_iter()
            .map(|platform| (platform.to_owned(), binary.clone()))
            .collect::<serde_json::Map<_, _>>();
        json!({
            "id": id, "name": "Some Agent", "version": "1.2.3+4", "description": "Works.",
            "license": "MIT", "distribution": {"binary": each},
        })
    }

    fn ask(id: &str) -> InstallRegistryEngineRequest {
        InstallRegistryEngineRequest {
            id: id.into(),
            version: None,
            distribution: None,
            allow_unverified: false,
        }
    }

    #[tokio::test]
    async fn an_engine_is_listed_installed_and_kept_when_the_registry_is_away() {
        let archive = gzip(&tar(&[Item::File("agent", "program", 0o755)]));
        let right = hex::encode(Sha256::digest(&archive));
        // The address is known only once something listens there.
        let (files, serving_files) = serve(vec![("/agent.tar.gz", archive)]).await;
        let origin = format!("http://{}", files.authority());
        let registry = json!({"version": "1.0.0", "agents": [
            entry("some-agent", &origin, Some(&right.to_uppercase())),
            entry("wrong", &origin, Some(&"0".repeat(64))),
            entry("unlisted", &origin, None),
            entry("kiro", &origin, Some(&right)),
            {"id": "from-the-future"},
        ]});
        let (source, serving) =
            serve(vec![("/registry.json", registry.to_string().into_bytes())]).await;
        let data = tempfile::tempdir().unwrap();
        let store = Registry::from_source(data.path(), source).unwrap();

        let listed = store.list(false).await.unwrap();
        assert!(!listed.stale);
        assert_eq!(listed.entries.len(), 4);
        assert!(listed.entries[0].distributions[0].checksum);
        assert!(!listed.entries[2].distributions[0].checksum);
        assert_eq!(listed.entries[0].installed_version, None);

        let installed = store.install(&ask("some-agent")).await.unwrap();
        assert!(installed.verified);
        let config = &installed.config;
        assert!(!config.is_enabled());
        assert_eq!(config.args.as_deref(), Some(&["acp".to_owned()][..]));
        let program = PathBuf::from(config.command.as_ref().unwrap());
        assert_eq!(fs::read_to_string(&program).unwrap(), "program");
        assert!(program.starts_with(data.path().join("engines/some-agent/1.2.3+4")));
        let engine = EngineInstance::new(&installed.id, config.clone()).unwrap();
        if cfg!(unix) {
            // Windows only starts what is named `.exe`.
            assert_eq!(detect::find_program(&engine), Some(program));
        }

        // Pengby knows this one, and adds the arguments itself.
        let known = store.install(&ask("kiro")).await.unwrap();
        assert_eq!((known.id.as_str(), &known.config.args), ("kiro", &None));

        let wrong = store.install(&ask("wrong")).await.unwrap_err();
        assert!(wrong.to_string().contains("checksum"), "{wrong}");
        assert!(!data.path().join("engines/wrong/1.2.3+4").exists());
        assert!(store.install(&ask("unlisted")).await.is_err());
        let anyway = InstallRegistryEngineRequest {
            allow_unverified: true,
            ..ask("unlisted")
        };
        assert!(!store.install(&anyway).await.unwrap().verified);
        let outdated = InstallRegistryEngineRequest {
            version: Some("1.0.0".into()),
            ..ask("some-agent")
        };
        assert!(store.install(&outdated).await.is_err());
        assert!(store.install(&ask("nothing")).await.is_err());

        serving.abort();
        serving_files.abort();
        let later = store.list(true).await.unwrap();
        assert!(later.stale);
        assert_eq!(
            later.entries[0].installed_version.as_deref(),
            Some("1.2.3+4")
        );
        // Nor is an old copy asked to be newer than it is.
        assert!(!store.list(false).await.unwrap().stale);
    }

    #[test]
    fn packages_run_through_their_tool_and_cannot_pass_it_options() {
        let agent: Agent = serde_json::from_value(entry("gemini", "https://x", None)).unwrap();
        let package = |name: &str| Package {
            source: name.into(),
            args: vec!["--acp".into()],
            env: BTreeMap::new(),
        };
        for name in ["--call=evil", "-y", "", "a b", "a;b", "$(x)"] {
            assert!(
                package_settings(&agent, "npx", &[], &package(name)).is_err(),
                "{name}"
            );
        }
        if detect::has_tool("npx") {
            let fine = package("@google/gemini-cli@0.74.1");
            let (id, config) = package_settings(&agent, "npx", &["--yes"], &fine).unwrap();
            // Not under the id whose arguments Pengby adds itself.
            assert_eq!(id, "gemini-npx");
            assert_eq!(
                config.args.unwrap(),
                ["--yes", "@google/gemini-cli@0.74.1", "--acp"]
            );
        }
        assert!(is_plain_name("1.0.73+180523.e6179a"));
        for name in ["", ".", "..", "a/b", "a\\b", ".hidden", "a:b", "a."] {
            assert!(!is_plain_name(name), "{name}");
        }
    }
}
