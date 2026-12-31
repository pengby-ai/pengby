//! `pengby ssh` against a stand-in for OpenSSH: a script that notes how it was called, runs what it is given in a
//! shell of this computer with another home, and leads ports as `ssh -L` does. What finds the server, starts it and
//! talks to it through the tunnel is all the real thing.
#![cfg(unix)]

use serde_json::Value;
use std::{
    fs,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

const FORWARD: &str = "PENGBY_TEST_FORWARD";
const PATIENCE: Duration = Duration::from_secs(120);

/// Not a test of its own: the stand-in for `ssh` runs this binary again with [`FORWARD`] set, to lead one port to
/// another until it is ended.
#[test]
fn forwards_a_port_for_the_other_tests() {
    let Ok(ports) = std::env::var(FORWARD) else {
        return;
    };
    let (local, remote) = ports.split_once(' ').unwrap();
    let Ok(listener) = TcpListener::bind(local) else {
        eprintln!("bind [{local}]: Address already in use");
        std::process::exit(255);
    };
    // libtest wrote "test … " without ending the line.
    println!("\npengby-tunnel-ready");
    for client in listener.incoming().flatten() {
        let remote = remote.to_owned();
        std::thread::spawn(move || {
            let Ok(server) = TcpStream::connect(remote) else {
                return;
            };
            let (mut from, mut to) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from, &mut to);
                let _ = to.shutdown(std::net::Shutdown::Write);
            });
            let (mut from, mut to) = (server, client);
            let _ = std::io::copy(&mut from, &mut to);
            let _ = to.shutdown(std::net::Shutdown::Both);
        });
    }
}

