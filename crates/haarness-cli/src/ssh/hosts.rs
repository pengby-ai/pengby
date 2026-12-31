//! The computers `~/.ssh/config` names, for a client to suggest.
//!
//! Only `Host`, `HostName`, `User`, `Port` and `Include` are read. Every other line is passed over, those that name
//! keys and certificates too, so nothing of them is ever in the answer, and no file they name is opened.

use super::target::Target;
use serde::Serialize;
use std::{
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};

/// As deep as `ssh` itself follows `Include`.
const MOST_DEPTH: usize = 16;
const MOST_FILES: usize = 128;
const MOST_BYTES: u64 = 1024 * 1024;
const MOST_HOSTS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Host {
    pub(super) alias: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) hostname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) port: Option<u16>,
}

/// One `Host` section, or the lines before the first one.
struct Section {
    /// None applies to every host, and `Some` of none to no host that can be told here (`Match`).
    patterns: Option<Vec<String>>,
    hostname: Option<String>,
    user: Option<String>,
    port: Option<u16>,
}

impl Section {
    const fn new(patterns: Option<Vec<String>>) -> Self {
        Self {
            patterns,
            hostname: None,
            user: None,
            port: None,
        }
    }

    fn applies(&self, alias: &str) -> bool {
        let Some(patterns) = &self.patterns else {
            return true;
        };
        let mut named = false;
        for pattern in patterns {
            match pattern.strip_prefix('!') {
                Some(pattern) if matches(pattern, alias) => return false,
                Some(_) => {}
                None => named |= matches(pattern, alias),
            }
        }
        named
    }
}

/// The hosts a person can name, in the order their files give them, with what `ssh` would use for each: the first
/// value found wins, a `Host *` section's included. None without a configuration.
pub(super) fn known(home: &Path) -> Vec<Host> {
    let folder = home.join(".ssh");
    let mut reader = Reader {
        home,
        folder: &folder,
        files: 0,
        sections: vec![Section::new(None)],
    };
    reader.read(&folder.join("config"), 0);
    let sections = reader.sections;
    let mut hosts: Vec<Host> = Vec::new();
    for alias in sections
        .iter()
        .flat_map(|section| section.patterns.iter().flatten())
    {
        // A pattern, `*`, `?` or `!` in it, is no name to connect to, and neither is what `ssh` would refuse.
        if !Target::names_host(alias) || hosts.iter().any(|host| host.alias == *alias) {
            continue;
        }
        let mut host = Host {
            alias: alias.clone(),
            hostname: None,
            user: None,
            port: None,
        };
        for section in sections.iter().filter(|section| section.applies(alias)) {
            host.hostname = host.hostname.or_else(|| section.hostname.clone());
            host.user = host.user.or_else(|| section.user.clone());
            host.port = host.port.or(section.port);
        }
        host.hostname = host
            .hostname
            .map(|name| name.replace("%h", alias).replace("%%", "%"));
        hosts.push(host);
        if hosts.len() == MOST_HOSTS {
            break;
        }
    }
    hosts
}

struct Reader<'a> {
    home: &'a Path,
    folder: &'a Path,
    files: usize,
    sections: Vec<Section>,
}

impl Reader<'_> {
    fn read(&mut self, file: &Path, depth: usize) {
        if depth > MOST_DEPTH || self.files >= MOST_FILES {
            return;
        }
        self.files += 1;
        // A pipe or a device would never end.
        if !fs::metadata(file).is_ok_and(|found| found.is_file() && found.len() <= MOST_BYTES) {
            return;
        }
        let mut bytes = Vec::new();
        if fs::File::open(file)
            .and_then(|file| file.take(MOST_BYTES).read_to_end(&mut bytes))
            .is_err()
        {
            return;
        }
        for line in String::from_utf8_lossy(&bytes).lines() {
            self.line(line, depth);
        }
    }

    fn line(&mut self, line: &str, depth: usize) {
        let line = line.trim();
        let end = line
            .find(|character: char| character.is_whitespace() || character == '=')
            .unwrap_or(line.len());
        let (keyword, rest) = line.split_at(end);
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest);
        match keyword.to_ascii_lowercase().as_str() {
            "host" => self.sections.push(Section::new(Some(words(rest)))),
            // What a condition says is for `ssh` to find out.
            "match" => {
                let all =
                    matches!(words(rest).as_slice(), [only] if only.eq_ignore_ascii_case("all"));
                self.sections.push(Section::new((!all).then(Vec::new)));
            }
            "hostname" => self.set(rest, |section, value| {
                section.hostname.get_or_insert(value);
            }),
            "user" => self.set(rest, |section, value| {
                section.user.get_or_insert(value);
            }),
            "port" => self.set(rest, |section, value| {
                section.port = section
                    .port
                    .or_else(|| value.parse().ok().filter(|port| *port > 0));
            }),
            "include" => {
                for name in words(rest) {
                    self.include(&name, depth);
                }
            }
            _ => {}
        }
    }

    fn set(&mut self, rest: &str, set: impl FnOnce(&mut Section, String)) {
        if let (Some(value), Some(section)) =
            (words(rest).into_iter().next(), self.sections.last_mut())
        {
            set(section, value);
        }
    }

    /// Files are looked for from `~/.ssh`, and a name may be a pattern. What follows the line belongs to the section
    /// it is in again.
    fn include(&mut self, name: &str, depth: usize) {
        let path = match name.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => self.folder.join(name),
        };
        let current = self.sections.last().map(|section| section.patterns.clone());
        let files: Vec<PathBuf> = path
            .to_str()
            .and_then(|pattern| glob::glob(pattern).ok())
            .into_iter()
            .flatten()
            .flatten()
            .take(MOST_FILES)
            .collect();
        for file in files {
            self.read(&file, depth + 1);
        }
        self.sections.push(Section::new(current.flatten()));
    }
}

