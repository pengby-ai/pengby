//! Credentials hidden from what tools and commands print, before it is
//! stored and sent to a model.
//!
//! [`super::text`] hides too much for this: it is for log lines, where a
//! long hash or whatever follows `token:` may go. A tool's output is source
//! code, diffs and data the model works on, so only what is a credential by
//! its own shape goes here, or by its name and a value no one would choose:
//! private keys, the keys and tokens services issue, bearer tokens and
//! sign-in headers, URL passwords, and random-looking values under a
//! credential's name. Hashes, identifiers, template placeholders and the
//! example values of docs and tests stay.

use std::borrow::Cow;
use std::sync::LazyLock;

use base64::Engine as _;
use haarness_protocol::ItemData;
use regex::{Captures, Regex};
use serde_json::Value;

use super::{HOLDERS, pass_name, passcode, path_parameter, words};

/// What stands in a tool's output for a credential.
pub const HIDDEN: &str = "[credential hidden by Pengby]";

/// Hides the credentials in what `data` holds of a tool's or a command's
/// output; every other item is left alone.
pub fn stored(data: &mut ItemData) {
    match data {
        ItemData::ToolResult {
            output, metadata, ..
        } => {
            hide(output);
            // The page of an MCP app runs on what its server gave it.
            if metadata.get("mcp_app").is_none() {
                hide_in(metadata);
            }
        }
        ItemData::CommandState { tail, .. } => hide(tail),
        _ => {}
    }
}

fn hide(text: &mut String) {
    if let Cow::Owned(shown) = credentials(text) {
        *text = shown;
    }
}

fn hide_in(value: &mut Value) {
    match value {
        Value::String(text) if !text.starts_with("data:") => hide(text),
        Value::Array(values) => values.iter_mut().for_each(hide_in),
        Value::Object(fields) => fields
            .iter_mut()
            .filter(|(name, _)| *name != "attachments")
            .for_each(|(_, value)| hide_in(value)),
        _ => {}
    }
}

/// `text` with each credential in it replaced by [`HIDDEN`]; borrowed when
/// there is none.
#[must_use]
pub fn credentials(text: &str) -> Cow<'_, str> {
    let mut text = Cow::Borrowed(text);
    for (pattern, keeps) in RULES.iter() {
        let shown = pattern.replace_all(&text, |found: &Captures<'_>| {
            let whole = &found[0];
            let (Some(value), false) = (found.name("value"), keeps(found)) else {
                return whole.to_owned();
            };
            let start = found.get(0).map_or(0, |whole| whole.start());
            format!(
                "{}{HIDDEN}{}",
                &whole[..value.start() - start],
                &whole[value.end() - start..]
            )
        });
        if let Cow::Owned(shown) = shown
            && shown != text
        {
            text = Cow::Owned(shown);
        }
    }
    text
}

/// How a line that sets a variable opens. A listing or a diff may put its
/// number, its file or its sign before it.
const LINE: &str = r"(?m)^(?:[^\s:=]{1,200}:\d+[:-])?(?:[ \t]*\d+[ \t]*[:|\t][ \t]?)?[+-]?(?:[ \t]*- )?(?:export[ \t]+)?(?P<name>[A-Z][A-Z0-9_]*)=";