const STAND_IN: &str = r#"#!/bin/sh
{ printf '%s\n' "$@"; echo =====; } >> "$FAKE/calls"
[ -f "$FAKE/refuse" ] && { cat "$FAKE/refuse" >&2; exit 255; }
case $1 in
  -N)
    echo $$ > "$FAKE/tunnel"
    for argument; do case $argument in 127.0.0.1:*:*) lead=$argument ;; esac; done
    rest=${lead#127.0.0.1:}
    PENGBY_TEST_FORWARD="127.0.0.1:${rest%%:*} ${rest#*:}" exec "$FAKE_TEST" --exact forwards_a_port_for_the_other_tests --nocapture ;;
esac
echo 'Welcome to the other computer'
exec env -i HOME="$FAKE/home" PATH=/usr/bin:/bin PENGBY_DATA_DIR="$FAKE/data" PENGBY_HOME="$FAKE/home" PENGBY_TEST_PROVIDER=1 PENGBY_TELEMETRY=0 sh
"#;

struct Fixture {
    folder: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::Builder::new().prefix("pssh").tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        fs::create_dir_all(root.join("home/it's a project")).unwrap();
        fs::create_dir_all(root.join("here/.ssh")).unwrap();
        program(&root.join("ssh"), STAND_IN);
        Self { folder, root }
    }

    fn with_pengby(self) -> Self {
        program(
            &self.root.join("home/.local/bin/pengby"),
            &format!(
                "#!/bin/sh\nexec '{}' \"$@\"\n",
                env!("CARGO_BIN_EXE_pengby")
            ),
        );
        self
    }

    fn pengby(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pengby"));
        command
            .args(arguments)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.join("here"))
            .env("PENGBY_DATA_DIR", self.root.join("here/data"))
            .env("PENGBY_TELEMETRY", "0")
            .env("PENGBY_SSH", self.root.join("ssh"))
            .env("FAKE", &self.root)
            .env("FAKE_TEST", std::env::current_exe().unwrap())
            .current_dir(&self.root);
        command
    }

    fn connect(&self, more: &[&str]) -> Connection {
        let mut arguments = vec!["ssh", "me@dev:2222", "--json"];
        arguments.extend(more);
        let mut child = self
            .pengby(&arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (send, lines) = channel();
        let output = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let _ = send.send(line);
            }
        });
        Connection {
            input: child.stdin.take(),
            child,
            lines,
        }
    }

    fn calls(&self) -> Vec<Vec<String>> {
        fs::read_to_string(self.root.join("calls"))
            .unwrap_or_default()
            .split("=====\n")
            .filter(|call| !call.is_empty())
            .map(|call| call.lines().map(str::to_owned).collect())
            .collect()
    }

    fn tunnel(&self) -> i32 {
        fs::read_to_string(self.root.join("tunnel"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    /// The server's own record on the other computer.
    fn server(&self) -> Value {
        let record = fs::read_dir(self.root.join("data/cache/workspaces"))
            .unwrap()
            .flatten()
            .map(|entry| entry.path().join("runtime.json"))
            .find(|file| file.exists())
            .expect("a server's record");
        serde_json::from_slice(&fs::read(record).unwrap()).unwrap()
    }

    fn stop_server(&self) {
        let _ = Command::new(env!("CARGO_BIN_EXE_pengby"))
            .args(["serve", "--stop", "--workspace"])
            .arg(self.root.join("home/it's a project"))
            .env("HOME", self.root.join("home"))
            .env("PENGBY_DATA_DIR", self.root.join("data"))
            .env("PENGBY_TELEMETRY", "0")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.root.join("data").exists() {
            self.stop_server();
        }
        let _ = fs::remove_dir_all(self.folder.path());
    }
}

struct Connection {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl Connection {
    fn next(&mut self) -> Value {
        match self.lines.recv_timeout(PATIENCE) {
            Ok(line) => serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON: {line}")),
            Err(error) => {
                let _ = self.child.kill();
                let mut said = String::new();
                let _ = self.child.stderr.take().unwrap().read_to_string(&mut said);
                panic!("no further line ({error}): {said}");
            }
        }
    }

    fn until(&mut self, state: &str) -> Value {
        loop {
            let line = self.next();
            if line["state"] == state {
                return line;
            }
            assert_ne!(line["state"], "failed", "{line}");
        }
    }

    /// Whether it ended well, and what it wrote to standard error.
    fn ended(mut self) -> (bool, String) {
        let deadline = Instant::now() + PATIENCE;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "it goes on");
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut said = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        (status.success(), said)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        drop(self.input.take());
    }
}

fn program(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
}

fn runs(pid: i32) -> bool {
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
}

fn gone_soon(pid: i32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while runs(pid) {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// `GET path` with the token, over a plain socket: the status line and the rest.
fn get(url: &str, token: &str, path: &str) -> std::io::Result<String> {
    let mut socket = TcpStream::connect(url.strip_prefix("http://").unwrap())?;
    socket.set_read_timeout(Some(Duration::from_secs(20)))?;
    write!(
        socket,
        "GET {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n",
        url.strip_prefix("http://").unwrap()
    )?;
    let mut answer = String::new();
    socket.read_to_string(&mut answer)?;
    Ok(answer)
}

#[test]
fn a_connection_leads_to_the_folders_server_and_ends_with_its_input() {
    let fixture = Fixture::new().with_pengby();
    let mut first = fixture.connect(&["--workspace", "~/it's a project"]);
    for step in ["check", "start", "tunnel"] {
        let line = first.next();
        assert_eq!(
            (&line["state"], &line["step"]),
            (&"connecting".into(), &step.into())
        );
    }
    let connected = first.next();
    let (url, token) = (
        connected["url"].as_str().unwrap(),
        connected["token"].as_str().unwrap(),
    );
    let project = fixture.root.join("home/it's a project");
    assert_eq!(connected["state"], "connected", "{connected}");
    assert_eq!(connected["workspace"], project.to_str().unwrap());
    assert_eq!(connected["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(connected["host"], "me@dev:2222");
    let server = fixture.server();
    assert_eq!(server["token"], token);
    assert_ne!(server["url"], url, "the port here is the tunnel's own");
    assert!(
        get(url, token, "/v1/info")
            .unwrap()
            .starts_with("HTTP/1.1 200")
    );
    assert!(
        get(url, "wrong", "/v1/info")
            .unwrap()
            .starts_with("HTTP/1.1 401")
    );

    let shared = [
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPath=none",
        "-o",
        "RemoteCommand=none",
        "-o",
        "LogLevel=ERROR",
    ];
    let lead = format!(
        "{}:127.0.0.1:{}",
        url.strip_prefix("http://").unwrap(),
        server["url"].as_str().unwrap().rsplit(':').next().unwrap()
    );
    let calls = fixture.calls();
    let expected: [Vec<&str>; 2] = [
        [
            &shared[..],
            &[
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "PermitLocalCommand=no",
                "-p",
                "2222",
                "--",
                "me@dev",
                "sh",
            ],
        ]
        .concat(),
        [
            &["-N"],
            &shared[..],
            &[
                "-o",
                "PermitLocalCommand=yes",
                "-o",
                "LocalCommand=echo pengby-tunnel-ready",
                "-L",
                &lead,
                "-p",
                "2222",
                "--",
                "me@dev",
            ],
        ]
        .concat(),
    ];
    assert_eq!(calls, expected);

    // A second one finds the server that runs, and each has a port of its own.
    let mut second = fixture.connect(&["--workspace", project.to_str().unwrap()]);
    let again = second.until("connected");
    assert_eq!(again["token"], token);
    assert_ne!(again["url"], url);
    assert_eq!(fixture.server()["pid"], server["pid"]);
    let tunnel = fixture.tunnel();
    // Stopped by a signal, it takes its tunnel along as well.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(i32::try_from(second.child.id()).unwrap()),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    assert!(second.ended().0);
    assert!(gone_soon(tunnel));

    drop(first.input.take());
    let (well, said) = first.ended();
    assert!(well, "{said}");
    assert!(!said.contains(token));
    assert!(get(url, token, "/healthz").is_err(), "the port is closed");
    assert!(
        runs(i32::try_from(server["pid"].as_u64().unwrap()).unwrap()),
        "the server goes on"
    );
    assert!(
        !fs::read_to_string(fixture.root.join("calls"))
            .unwrap()
            .contains(token)
    );
}

#[test]
fn a_lost_connection_comes_back_on_the_same_port() {
    let fixture = Fixture::new().with_pengby();
    let mut connection = fixture.connect(&["--workspace", "it's a project"]);
    let before = connection.until("connected");
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(fixture.tunnel()),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
    let lost = connection.next();
    assert_eq!(
        (&lost["state"], &lost["attempt"]),
        (&"reconnecting".into(), &1.into())
    );
    assert!(
        lost["message"].as_str().unwrap().contains("me@dev"),
        "{lost}"
    );
    let after = connection.next();
    assert_eq!(after, before, "the same server on the same port");

    // A server that was stopped is started again, with a token of its own.
    fixture.stop_server();
    assert_eq!(connection.next()["state"], "reconnecting");
    let after = connection.until("connected");
    assert_eq!(after["url"], before["url"]);
    assert_ne!(after["token"], before["token"]);
    let url = after["url"].as_str().unwrap();
    assert!(
        get(url, after["token"].as_str().unwrap(), "/v1/info")
            .unwrap()
            .starts_with("HTTP/1.1 200")
    );

    // What cannot be helped by trying again ends it.
    fs::write(
        fixture.root.join("refuse"),
        "Host key verification failed.\n",
    )
    .unwrap();
    let tunnel = fixture.tunnel();
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(tunnel),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
    assert_eq!(connection.next()["state"], "reconnecting");
    assert_eq!(connection.next()["code"], "host-key");
    assert!(!connection.ended().0);
}

#[test]
fn what_keeps_a_connection_from_opening_is_said_with_its_remedy() {
    let fixture = Fixture::new();
    let failed = |more: &[&str]| {
        let mut connection = fixture.connect(more);
        let line = loop {
            let line = connection.next();
            if line["state"] != "connecting" {
                break line;
            }
        };
        assert_eq!(line["state"], "failed", "{line}");
        let (well, said) = connection.ended();
        assert!(!well);
        assert!(said.contains(line["message"].as_str().unwrap()), "{said}");
        line
    };
    let here_already = [
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/Applications/Pengby.app/Contents/Resources/bin",
    ]
    .iter()
    .any(|place| {
        ["pengby", "haarness"]
            .iter()
            .any(|name| Path::new(place).join(name).exists())
    });
    if !here_already {
        let line = failed(&[]);
        assert_eq!(line["code"], "not-installed");
        assert_eq!(
            line["install"],
            "curl -fsSL https://pengby.com/install.sh | sh -s -- --no-desktop"
        );
    }
    assert_eq!(
        failed(&["--workspace", "/no/such/folder"])["code"],
        "no-folder"
    );
    for (said, code) in [
        ("me@dev: Permission denied (publickey).\n", "auth"),
        (
            "ssh: connect to host dev port 2222: Connection refused\n",
            "unreachable",
        ),
        ("Host key verification failed.\n", "host-key"),
    ] {
        fs::write(fixture.root.join("refuse"), said).unwrap();
        assert_eq!(failed(&[])["code"], code);
    }
}

#[test]
fn a_target_that_is_none_and_a_missing_ssh_never_start_anything() {
    let fixture = Fixture::new();
    let line = |command: &mut Command| -> Value {
        let output = command.stdin(Stdio::piped()).output().unwrap();
        assert!(!output.status.success());
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            serde_json::from_str(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .lines()
                    .last()
                    .unwrap(),
            )
            .unwrap()
        })
    };
    for target in ["dev;id", "$(id)", "me@-oProxyCommand=id", "de v"] {
        assert_eq!(
            line(&mut fixture.pengby(&["ssh", "--json", target]))["code"],
            "invalid-target"
        );
    }
    assert!(fixture.calls().is_empty());
    let missing = line(
        fixture
            .pengby(&["ssh", "--json", "dev"])
            .env("PENGBY_SSH", "/no/such/ssh"),
    );
    assert_eq!(missing["code"], "no-ssh");
}

#[test]
fn the_configurations_hosts_are_listed_without_its_keys() {
    let fixture = Fixture::new();
    let list = || {
        let output = fixture
            .pengby(&["ssh", "--hosts", "--json"])
            .output()
            .unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(list(), serde_json::json!([]));
    fs::write(
        fixture.root.join("here/.ssh/config"),
        "Host dev\n HostName 10.0.0.5\n User me\n Port 22\n IdentityFile ~/.ssh/private\nHost *.lab bare\n",
    )
    .unwrap();
    assert_eq!(
        list(),
        serde_json::json!([
            {"alias": "dev", "hostname": "10.0.0.5", "user": "me", "port": 22},
            {"alias": "bare"},
        ])
    );
    assert!(fixture.calls().is_empty());
}
