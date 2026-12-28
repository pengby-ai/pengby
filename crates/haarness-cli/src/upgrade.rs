use anyhow::{Context, Result, bail};
use clap::Args;
#[derive(Args)]
pub struct UpgradeArgs {
    /// Release channel: stable or preview.
    #[arg(long, default_value="stable", value_parser=["stable", "preview"])]
    channel: String,
    /// Version to install.
    #[arg(long, default_value = "latest")]
    version: String,
    /// Release service origin (HTTPS; loopback HTTP for local testing).
    #[arg(long, env = "PENGBY_RELEASE_URL", default_value = "https://pengby.com")]
    release_url: String,
}
impl UpgradeArgs {
    /// The newest release of this build's channel (preview for a prerelease
    /// build, stable otherwise), from `PENGBY_RELEASE_URL` or pengby.com:
    /// what `pengby --update` installs, and what the TUI's home screen offers.
    pub fn latest() -> Self {
        Self {
            channel: if env!("CARGO_PKG_VERSION").contains('-') {
                "preview".into()
            } else {
                "stable".into()
            },
            version: "latest".into(),
            release_url: haarness_protocol::brand::env("PENGBY_RELEASE_URL")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "https://pengby.com".into()),
        }
    }
}
/// A `pengby` in Desktop's `resources/bin` (`Resources/bin` in the macOS
/// app) is part of Desktop: replacing it would break the app's signature, and
/// Desktop updates it with itself.
fn bundled_with_desktop(directory: &std::path::Path) -> bool {
    directory
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        && directory
            .parent()
            .and_then(std::path::Path::file_name)
            .is_some_and(|name| name.eq_ignore_ascii_case("resources"))
}
/// Puts the `pengby` command beside a `haarness` that has none: the upgrade
/// built into a version from before the new name replaces the file it runs
/// from and makes no other, while everything this version says names `pengby`.
/// A folder that takes no new file keeps what it has.
pub fn add_command_name() {
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let _ = name_beside(&dunce::canonicalize(&executable).unwrap_or(executable));
}
/// The `pengby` made beside `executable`, if it is a `haarness` that lacked one.
fn name_beside(executable: &std::path::Path) -> Option<std::path::PathBuf> {
    let file = |name: &str| format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let former = file(haarness_protocol::brand::FORMER_COMMAND);
    if executable.file_name()? != former.as_str() || bundled_with_desktop(executable.parent()?) {
        return None;
    }
    let link = executable.with_file_name(file(haarness_protocol::brand::COMMAND));
    // Neither takes the place of a file that is there.
    #[cfg(unix)]
    std::os::unix::fs::symlink(former, &link).ok()?;
    #[cfg(not(unix))]
    std::fs::hard_link(executable, &link).ok()?;
    Some(link)
}
pub fn run(args: UpgradeArgs) -> Result<()> {
    let executable = dunce::canonicalize(&std::env::current_exe()?)?;
    let directory = executable
        .parent()
        .context("Cannot determine installation directory")?;
    if bundled_with_desktop(directory) {
        bail!(
            "This pengby comes with Pengby Desktop, which keeps it up to date: update Desktop instead (Settings → About), or install the standalone CLI with `curl -fsSL https://pengby.com/install.sh | PENGBY_PRODUCT=cli sh`"
        );
    }
    #[cfg(unix)]
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(include_str!("../../../install.sh"))
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_INSTALL_DIR",
            dunce::simplified(directory),
        ))
        // Upgrading in place: the folder is already where the user runs it from.
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_NO_MODIFY_PATH",
            "1",
        ))
        .envs(haarness_protocol::brand::env_pairs("PENGBY_PRODUCT", "cli"))
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_CHANNEL",
            args.channel,
        ))
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_VERSION",
            args.version,
        ))
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_RELEASE_URL",
            args.release_url,
        ))
        .status()?;
    #[cfg(windows)]
    let status = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("../../../install.ps1"),
        ])
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_INSTALL_DIR",
            dunce::simplified(directory),
        ))
        // Upgrading in place: the folder is already where the user runs it from.
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_NO_MODIFY_PATH",
            "1",
        ))
        .envs(haarness_protocol::brand::env_pairs("PENGBY_PRODUCT", "cli"))
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_CHANNEL",
            args.channel,
        ))
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_VERSION",
            args.version,
        ))
        .envs(haarness_protocol::brand::env_pairs(
            "PENGBY_RELEASE_URL",
            args.release_url,
        ))
        .status()?;
    if !status.success() {
        bail!("Upgrade failed; see installer output above");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::name_beside;
    use std::{env::consts::EXE_SUFFIX, fs};

    #[test]
    fn a_lone_former_command_gets_the_new_name_beside_it() {
        let root = std::env::temp_dir().join(format!("command-name-{}", uuid::Uuid::now_v7()));
        let bundle = root.join("Pengby.app/Contents/Resources/bin");
        fs::create_dir_all(&bundle).unwrap();
        let former = root.join(format!("haarness{EXE_SUFFIX}"));
        fs::write(&former, "program").unwrap();
        let link = name_beside(&former).unwrap();
        assert_eq!(link, root.join(format!("pengby{EXE_SUFFIX}")));
        assert_eq!(fs::read_to_string(&link).unwrap(), "program");
        // A program that is there stays, whatever it is.
        fs::remove_file(&link).unwrap();
        fs::write(&link, "another").unwrap();
        assert_eq!(name_beside(&former), None);
        assert_eq!(fs::read_to_string(&link).unwrap(), "another");
        // Nothing is added to Desktop, or beside a program of another name.
        let bundled = bundle.join(format!("haarness{EXE_SUFFIX}"));
        fs::write(&bundled, "program").unwrap();
        assert_eq!(name_beside(&bundled), None);
        assert_eq!(name_beside(&root.join("haarness-macos-arm64")), None);
        assert_eq!(fs::read_dir(&bundle).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
