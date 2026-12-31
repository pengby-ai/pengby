//! Where `pengby ssh` connects: what a person types, taken apart and checked before any of it reaches `ssh`.

use std::net::Ipv6Addr;

/// Longer than any host name and user name together.
const MOST_CHARACTERS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    /// As it was typed.
    pub(super) said: String,
    user: Option<String>,
    host: String,
    port: Option<u16>,
}

impl Target {
    /// `host`, `user@host`, either with `:port`, an IPv6 address (in brackets when a port follows), `ssh://…`, or a
    /// name from the SSH configuration, which reads as a host. The error says what is wrong with it.
    ///
    /// Only letters, digits and a few marks pass: a name goes on to `ProxyCommand` and the like, which `ssh` hands
    /// to a shell, and one that starts with a dash would be read as an option.
    pub(super) fn parse(said: &str) -> Result<Self, String> {
        let wrong = |why: &str| {
            Err(format!(
                "“{}” is not a computer to connect to: {why}.",
                shown(said)
            ))
        };
        if said.is_empty() {
            return Err("Name the computer to connect to, such as me@build-box or a Host from ~/.ssh/config.".into());
        }
        if said.chars().count() > MOST_CHARACTERS {
            return wrong("it is too long");
        }
        let rest = match said.split_at_checked(6) {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("ssh://") => {
                let rest = rest.strip_suffix('/').unwrap_or(rest);
                if rest.contains('/') {
                    return wrong(
                        "an ssh:// address ends with the host and its port; give the folder with --workspace",
                    );
                }
                rest
            }
            _ => said,
        };
        // A user name may hold an @ of its own (`me@corp.example@host`).
        let (user, place) = match rest.rsplit_once('@') {
            Some((user, place)) => (Some(user), place),
            None => (None, rest),
        };
        if let Some(user) = user {
            if user.contains(':') {
                return wrong("a password cannot be given here; use an SSH key");
            }
            if user.is_empty() || user.starts_with('-') || !user.chars().all(user_character) {
                return wrong("the user name has a character that is not allowed there");
            }
        }
        let (host, port) = if let Some(bracketed) = place.strip_prefix('[') {
            let Some((host, after)) = bracketed.split_once(']') else {
                return wrong("the bracket is not closed");
            };
            if !ipv6(host) {
                return wrong("only an IPv6 address goes in brackets");
            }
            match after.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if after.is_empty() => (host, None),
                None => return wrong("only a port may follow the bracket"),
            }
        } else if ipv6(place) {
            (place, None)
        } else {
            match place.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (place, None),
            }
        };
        if host.is_empty() {
            return wrong("the host is missing");
        }
        if !ipv6(host) && (host.starts_with('-') || !host.chars().all(host_character)) {
            return wrong("the host has a character that is not allowed there");
        }
        let port = match port {
            None => None,
            Some(port) => match port.parse::<u16>() {
                Ok(number) if number > 0 && port.bytes().all(|byte| byte.is_ascii_digit()) => {
                    Some(number)
                }
                _ => return wrong("the port is a number from 1 to 65535"),
            },
        };
        Ok(Self {
            said: said.to_owned(),
            user: user.map(str::to_owned),
            host: host.to_owned(),
            port,
        })
    }

    /// Whether `name` is a host name alone, as a `Host` of the SSH configuration must be to connect by it.
    pub(super) fn names_host(name: &str) -> bool {
        Self::parse(name).is_ok_and(|target| {
            target.user.is_none() && target.port.is_none() && target.host == name
        })
    }

    /// The end of an `ssh` command line that names this computer. `--` ends the options, so nothing after it can be
    /// taken for one.
    pub(super) fn arguments(&self) -> Vec<String> {
        let mut arguments = Vec::new();
        if let Some(port) = self.port {
            arguments.extend(["-p".to_owned(), port.to_string()]);
        }
        arguments.extend(["--".to_owned(), self.destination()]);
        arguments
    }

    fn destination(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// The command a person types in a terminal to reach it. Nothing in it needs quoting.
    pub(super) fn command(&self) -> String {
        match self.port {
            Some(port) => format!("ssh -p {port} {}", self.destination()),
            None => format!("ssh {}", self.destination()),
        }
    }

    /// Its name in `known_hosts`, for `ssh-keygen -R`.
    pub(super) fn known_as(&self) -> String {
        match self.port {
            Some(port) if port != 22 => format!("'[{}]:{port}'", self.host),
            _ => self.host.clone(),
        }
    }
}