/// The words of a line, `"quoted ones"` whole, up to a comment.
fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut characters = text.trim().chars().peekable();
    while let Some(first) = characters.next() {
        if first.is_whitespace() {
            continue;
        }
        if first == '#' {
            break;
        }
        let mut word = String::new();
        if first == '"' {
            word.extend(
                characters
                    .by_ref()
                    .take_while(|character| *character != '"'),
            );
        } else {
            word.push(first);
            while let Some(character) = characters.next_if(|character| !character.is_whitespace()) {
                word.push(character);
            }
        }
        words.push(word);
    }
    words
}

/// Whether `pattern`, with `*` for any run and `?` for one character, is all of `text`.
fn matches(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    let (mut at, mut read) = (0, 0);
    // Where the last `*` was, and how much of the text it stands for so far.
    let mut star: Option<(usize, usize)> = None;
    while read < text.len() {
        if pattern.get(at) == Some(&'*') {
            star = Some((at, read));
            at += 1;
        } else if pattern
            .get(at)
            .is_some_and(|character| *character == '?' || *character == text[read])
        {
            at += 1;
            read += 1;
        } else if let Some((place, taken)) = star {
            star = Some((place, taken + 1));
            at = place + 1;
            read = taken + 1;
        } else {
            return false;
        }
    }
    pattern[at..].iter().all(|character| *character == '*')
}

#[cfg(test)]
mod tests {
    use super::{Host, known, matches};
    use std::path::Path;

    fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let file = home.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        home
    }

    fn host(alias: &str, hostname: Option<&str>, user: Option<&str>, port: Option<u16>) -> Host {
        Host {
            alias: alias.into(),
            hostname: hostname.map(str::to_owned),
            user: user.map(str::to_owned),
            port,
        }
    }

    #[test]
    fn hosts_come_with_what_ssh_would_use_and_patterns_stay_out() {
        let home = home(&[(
            ".ssh/config",
            "# Work\n\
             Host dev  build-?? !old *.internal\n\
             \tHostName 10.0.0.5\n\
             \tUser me # the short one\n\
             \tIdentityFile ~/.ssh/very_secret_key\n\
             \n\
             host=\"gpu\"\n\
             hostname = %h.lab.example\n\
             port=2222\n\
             port 2223\n\
             Match host dev exec \"touch /tmp/never\"\n\
             User nobody\n\
             Host *\n\
             User everyone\n\
             Port 22\n",
        )]);
        let hosts = known(home.path());
        assert_eq!(
            hosts,
            [
                host("dev", Some("10.0.0.5"), Some("me"), Some(22)),
                host("gpu", Some("gpu.lab.example"), Some("everyone"), Some(2222)),
            ]
        );
        assert!(!serde_json::to_string(&hosts).unwrap().contains("secret"));
    }

    #[test]
    fn unset_values_are_left_out() {
        let home = home(&[(".ssh/config", "Host plain\nPort nonsense\n")]);
        assert_eq!(
            serde_json::to_string(&known(home.path())).unwrap(),
            r#"[{"alias":"plain"}]"#
        );
        assert!(known(Path::new("/nowhere/at/all")).is_empty());
    }

    #[test]
    fn included_files_count_and_one_that_includes_itself_ends() {
        let home = home(&[
            (
                ".ssh/config",
                "Host first\nInclude config.d/*.conf ~/more/ssh missing\nUser me\nHost last\n",
            ),
            (
                ".ssh/config.d/a.conf",
                "Host second\nHostName two.example\nInclude config.d/a.conf\n",
            ),
            ("more/ssh", "Host third\nPort 2200\n"),
        ]);
        let hosts = known(home.path());
        assert_eq!(
            hosts,
            [
                host("first", None, Some("me"), None),
                host("second", Some("two.example"), None, None),
                host("third", None, None, Some(2200)),
                host("last", None, None, None),
            ]
        );
    }

    #[test]
    fn names_that_could_not_be_connected_to_are_no_suggestions() {
        let home = home(&[(
            ".ssh/config",
            "Host -oProxyCommand=x $(id) a;b me@x ok ok\n",
        )]);
        assert_eq!(known(home.path()), [host("ok", None, None, None)]);
    }

    #[cfg(unix)]
    #[test]
    fn a_configuration_that_is_no_file_is_not_waited_for() {
        let home = home(&[(".ssh/keep", "")]);
        let status = std::process::Command::new("mkfifo")
            .arg(home.path().join(".ssh/config"))
            .status()
            .unwrap();
        assert!(status.success());
        assert!(known(home.path()).is_empty());
    }

    #[test]
    fn patterns_match_as_ssh_matches_them() {
        for (pattern, text, expected) in [
            ("*", "", true),
            ("*", "dev", true),
            ("*.example", "a.b.example", true),
            ("*.example", "example", false),
            ("d?v", "dev", true),
            ("d?v", "dv", false),
            ("a*b*c", "a-b-b-c", true),
            ("a*b*c", "a-b-b", false),
        ] {
            assert_eq!(matches(pattern, text), expected, "{pattern} {text}");
        }
    }
}