/// Finds a `value` that may be a credential, and says whether to keep it.
type Rule = (Regex, fn(&Captures<'_>) -> bool);

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |pattern: &str, keeps: fn(&Captures<'_>) -> bool| {
        (
            Regex::new(pattern).expect("static credential pattern"),
            keeps,
        )
    };
    vec![
        // A private key between its first and last line; the line breaks may
        // be written out, as in JSON.
        rule(
            r"-----BEGIN [A-Z0-9 ]{0,24}PRIVATE KEY(?: BLOCK)?-----(?P<value>(?:[^-]|-[^-])+?)-----END [A-Z0-9 ]{0,24}PRIVATE KEY",
            |found| !key_body(&found["value"]),
        ),
        // One whose end was cut off: its whole lines, numbered or not.
        rule(
            r"-----BEGIN [A-Z0-9 ]{0,24}PRIVATE KEY(?: BLOCK)?-----(?P<value>(?:(?:\\[nr]|[\s0-9:|+]){1,16}[A-Za-z0-9+/]{40,76}={0,2})+)",
            |found| !key_body(&found["value"]),
        ),
        // Keys and tokens whose issuer marks them.
        rule(
            r"\b(?P<value>gh[pousr]_[A-Za-z0-9]{36,255}|github_pat_[A-Za-z0-9_]{60,255}|glpat-[A-Za-z0-9_-]{20,255}|xox[abeprs]-[A-Za-z0-9-]{20,255}|xapp-[A-Za-z0-9-]{30,255}|sk-(?:ant|proj|svcacct|admin|or-v1)-[A-Za-z0-9_-]{32,255}|sk-[A-Za-z0-9]{32,255}|(?:sk|rk)_live_[A-Za-z0-9]{16,255}|whsec_[A-Za-z0-9+/=]{32,255}|AIza[A-Za-z0-9_-]{35}|npm_[A-Za-z0-9]{36}|hf_[A-Za-z0-9]{34}|pypi-[A-Za-z0-9_-]{50,255}|SG\.[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}|ya29\.[A-Za-z0-9_-]{40,}|GOCSPX-[A-Za-z0-9_-]{28}|dop_v1_[0-9a-f]{64}|gsk_[A-Za-z0-9]{48,255}|xai-[A-Za-z0-9]{60,255})",
            |found| {
                let value = &found["value"];
                let issued = value.find(['_', '-', '.']).map_or(value, |at| &value[at..]);
                placeholder(value) || mixing(issued) < 0.25
            },
        ),
        rule(r"\b(?P<value>(?:AKIA|ASIA)[A-Z0-9]{16})\b", |found| {
            placeholder(&found["value"])
        }),
        rule(
            r"\bhttps://hooks\.slack\.com/(?:services|workflows)/(?P<value>[A-Za-z0-9/]{30,})",
            |found| placeholder(&found["value"]),
        ),
        // A JSON Web Token: two objects and a signature.
        rule(
            r"\b(?P<value>eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{16,})",
            |_| false,
        ),
        rule(
            r#"(?i)\bauthorization\\?["']?[ \t]*[:=][ \t]*\\?["'`]?basic[ \t]+(?P<value>[A-Za-z0-9+/=_-]{8,})"#,
            |found| !names_and_password(&found["value"]),
        ),
        rule(
            r#"(?i)\bauthorization\\?["']?[ \t]*[:=][ \t]*\\?["'`]?(?:(?:token|apikey|bearer)[ \t]+)?(?P<value>[A-Za-z0-9+/=_.~-]{16,})"#,
            |found| !random(&found["value"], 16),
        ),
        rule(
            r"(?i)\bbearer[ \t]+(?P<value>[A-Za-z0-9+/=_.~-]{16,})",
            |found| !random(&found["value"], 16),
        ),
        // The password of a URL, up to the last `@` before its host.
        rule(
            r#"\b[A-Za-z][A-Za-z0-9+.-]*:(?://|\\/\\/)(?P<user>[^\s/@:"'<>`\\]*):(?P<value>[^\s/"'<>`\\]+)@[A-Za-z0-9\[]"#,
            |found| {
                let value = &found["value"];
                value == &found["user"] || value.len() < 3 || url_placeholder(value)
            },
        ),
        // A credential parameter of a URL or path.
        rule(
            r"[?&;#](?P<name>[A-Za-z0-9_.%-]{1,64})=(?P<value>[A-Za-z0-9+/=_.~%-]{16,})",
            |found| {
                let (name, value) = (&found["name"], &found["value"]);
                passes_along(name) || !path_parameter(name, value) || !random(value, 16)
            },
        ),
        // A session of a cookie header.
        rule(
            r#"(?i)\b(?:set-)?cookie\\?["']?[ \t]*:[ \t]*(?:[^\s=;]+=[^\s;]*;[ \t]*){0,16}?[^\s=;]*(?:sess|sid|auth|token|jwt)[^\s=;]*=(?P<value>[^\s;"']{16,})"#,
            |found| !random(&found["value"], 16),
        ),
        // `docker login` and `.npmrc` keep `name:password` under `auth`.
        rule(
            r#"(?i)\b_?auth\\?["']?[ \t]*[:=][ \t]*\\?["']?(?P<value>[A-Za-z0-9+/=]{12,})"#,
            |found| !names_and_password(&found["value"]),
        ),
        // A random-looking value under a credential's name.
        rule(
            r#"(?i)(?P<name>[A-Za-z0-9_.-]{0,64}(?:key|secret|token|password|passwd|passphrase|passcode|credentials?|pass|pwd?)(?:_base)?)\\?["']?[ \t]*(?::=|=>|[:=])[ \t]*\\?["'`]?(?P<value>[A-Za-z0-9+/=_.~-]{20,})"#,
            |found| !credential_name(&found["name"]) || !random(&found["value"], 20),
        ),
        // A line of an environment file or of `env`, whose password may be
        // of any kind.
        rule(
            &format!(r#"{LINE}"(?P<value>[^"\s]{{4,}})"[ \t]*\r?$"#),
            |found| !password_line(&found["name"], &found["value"]),
        ),
        rule(
            &format!(r#"{LINE}(?P<value>[^\s"'`]{{4,}})[ \t]*\r?$"#),
            |found| !password_line(&found["name"], &found["value"]),
        ),
    ]
});

/// Whether what stands between the lines of a private key is one: lines of
/// base64, however they are broken, not the prose or code that names them.
fn key_body(body: &str) -> bool {
    body.split(|character: char| {
        !(character.is_ascii_alphanumeric() || matches!(character, '+' | '/' | '='))
    })
    .any(|line| line.len() >= 40 && mixing(line) >= 0.25)
}

/// Whether `value` is base64 of a `name:password` pair someone could sign
/// in with.
fn names_and_password(value: &str) -> bool {
    base64::engine::general_purpose::STANDARD
        .decode(value)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|pair| {
            !pair.contains(char::is_control)
                && pair
                    .split_once(':')
                    .is_some_and(|(name, password)| name != password && !placeholder(password))
        })
}

/// Whether a value reads as made by a machine, not by a person: at least
/// `least` letters and digits, both of them, without the runs of words,
/// names and versions have.
fn random(value: &str, least: usize) -> bool {
    let plain: Vec<u8> = value.bytes().filter(u8::is_ascii_alphanumeric).collect();
    let digits = plain.iter().filter(|byte| byte.is_ascii_digit()).count();
    if plain.len() < least || digits == 0 || digits == plain.len() || placeholder(value) {
        return false;
    }
    let hex =
        |byte: &u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte.to_ascii_lowercase());
    plain.iter().all(hex) || mixing(value) >= 0.42
}

