//! What runs on the other computer: a script that finds Pengby there, opens the folder's server and says how it went.
//!
//! The script goes in on standard input, to the `sh` that the person's login shell there starts, so it reads the same
//! whatever that shell is. The server is the one `pengby` itself would use for the folder: `pengby desktop`, asked to
//! `connect`, answers with the running one or starts it in the background. Its answer holds the server's token and
//! goes straight to standard output, never through a command line, which other people on that computer could read.

use haarness_protocol::brand;
use serde::Deserialize;
use std::{fmt::Write as _, net::IpAddr};

/// Starts each line the script says, so what a login shell prints on its own is not taken for one.
const MARK: &str = "pengby-ssh:";

/// The line that installs Pengby there, as the README and `install.sh` give it.
pub(super) fn install_command() -> String {
    format!(
        "curl -fsSL {}/install.sh | sh -s -- --no-desktop",
        brand::CLOUD_URL
    )
}

/// What a connection asks for on the other computer.
#[derive(Debug, Clone, Default)]
pub(super) struct Request {
    /// The folder as it was typed: absolute, or from the home folder there.
    pub(super) folder: String,
    /// The same folder below the home there, for one a shell here already gave this computer's home (`~/app`).
    pub(super) below_home: Option<String>,
    /// Install Pengby when it is missing.
    pub(super) install: bool,
    /// Leave the project's own configuration out.
    pub(super) without_project_config: bool,
}

/// Something the script said.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Said {
    Installing,
    Starting,
    NoFolder,
    NotInstalled,
    NoCurl,
    InstallFailed,
    /// The server the folder has.
    Server(Server),
}

/// The folder's server as `pengby desktop` answers. No `Debug` shows the token.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub(super) struct Server {
    url: String,
    pub(super) token: String,
    pub(super) workspace: String,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Server")
            .field("url", &self.url)
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Where the other computer reaches it, as `ssh -L` takes it. A server that listens on every address is reached
    /// on the loopback one.
    pub(super) fn address(&self) -> Option<String> {
        let url = url::Url::parse(&self.url).ok()?;
        let port = url.port_or_known_default()?;
        let host = match url.host()? {
            url::Host::Ipv4(address) if address.is_unspecified() => "127.0.0.1".to_owned(),
            url::Host::Ipv6(address) if address.is_unspecified() => "[::1]".to_owned(),
            url::Host::Ipv4(address) => address.to_string(),
            url::Host::Ipv6(address) => format!("[{}]", IpAddr::from(address)),
            url::Host::Domain("localhost") => "127.0.0.1".to_owned(),
            url::Host::Domain(_) => return None,
        };
        Some(format!("{host}:{port}"))
    }
}

/// Reads one line of the script's output; nothing for a line that is not its own.
pub(super) fn read(line: &str) -> Option<Said> {
    Some(match line.trim().strip_prefix(MARK)? {
        "install" => Said::Installing,
        "start" => Said::Starting,
        "no-folder" => Said::NoFolder,
        "not-installed" => Said::NotInstalled,
        "no-curl" => Said::NoCurl,
        "install-failed" => Said::InstallFailed,
        answer => Said::Server(serde_json::from_str(answer).ok()?),
    })
}

/// `text` as one word of a POSIX shell, whatever is in it.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The folder as a word of the script: absolute, so that no name can be taken for an option or looked up elsewhere.
fn folder_word(folder: &str) -> String {
    match folder {
        "" | "." | "~" | "~/" => r#""$HOME""#.to_owned(),
        _ if folder.starts_with('/') => quoted(folder),
        _ => {
            let below = folder.strip_prefix("~/").unwrap_or(folder);
            format!(r#""$HOME"/{}"#, quoted(below.trim_start_matches('/')))
        }
    }
}

/// The whole script. It is one function called at its end, so `sh` has read all of it before anything runs that
/// could read on from the same input.
pub(super) fn script(request: &Request) -> String {
    let mut script = String::from(FIND);
    let _ = writeln!(
        script,
        "main() {{\n  folder={}",
        folder_word(&request.folder)
    );
    if let Some(below) = &request.below_home {
        let _ = writeln!(
            script,
            "  [ -d \"$folder\" ] || folder={}",
            folder_word(&format!("~/{below}"))
        );
    }
    script.push_str("  cd \"$folder\" 2>/dev/null || { say no-folder; return; }\n");
    if request.install {
        let _ = write!(
            script,
            r#"  if ! find_pengby; then
    command -v curl >/dev/null 2>&1 || {{ say no-curl; return; }}
    say install
    {{ installer=$(curl -fsSL {url}/install.sh) && printf '%s\n' "$installer" | sh -s -- --no-desktop; }} >&2 || {{ say install-failed; return; }}
    find_pengby || {{ say install-failed; return; }}
  fi
"#,
            url = brand::CLOUD_URL
        );
    } else {
        script.push_str("  find_pengby || { say not-installed; return; }\n");
    }
    let _ = write!(
        script,
        r#"  say start
  printf pengby-ssh:
  printf '%s' '{{"action":"connect"}}' | "$pengby" --workspace "$PWD"{config} desktop
}}
main </dev/null
"#,
        config = if request.without_project_config {
            " --disable-project-config"
        } else {
            ""
        }
    );
    script
}