/// An IPv6 address, with or without the interface it is on (`fe80::1%en0`).
fn ipv6(text: &str) -> bool {
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (text, None),
    };
    address.parse::<Ipv6Addr>().is_ok()
        && zone.is_none_or(|zone| {
            !zone.is_empty() && zone.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

fn host_character(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '.' | '_' | '-')
}

fn user_character(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '.' | '_' | '-' | '+' | '@')
}

/// What was typed, fit for a message: no control characters, and not endless.
fn shown(text: &str) -> String {
    haarness_core::redact::log_text(text, 80)
}

#[cfg(test)]
mod tests {
    use super::Target;

    #[test]
    fn a_target_is_read_in_every_way_people_write_one() {
        for (said, arguments) in [
            ("dev", vec!["--", "dev"]),
            ("me@build-box", vec!["--", "me@build-box"]),
            ("10.0.0.5:2222", vec!["-p", "2222", "--", "10.0.0.5"]),
            (
                "me@host.example:22",
                vec!["-p", "22", "--", "me@host.example"],
            ),
            (
                "[fe80::1%en0]:2200",
                vec!["-p", "2200", "--", "fe80::1%en0"],
            ),
            ("me@[2001:db8::7]", vec!["--", "me@2001:db8::7"]),
            ("2001:db8::7", vec!["--", "2001:db8::7"]),
            ("me@corp.example@host", vec!["--", "me@corp.example@host"]),
            ("ssh://me@host:2222/", vec!["-p", "2222", "--", "me@host"]),
            ("SSH://host", vec!["--", "host"]),
            ("büro_1", vec!["--", "büro_1"]),
        ] {
            let target = Target::parse(said).unwrap_or_else(|error| panic!("{said}: {error}"));
            assert_eq!(target.arguments(), arguments, "{said}");
            assert_eq!(target.said, said);
        }
    }

    #[test]
    fn nothing_a_shell_or_ssh_would_act_on_is_a_target() {
        for said in [
            "",
            "-oProxyCommand=touch /tmp/x",
            "-v",
            "me@-oProxyCommand=x",
            "-x@host",
            "ho st",
            "host\n",
            "host\t",
            "host\u{7}",
            "$(touch x)",
            "`id`",
            "a;b",
            "a|b",
            "a&b",
            "a>b",
            "a'b",
            "a\"b",
            "a\\b",
            "a{b,c}",
            "*",
            "dev?",
            "!dev",
            "%h",
            "me;x@host",
            "me:secret@host",
            "@host",
            "me@",
            "host:",
            "host:0",
            "host:70000",
            "host:+22",
            "host:22x",
            "[host]:22",
            "[::1",
            "[::1]22",
            "fe80::1%$(id)",
            "ssh://host/folder",
            "ssh://",
            "../host",
            &"a".repeat(600),
        ] {
            let error = Target::parse(said).expect_err(said);
            assert!(!error.contains(['\n', '\u{7}']), "{error:?}");
        }
    }

    #[test]
    fn a_message_names_the_command_and_key_for_the_port() {
        let target = Target::parse("me@host:2222").unwrap();
        assert_eq!(target.command(), "ssh -p 2222 me@host");
        assert_eq!(target.known_as(), "'[host]:2222'");
        assert_eq!(Target::parse("host:22").unwrap().known_as(), "host");
        assert!(
            Target::names_host("dev")
                && !Target::names_host("dev:22")
                && !Target::names_host("me@dev")
        );
    }
}