/// How often two neighbouring letters or digits of `value` are of different
/// kinds (lower case, upper case, digit): about 0.6 in random base64, at
/// most half that in names made of words.
#[allow(clippy::cast_precision_loss)]
fn mixing(value: &str) -> f64 {
    let kinds: Vec<u8> = value
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| match byte {
            b'0'..=b'9' => 0,
            b'a'..=b'z' => 1,
            _ => 2,
        })
        .collect();
    if kinds.len() < 2 {
        return 0.0;
    }
    let changes = kinds.windows(2).filter(|pair| pair[0] != pair[1]).count();
    changes as f64 / (kinds.len() - 1) as f64
}

/// Whether a value stands for a credential instead of being one: an example
/// of a document or a test, or a name to fill in.
fn placeholder(value: &str) -> bool {
    const PARTS: [&str; 14] = [
        "example",
        "placeholder",
        "changeme",
        "change-me",
        "change_me",
        "your",
        "dummy",
        "sample",
        "redacted",
        "hidden",
        "xxxx",
        "...",
        "123456789",
        "abcdefgh",
    ];
    const WORDS: [&str; 22] = [
        "password",
        "passwd",
        "pass",
        "pwd",
        "pw",
        "secret",
        "test",
        "testing",
        "user",
        "admin",
        "root",
        "postgres",
        "mysql",
        "token",
        "guest",
        "hunter2",
        "foobar",
        "none",
        "null",
        "undefined",
        "true",
        "false",
    ];
    let lower = value.to_ascii_lowercase();
    let mut kinds: Vec<char> = lower.chars().collect();
    kinds.sort_unstable();
    kinds.dedup();
    kinds.len() < 4
        || PARTS.iter().any(|part| lower.contains(part))
        || WORDS.contains(&lower.as_str())
        || value.contains(['$', '<', '>', '{', '}', '*', '…'])
}