/// Finds the program: what the shell there finds first, then where the installer and package managers put it, since a
/// shell that is not interactive often lacks those folders. The former name counts where the present one is nowhere.
const FIND: &str = r#"say() { printf 'pengby-ssh:%s\n' "$1"; }
usable() { [ -f "$1" ] && [ -x "$1" ] && pengby=$1; }
find_pengby() {
  for name in pengby haarness; do
    found=$(command -v "$name" 2>/dev/null) || found=
    case $found in /*) usable "$found" && return 0 ;; esac
    for place in "${PENGBY_INSTALL_DIR:-$HOME/.local/bin}" "$HOME/.local/bin" /usr/local/bin /opt/homebrew/bin "$HOME/bin" \
      "$HOME/Applications/Pengby.app/Contents/Resources/bin" /Applications/Pengby.app/Contents/Resources/bin; do
      usable "$place/$name" && return 0
    done
  done
  return 1
}
"#;

#[cfg(test)]
mod tests {
    use super::{Request, Said, Server, folder_word, install_command, quoted, read, script};

    fn server(url: &str) -> Server {
        Server {
            url: url.into(),
            token: "hidden".into(),
            workspace: "/w".into(),
        }
    }

    #[test]
    fn a_server_is_reached_where_it_listens() {
        for (url, address) in [
            ("http://127.0.0.1:53121", Some("127.0.0.1:53121")),
            ("http://0.0.0.0:4096/", Some("127.0.0.1:4096")),
            ("http://[::1]:4096", Some("[::1]:4096")),
            ("http://[::]:4096", Some("[::1]:4096")),
            ("http://192.168.1.5:4096", Some("192.168.1.5:4096")),
            ("http://localhost:4096", Some("127.0.0.1:4096")),
            ("http://evil.example:4096", None),
            ("-L 1:2:3", None),
        ] {
            assert_eq!(server(url).address().as_deref(), address, "{url}");
        }
        assert!(!format!("{:?}", server("http://127.0.0.1:1")).contains("hidden"));
    }

    #[test]
    fn only_the_scripts_own_lines_are_read() {
        assert_eq!(read("Welcome to build-box!"), None);
        assert_eq!(
            read(r#"{"url":"http://127.0.0.1:1","token":"t","workspace":"/w"}"#),
            None
        );
        assert_eq!(read("pengby-ssh:something new"), None);
        assert_eq!(read("pengby-ssh:start\r"), Some(Said::Starting));
        assert_eq!(
            read(
                r#"pengby-ssh:{"schemaVersion":1,"url":"http://127.0.0.1:1","token":"hidden","workspace":"/w"}"#
            ),
            Some(Said::Server(server("http://127.0.0.1:1")))
        );
    }

    #[test]
    fn a_folder_is_absolute_or_below_the_home_there() {
        for (folder, word) in [
            ("", r#""$HOME""#),
            (".", r#""$HOME""#),
            ("~", r#""$HOME""#),
            ("~/code/app", r#""$HOME"/'code/app'"#),
            ("code/app", r#""$HOME"/'code/app'"#),
            ("-rf", r#""$HOME"/'-rf'"#),
            ("~other/app", r#""$HOME"/'~other/app'"#),
            ("/srv/it's", r"'/srv/it'\''s'"),
        ] {
            assert_eq!(folder_word(folder), word, "{folder}");
        }
        assert_eq!(quoted("a'b"), r"'a'\''b'");
    }

    #[test]
    fn the_install_line_is_the_documented_one() {
        let readme = include_str!("../../../../README.md");
        assert!(readme.contains(&install_command()), "{}", install_command());
        let install = script(&Request {
            install: true,
            ..Request::default()
        });
        assert!(install.contains("https://pengby.com/install.sh"));
        assert!(!script(&Request::default()).contains("curl"));
    }

    /// The script in a real `sh`, with a stand-in for Pengby that says how it was called.
    #[cfg(unix)]
    mod run {
        use super::super::{Request, Said, read, script};
        use std::{
            fs,
            io::Write as _,
            os::unix::fs::PermissionsExt as _,
            path::Path,
            process::{Command, Stdio},
        };

        const STAND_IN: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$HOME/called"
cat > "$HOME/asked"
printf '{"url":"http://127.0.0.1:7","token":"t","workspace":"/w"}\n'
"#;

        fn program(file: &Path, text: &str) {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn run(home: &Path, request: &Request) -> Vec<Said> {
            let mut shell = Command::new("/bin/sh")
                .env_clear()
                .env("HOME", home)
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", home.join("path").display()),
                )
                .current_dir("/")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            shell
                .stdin
                .take()
                .unwrap()
                .write_all(script(request).as_bytes())
                .unwrap();
            let output = shell.wait_with_output().unwrap();
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter_map(read)
                .collect()
        }

        fn called(home: &Path) -> String {
            fs::read_to_string(home.join("called")).unwrap()
        }

        #[test]
        fn a_hostile_folder_name_is_only_ever_a_name() {
            let home = tempfile::tempdir().unwrap();
            let home = dunce::canonicalize(home.path()).unwrap();
            program(&home.join(".local/bin/pengby"), STAND_IN);
            for name in [
                "it's",
                "$(touch $HOME/ran)",
                "`touch $HOME/ran`",
                "a;touch $HOME/ran;",
                "' ; touch $HOME/ran ; '",
                "two  spaces",
                "-rf",
                "new\nline",
                "star*",
                "back\\slash",
                "\"$HOME\"",
                "~",
            ] {
                // A name with a slash in it is a folder in a folder.
                fs::create_dir_all(home.join(name)).unwrap();
                for folder in [
                    format!("~/{name}"),
                    home.join(name).to_str().unwrap().to_owned(),
                ] {
                    let said = run(
                        &home,
                        &Request {
                            folder: folder.clone(),
                            ..Request::default()
                        },
                    );
                    assert!(
                        matches!(said.as_slice(), [Said::Starting, Said::Server(_)]),
                        "{folder}: {said:?}"
                    );
                    assert_eq!(
                        called(&home),
                        format!("--workspace\n{}\ndesktop\n", home.join(name).display()),
                        "{folder}"
                    );
                }
            }
            assert!(!home.join("ran").exists());
            assert_eq!(
                fs::read_to_string(home.join("asked")).unwrap(),
                r#"{"action":"connect"}"#
            );
        }

        #[test]
        fn what_is_missing_is_told_apart() {
            let home = tempfile::tempdir().unwrap();
            let home = home.path();
            let request = |folder: &str| Request {
                folder: folder.into(),
                ..Request::default()
            };
            assert_eq!(run(home, &request("~/missing")), [Said::NoFolder]);
            // This also covers a computer with Pengby in a folder for everyone.
            if ![
                "/usr/local/bin",
                "/opt/homebrew/bin",
                "/Applications/Pengby.app/Contents/Resources/bin",
            ]
            .iter()
            .any(|place| {
                ["pengby", "haarness"]
                    .iter()
                    .any(|name| Path::new(place).join(name).exists())
            }) {
                assert_eq!(run(home, &request("")), [Said::NotInstalled]);
            }
            // The former name is found too, and what the shell finds goes first.
            program(&home.join(".local/bin/haarness"), STAND_IN);
            program(&home.join("path/pengby"), STAND_IN);
            let said = run(
                home,
                &Request {
                    without_project_config: true,
                    ..request("")
                },
            );
            assert!(
                matches!(said.as_slice(), [Said::Starting, Said::Server(_)]),
                "{said:?}"
            );
            assert!(called(home).ends_with("--disable-project-config\ndesktop\n"));
        }

        #[test]
        fn a_folder_given_with_this_computers_home_is_found_below_that_one() {
            let home = tempfile::tempdir().unwrap();
            let home = dunce::canonicalize(home.path()).unwrap();
            program(&home.join(".local/bin/pengby"), STAND_IN);
            fs::create_dir_all(home.join("code/app")).unwrap();
            let request = Request {
                folder: "/Users/someone-else-entirely/code/app".into(),
                below_home: Some("code/app".into()),
                ..Request::default()
            };
            assert!(matches!(
                run(&home, &request).as_slice(),
                [Said::Starting, Said::Server(_)]
            ));
            assert!(called(&home).contains(home.join("code/app").to_str().unwrap()));
        }

        #[test]
        fn a_missing_pengby_is_installed_when_asked() {
            let home = tempfile::tempdir().unwrap();
            let home = home.path();
            let request = Request {
                install: true,
                ..Request::default()
            };
            if [
                "/usr/local/bin",
                "/opt/homebrew/bin",
                "/Applications/Pengby.app/Contents/Resources/bin",
            ]
            .iter()
            .any(|place| {
                ["pengby", "haarness"]
                    .iter()
                    .any(|name| Path::new(place).join(name).exists())
            }) {
                return;
            }
            program(
                &home.join("path/curl"),
                "#!/bin/sh\necho 'no network' >&2\nexit 6\n",
            );
            assert_eq!(run(home, &request), [Said::Installing, Said::InstallFailed]);
            // The installer reads nothing of the script, and what it prints is not taken for an answer.
            program(
                &home.join("path/curl"),
                "#!/bin/sh\ncat <<'INSTALLER'\n{\necho \"pengby-ssh:no-folder\"\ncat >/dev/null\necho \"$@\" > \"$HOME/arguments\"\nmkdir -p \"$HOME/.local/bin\"\ncp \"$HOME/stand-in\" \"$HOME/.local/bin/pengby\"\n}\nINSTALLER\n",
            );
            program(&home.join("stand-in"), STAND_IN);
            let said = run(home, &request);
            assert!(
                matches!(
                    said.as_slice(),
                    [Said::Installing, Said::Starting, Said::Server(_)]
                ),
                "{said:?}"
            );
            assert_eq!(
                fs::read_to_string(home.join("arguments")).unwrap(),
                "--no-desktop\n"
            );
        }
    }
}
