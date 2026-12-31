//! Where this computer keeps the public command-line tools the mobile tools run: `simctl` inside Xcode, and `adb` and
//! `emulator` inside the Android SDK. A server Desktop started has a short `PATH` and none of the shell's variables,
//! so the SDK's usual folders are looked in too.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

/// A program and what always goes before its own arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub path: PathBuf,
    pub lead: Vec<String>,
    pub env: Vec<(String, OsString)>,
}

impl Program {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lead: Vec::new(),
            env: Vec::new(),
        }
    }
}

/// The programs found here; a platform whose program is missing is left out of every list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Toolchain {
    pub simctl: Option<Program>,
    pub adb: Option<Program>,
    pub emulator: Option<Program>,
}

impl Toolchain {
    /// Whether there is anything to work with: `simctl` or `adb`. `emulator` alone can start a device but not use it.
    #[must_use]
    pub fn usable(&self) -> bool {
        self.simctl.is_some() || self.adb.is_some()
    }

    #[must_use]
    pub fn detect() -> Self {
        Self::detect_in(&Places::here())
    }

    fn detect_in(places: &Places) -> Self {
        Self {
            simctl: places
                .xcode
                .iter()
                .find(|folder| runnable(&folder.join("usr/bin/simctl")))
                .map(|folder| Program {
                    path: "/usr/bin/xcrun".into(),
                    lead: vec!["simctl".into()],
                    // The Xcode just found, whichever one is selected: with only the Command Line Tools selected,
                    // `xcrun simctl` fails although Xcode is installed.
                    env: vec![("DEVELOPER_DIR".into(), folder.clone().into_os_string())],
                }),
            adb: places.android("adb", "platform-tools"),
            emulator: places.android("emulator", "emulator"),
        }
    }
}

/// The folders to look in, most specific first.
#[derive(Debug, Default)]
struct Places {
    xcode: Vec<PathBuf>,
    sdks: Vec<PathBuf>,
    path: Vec<PathBuf>,
}

impl Places {
    fn here() -> Self {
        let home = haarness_protocol::home_dir();
        let variable = |name: &str| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let mut sdks: Vec<PathBuf> = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
            .into_iter()
            .filter_map(variable)
            .collect();
        if cfg!(target_os = "macos") {
            sdks.extend(home.as_deref().map(|home| home.join("Library/Android/sdk")));
        } else if cfg!(windows) {
            sdks.extend(variable("LOCALAPPDATA").map(|local| local.join("Android/Sdk")));
        } else {
            sdks.extend(home.as_deref().map(|home| home.join("Android/Sdk")));
        }
        let mut xcode = Vec::new();
        if cfg!(target_os = "macos") {
            xcode.extend(variable("DEVELOPER_DIR"));
            xcode.extend(selected_xcode());
            xcode.push("/Applications/Xcode.app/Contents/Developer".into());
        }
        Self {
            xcode,
            sdks,
            path: std::env::var_os("PATH")
                .map(|path| {
                    std::env::split_paths(&path)
                        .filter(|folder| folder.is_absolute())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// `name` in an SDK's `folder`, else on the `PATH`. The SDK comes first: its `adb` and `emulator` match, while a
    /// second `adb` of another version on the `PATH` restarts the first one's server on every call.
    fn android(&self, name: &str, folder: &str) -> Option<Program> {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        self.sdks
            .iter()
            .map(|sdk| sdk.join(folder).join(&file))
            .chain(self.path.iter().map(|folder| folder.join(&file)))
            .find(|candidate| runnable(candidate))
            .map(Program::new)
    }
}

fn runnable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

/// The developer folder `xcode-select` names. It only prints a path, where running `xcrun` on a Mac without developer
/// tools opens a dialog that offers to install them.
fn selected_xcode() -> Option<PathBuf> {
    let mut child = std::process::Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // It answers in a few milliseconds; a machine too busy for that is asked again at the next look.
    let end = Instant::now() + Duration::from_secs(2);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let output = child.wait_with_output().ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(path.trim());
    (output.status.success() && path.is_absolute()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }

    fn exe(name: &str) -> String {
        format!("{name}{}", std::env::consts::EXE_SUFFIX)
    }

    #[test]
    fn a_computer_without_mobile_sdks_has_nothing_to_offer() {
        let root = tempfile::tempdir().unwrap();
        let found = Toolchain::detect_in(&Places {
            xcode: vec![root.path().join("CommandLineTools")],
            sdks: vec![root.path().join("sdk")],
            path: vec![root.path().join("bin")],
        });
        assert_eq!(found, Toolchain::default());
        assert!(!found.usable());
    }

    #[test]
    fn the_sdk_folder_is_found_without_a_path_and_wins_over_it() {
        let root = tempfile::tempdir().unwrap();
        let sdk = root.path().join("sdk");
        let bin = root.path().join("bin");
        program(&sdk.join("platform-tools").join(exe("adb")));
        program(&sdk.join("emulator").join(exe("emulator")));
        program(&bin.join(exe("adb")));
        let places = |path: Vec<PathBuf>| Places {
            xcode: Vec::new(),
            sdks: vec![root.path().join("missing"), sdk.clone()],
            path,
        };
        for path in [Vec::new(), vec![bin.clone()]] {
            let found = Toolchain::detect_in(&places(path));
            assert_eq!(
                found.adb,
                Some(Program::new(sdk.join("platform-tools").join(exe("adb"))))
            );
            assert_eq!(
                found.emulator,
                Some(Program::new(sdk.join("emulator").join(exe("emulator"))))
            );
            assert!(found.usable());
        }
        let only_path = Toolchain::detect_in(&Places {
            path: vec![bin.clone()],
            ..Places::default()
        });
        assert_eq!(only_path.adb, Some(Program::new(bin.join(exe("adb")))));
        assert_eq!(only_path.emulator, None);
    }

    #[cfg(unix)]
    #[test]
    fn an_xcode_that_is_not_selected_is_named_to_xcrun() {
        let root = tempfile::tempdir().unwrap();
        let tools = root.path().join("CommandLineTools");
        std::fs::create_dir_all(&tools).unwrap();
        let xcode = root.path().join("Xcode.app/Contents/Developer");
        program(&xcode.join("usr/bin/simctl"));
        let found = Toolchain::detect_in(&Places {
            xcode: vec![tools, xcode.clone()],
            ..Places::default()
        });
        let simctl = found.simctl.expect("simctl is found");
        assert_eq!(simctl.path, PathBuf::from("/usr/bin/xcrun"));
        assert_eq!(simctl.lead, ["simctl"]);
        assert_eq!(
            simctl.env,
            [("DEVELOPER_DIR".to_owned(), xcode.into_os_string())]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_run_is_passed_over() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path().join("platform-tools/adb");
        std::fs::create_dir_all(adb.parent().unwrap()).unwrap();
        std::fs::write(&adb, "").unwrap();
        let found = Toolchain::detect_in(&Places {
            sdks: vec![root.path().to_path_buf()],
            ..Places::default()
        });
        assert_eq!(found.adb, None);
    }
}