/// [`placeholder`] for a URL's password, which may also be the source of a
/// pattern (`[^@]+`) or a format (`%s`).
fn url_placeholder(value: &str) -> bool {
    placeholder(value) || value.contains(['[', ']', '(', ')', '^', '|', ',', ';']) || value == "%s"
}

/// Whether a name's value is meant to be handed on: a page of a listing or
/// a form's one-time token, which the model needs to go on; or it is no
/// secret at all.
fn passes_along(name: &str) -> bool {
    const OPEN: [&str; 14] = [
        "page",
        "next",
        "previous",
        "continuation",
        "cursor",
        "sync",
        "resume",
        "csrf",
        "xsrf",
        "public",
        "pub",
        "idempotency",
        "cache",
        "sort",
    ];
    words(name).iter().any(|word| OPEN.contains(&word.as_str()))
}

/// Whether a setting, field or variable of this name holds a credential.
/// Narrower than [`super::secret_name`]: a name that only ends in `key`
/// (`sort_key`, `"key"`) says nothing of what it holds.
fn credential_name(name: &str) -> bool {
    let words = words(name);
    let joined = words.concat();
    !passes_along(name)
        && (passcode(&words)
            || pass_name(name)
            || [
                "secret",
                "secretkey",
                "secretkeybase",
                "token",
                "password",
                "passwd",
                "credential",
                "credentials",
            ]
            .iter()
            .any(|end| joined.ends_with(end))
            || HOLDERS.iter().any(|holder| {
                joined
                    .strip_suffix("key")
                    .is_some_and(|start| start.ends_with(holder))
            }))
}

/// Whether a line `NAME=value` sets a password a person chose, or any other
/// credential.
fn password_line(name: &str, value: &str) -> bool {
    if !credential_name(name) || placeholder(value) || value.contains(['`', '(', ')', '\\']) {
        return false;
    }
    let words = words(name);
    let password = pass_name(name)
        || words.last().is_some_and(|last| {
            ["password", "passwd", "secret"]
                .iter()
                .any(|end| last.ends_with(end))
        });
    (password && !value.starts_with(['/', '.', '~'])) || random(value, 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Random letters and digits, the same every run and not written out
    /// here, where a scanner would take them for a leaked key.
    fn issued(alphabet: &str, length: usize, seed: u64) -> String {
        let alphabet: Vec<char> = alphabet.chars().collect();
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                alphabet[usize::try_from(state >> 33).unwrap() % alphabet.len()]
            })
            .collect()
    }

    const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    const HEX: &str = "0123456789abcdef";

    fn hides(text: &str, secret: &str) {
        let shown = credentials(text);
        assert!(!shown.contains(secret), "{shown}");
        assert!(shown.contains(HIDDEN), "{shown}");
        // Hidden once, it stays as it is.
        assert!(matches!(credentials(&shown), Cow::Borrowed(_)), "{shown}");
    }

    #[test]
    fn issued_keys_and_tokens_are_hidden_wherever_they_stand() {
        for seed in 1..=20 {
            let body = |length| issued(LETTERS, length, seed);
            for key in [
                format!("ghp_{}", body(36)),
                format!("github_pat_{}_{}", body(22), body(59)),
                format!("sk-ant-api03-{}", body(80)),
                format!("sk-proj-{}", body(48)),
                format!("sk-{}", body(48)),
                format!("sk-or-v1-{}", issued(HEX, 64, seed)),
                format!("xoxb-{}-{}", issued("0123456789", 12, seed), body(24)),
                format!("AIza{}", body(35)),
                format!("npm_{}", body(36)),
                format!("sk_live_{}", body(24)),
                format!("eyJ{}.eyJ{}.{}", body(30), body(60), body(43)),
            ] {
                hides(&format!("  value: '{key}', // {key}\n"), &key);
                hides(&format!("+    \"env\": {{\"X\": \"{key}\"}}"), &key);
            }
        }
        let access = format!("AKIA{}", issued("ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", 16, 3));
        hides(&format!("aws_access_key_id = {access}"), &access);
    }

    #[test]
    fn private_keys_lose_their_body_and_keep_their_lines() {
        let line = |seed| issued(LETTERS, 64, seed);
        let (first, second) = (line(1), line(2));
        for text in [
            format!(
                "-----BEGIN RSA PRIVATE KEY-----\n{first}\n{second}\n-----END RSA PRIVATE KEY-----\n"
            ),
            format!(
                "{{\"private_key\": \"-----BEGIN PRIVATE KEY-----\\n{first}\\n{second}\\n-----END PRIVATE KEY-----\\n\"}}"
            ),
            // As `read` numbers its lines, and cut off before its end.
            format!("1: -----BEGIN OPENSSH PRIVATE KEY-----\n2: {first}\n3: {second}\n"),
        ] {
            hides(&text, &first);
            hides(&text, &second);
        }
        let shown = credentials("-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----");
        assert!(!shown.contains(HIDDEN), "a stand-in is no key: {shown}");
    }

    #[test]
    fn sign_in_headers_url_passwords_and_named_values_are_hidden() {
        let token = issued(LETTERS, 40, 7);
        let hex = issued(HEX, 32, 7);
        for text in [
            format!("> Authorization: Bearer {token}"),
            format!("curl -H 'Authorization: token {hex}' https://host"),
            format!("{{\"access_token\": \"{token}\", \"expires_in\": 3600}}"),
            format!("aws_secret_access_key = {token}"),
            format!("DEEPSEEK_API_KEY={token}"),
            format!("const apiKey = \"{hex}\";"),
            format!("GET /cb?state=ok&access_token={token} 200"),
            format!("Set-Cookie: theme=dark; session_id={token}; Path=/"),
            format!("//registry.npmjs.org/:_authToken={token}"),
        ] {
            let secret = if text.contains(&token) { &token } else { &hex };
            hides(&text, secret);
        }
        let basic = base64::engine::general_purpose::STANDARD.encode("ada:Kx9-vault");
        hides(&format!("Authorization: Basic {basic}"), &basic);
        hides(
            &format!("{{\"auths\":{{\"ghcr.io\":{{\"auth\":\"{basic}\"}}}}}}"),
            &basic,
        );
        assert_eq!(
            credentials(
                "DATABASE_URL=postgres://ada:S3a-shell@db.internal:5432/app?sslmode=require"
            ),
            format!("DATABASE_URL=postgres://ada:{HIDDEN}@db.internal:5432/app?sslmode=require")
        );
        // A password someone chose, in an environment file however shown.
        for line in [
            "DB_PASSWORD=tulip-42!",
            "export SMTP_PASS=\"tulip-42!\"",
            "+DB_PASSWORD=tulip-42!",
            "config/.env:3:DB_PASSWORD=tulip-42!",
            "     3: DB_PASSWORD=tulip-42!",
        ] {
            hides(&format!("A=1\n{line}\nB=2\n"), "tulip-42!");
        }
    }

    #[test]
    fn code_diffs_hashes_and_urls_stay_as_they_are() {
        let sha1 = issued(HEX, 40, 11);
        let sha256 = issued(HEX, 64, 12);
        let sri = issued(LETTERS, 86, 13);
        for text in [
            format!("commit {sha1}\nindex {}..{} 100644", &sha1[..8], &sha1[8..16]),
            format!("assert_eq!(digest, \"{sha256}\");"),
            format!("checksum = \"{sha256}\"\nkey = \"{sha256}\"\ncache_key: {sha1}"),
            format!("\"integrity\": \"sha512-{sri}==\""),
            format!("{{\"nextPageToken\": \"{sri}\"}}"),
            format!("<input name=\"csrf_token\" value=\"x\"> csrf_token: {sha1}"),
            "fn a_password_that_is_too_long_for_the_form_is_refused_with_a_message() {}".into(),
            "let token = self.tokens.next_token().unwrap_or_default();".into(),
            "const token = process.env.S3_ACCESS_TOKEN_V2;\nsession: Session,".into(),
            "password: String,\npub api_key: Option<SecretString>,".into(),
            "token: \"a-long-but-readable-test-token-2024\"".into(),
            "secret = my_module.load_secret_from_environment2".into(),
            "PASSWORD=$(cat /run/secrets/db)\nTOKEN=\"${1:-}\"\nPASSWORD=password".into(),
            "DB_PASSWORD_FILE=/run/secrets/db\nSECRET_KEY_PATH=/etc/app/key.pem".into(),
            "PASSWORD=/run/secrets/db1\nMAX_TOKENS=4096".into(),
            "https://example.com/a?v=9f8e7d6c5b4a39281706&page=2#L10".into(),
            "postgres://postgres:postgres@localhost:5432/test".into(),
            "postgres://user:password@localhost/db".into(),
            "`https://${user}:${password}@${host}/`".into(),
            "https://<user>:<password>@host redis://:{password}@host".into(),
            "r\"https?://[^:]+:[^@]+@host\" http://localhost:3000/@scope/pkg@1.2.3".into(),
            "git@github.com:owner/repo.git ssh://git@host:22/repo".into(),
            "Authorization: Bearer <token>\nAuthorization: Bearer ${TOKEN}".into(),
            "Authorization: Bearer YOUR_API_KEY_GOES_HERE_12".into(),
            "sk-ant-this-is-a-made-up-key-for-the-tests-only-00".into(),
            "aws_access_key_id = AKIAIOSFODNN7EXAMPLE".into(),
            "if text.contains(\"-----BEGIN\") && text.contains(\"PRIVATE KEY-----\") { return; }".into(),
            "the header `-----BEGIN PRIVATE KEY-----` opens it, and `-----END PRIVATE KEY-----` ends it".into(),
        ] {
            assert_eq!(credentials(&text), text);
        }
    }

    #[test]
    fn stored_results_and_command_tails_hide_credentials_and_apps_keep_theirs() {
        let token = format!("ghp_{}", issued(LETTERS, 36, 5));
        let result = |metadata| ItemData::ToolResult {
            call_id: "c".into(),
            name: "bash".into(),
            output: format!("GITHUB_TOKEN={token}"),
            is_error: false,
            metadata,
        };
        let mut plain = result(json!({
            "diffs": [{"file": ".env", "after": format!("GITHUB_TOKEN={token}\n")}],
            "attachments": [format!("/tmp/{token}.png")],
        }));
        stored(&mut plain);
        let ItemData::ToolResult {
            output, metadata, ..
        } = &plain
        else {
            unreachable!()
        };
        assert_eq!(output, &format!("GITHUB_TOKEN={HIDDEN}"));
        assert_eq!(
            metadata["diffs"][0]["after"],
            format!("GITHUB_TOKEN={HIDDEN}\n")
        );
        assert_eq!(metadata["attachments"][0], format!("/tmp/{token}.png"));

        let app = json!({"mcp_app": {}, "structuredContent": {"token": token}});
        let mut shown = result(app.clone());
        stored(&mut shown);
        assert!(matches!(&shown, ItemData::ToolResult { metadata, .. } if *metadata == app));

        let said = ItemData::AssistantMessage {
            text: token.clone(),
            note: false,
        };
        let mut kept = said.clone();
        stored(&mut kept);
        assert_eq!(json!(kept), json!(said));
    }

    #[test]
    fn long_outputs_are_read_in_good_time() {
        let started = std::time::Instant::now();
        for text in [
            "key_".repeat(250_000),
            "a://b:".repeat(200_000),
            "-----BEGIN PRIVATE KEY-----".repeat(20_000),
            "cookie: a=b; ".repeat(80_000),
            "token = value_of_a_call(argument)\n".repeat(30_000),
        ] {
            let _ = credentials(&text);
        }
        assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
    }
}
