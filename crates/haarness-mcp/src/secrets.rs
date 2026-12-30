//! What an MCP server was given to sign in with, so no error repeats it.
//!
//! A server, a proxy in front of it or a library may quote the request it
//! refuses, credentials included, and Pengby shows such errors to people, to
//! the model and in logs. Patterns find a token that looks like one; a token
//! with no known shape (`X-Acme: 7f-blue-42`) is found only by knowing it.
//! Each server's [`Secrets`] are the values it was started with, held in
//! memory for as long as the server is and never written anywhere: the type
//! has no `Serialize`, and its `Debug` says only how many there are.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt::{self, Write as _},
    sync::Arc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use haarness_core::{
    CoreError,
    redact::{self, REDACTED},
};
use haarness_protocol::McpConfigureRequest;
use parking_lot::RwLock;

/// The shortest value that is hidden. Anything shorter is in too many words
/// and numbers to say which it was.
const SHORTEST: usize = 4;
/// A value shorter than this is hidden only where it stands on its own, not
/// inside a longer word.
const STANDS_ALONE_BELOW: usize = 8;
/// The shortest setting taken for a secret when its name does not say it is
/// one.
const SHORTEST_UNNAMED: usize = 6;

/// Headers whose values are no secret, whatever they hold.
const PLAIN_HEADERS: [&str; 14] = [
    "accept",
    "accept-charset",
    "accept-encoding",
    "accept-language",
    "cache-control",
    "connection",
    "content-encoding",
    "content-type",
    "host",
    "mcp-protocol-version",
    "origin",
    "pragma",
    "referer",
    "user-agent",
];

/// Variables that name a place, a language or a mode, never a secret.
const PLAIN_VARIABLES: [&str; 18] = [
    "DEBUG",
    "HOME",
    "LANG",
    "LC_ALL",
    "LOGNAME",
    "LOG_LEVEL",
    "NODE_ENV",
    "NODE_OPTIONS",
    "NODE_PATH",
    "PATH",
    "PYTHONPATH",
    "RUST_LOG",
    "SHELL",
    "TERM",
    "TMPDIR",
    "TZ",
    "USER",
    "VIRTUAL_ENV",
];

/// The secret values one server knows, shared by its entry, its connection
/// and its sign-in store, longest first.
#[derive(Clone, Default)]
pub(super) struct Secrets(Arc<RwLock<Vec<String>>>);

impl fmt::Debug for Secrets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Secrets({})", self.0.read().len())
    }
}

impl Secrets {
    /// The secrets `config` holds as written, before any reference in it is
    /// read: its URL's credentials and its arguments'.
    pub fn of(config: &McpConfigureRequest) -> Self {
        let secrets = Self::default();
        secrets.learn_settings(config);
        secrets
    }

    /// Learn what `config` holds as it is written (see [`Self::of`]).
    pub fn learn_settings(&self, config: &McpConfigureRequest) {
        if let Some(url) = &config.url {
            self.learn_url(url);
        }
        // An argument the settings views hide is hidden here too.
        for (written, shown) in config.args.iter().zip(redact::args(&config.args)) {
            if let Some((before, after)) = shown.split_once(REDACTED)
                && let Some(hidden) = written
                    .strip_prefix(before)
                    .and_then(|rest| rest.strip_suffix(after))
            {
                self.learn(hidden);
            }
            self.learn_url(written);
        }
        self.learn_headers(&written_values(&config.headers));
        self.learn_env(&config.env, &written_values(&config.env));
    }

    /// Learn `value`, known to be a secret, in every form an error may
    /// quote it: as it is, without the scheme before it (`Bearer …`),
    /// URL-encoded, URL-decoded and escaped for JSON.
    pub fn learn(&self, value: &str) {
        let mut forms = Vec::new();
        for form in plain_forms(value) {
            forms.extend(encoded_forms(&form));
            forms.push(form);
        }
        let mut known = self.0.write();
        for form in forms {
            if form.chars().count() >= SHORTEST
                && !REDACTED.contains(&form)
                && !known.contains(&form)
            {
                known.push(form);
            }
        }
        known.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    }

    /// Learn the values of `headers`, as they are sent. Every header set for
    /// a server is taken for a credential but those that never are one.
    pub fn learn_headers(&self, headers: &BTreeMap<String, String>) {
        for (name, value) in headers {
            if PLAIN_HEADERS
                .iter()
                .any(|plain| plain.eq_ignore_ascii_case(name))
            {
                continue;
            }
            if redact::secret_name(name) || value.trim().chars().count() >= SHORTEST_UNNAMED {
                self.learn(value);
            }
        }
    }

    /// Learn the variables set for a server: `written` as its settings hold
    /// them and `values` as the server gets them.
    pub fn learn_env(&self, written: &BTreeMap<String, String>, values: &BTreeMap<String, String>) {
        for (name, value) in values {
            let kept_secret = written
                .get(name)
                .is_some_and(|written| written.contains("${keychain:"));
            self.learn_url(value);
            let plain = PLAIN_VARIABLES
                .iter()
                .any(|plain| plain.eq_ignore_ascii_case(name))
                || plain_value(value);
            if redact::secret_name(name) || kept_secret || !plain {
                self.learn(value);
            }
        }
    }

    /// Learn the variables a local server inherits from Pengby whose names
    /// say they hold a secret.
    pub fn learn_inherited(&self) {
        for (name, value) in std::env::vars_os() {
            if let (Some(name), Some(value)) = (name.to_str(), value.to_str())
                && redact::secret_name(name)
                && !plain_value(value)
            {
                self.learn(value);
            }
        }
    }

    /// Learn the user name, password and credential parameters of `text`,
    /// when it is a URL.
    pub fn learn_url(&self, text: &str) {
        let Ok(url) = reqwest::Url::parse(text.trim()) else {
            return;
        };
        if !url.has_host() {
            return;
        }
        if let Some(password) = url.password() {
            self.learn(password);
        } else if !url.username().is_empty() {
            // `https://TOKEN@host`: the user name is the credential.
            self.learn(url.username());
        }
        let fragment = url.fragment().unwrap_or_default().as_bytes().to_vec();
        let parameters = url
            .query_pairs()
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .chain(
                std::str::from_utf8(&fragment)
                    .unwrap_or_default()
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .map(|(name, value)| (name.to_owned(), value.to_owned())),
            );
        for (name, value) in parameters {
            if redact::secret_name(&name) || name.eq_ignore_ascii_case("code") {
                self.learn(&value);
            }
        }
    }

    /// Learn the tokens of a stored sign-in, or of an answer that holds one.
    pub fn learn_sign_in(&self, sign_in: &serde_json::Value) {
        const TOKENS: [&str; 5] = [
            "access_token",
            "refresh_token",
            "id_token",
            "client_secret",
            "registration_access_token",
        ];
        match sign_in {
            serde_json::Value::Object(fields) => {
                for (name, value) in fields {
                    match value.as_str() {
                        Some(token) if TOKENS.contains(&name.as_str()) => self.learn(token),
                        Some(_) => {}
                        None => self.learn_sign_in(value),
                    }
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    self.learn_sign_in(value);
                }
            }
            _ => {}
        }
    }

    /// `text` with each secret this server knows hidden, then whatever else
    /// looks like a credential. The known ones go first: a pattern may hide
    /// part of a token, and what is left would no longer be the token.
    pub fn scrub(&self, text: &str) -> String {
        let known = self.hide(text);
        // One mark for what is hidden, whichever step hid it.
        redact::text(&redact::urls_in(&known)).replace("[redacted]", REDACTED)
    }

    fn hide<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut shown = Cow::Borrowed(text);
        for secret in self.0.read().iter() {
            if shown.contains(secret.as_str()) {
                shown = Cow::Owned(without(&shown, secret));
            }
        }
        shown
    }

    /// `error` as clients, the model and logs may see it (see
    /// [`Self::scrub`]).
    pub fn error(&self, error: CoreError) -> CoreError {
        match error {
            CoreError::Tool(text) => CoreError::Tool(self.scrub(&text)),
            CoreError::Invalid(text) => CoreError::Invalid(self.scrub(&text)),
            CoreError::Conflict(text) => CoreError::Conflict(self.scrub(&text)),
            CoreError::NotFound(text) => CoreError::NotFound(self.scrub(&text)),
            CoreError::PermissionDenied(text) => CoreError::PermissionDenied(self.scrub(&text)),
            other => other,
        }
    }
}

/// `values` that hold no reference: a `${NAME}` is a name, not a secret.
fn written_values(values: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    values
        .iter()
        .filter(|(_, value)| !value.contains("${"))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Whether a variable's value is too short, a number, a switch or the path
/// of something there, and so no secret unless its name says it is.
fn plain_value(value: &str) -> bool {
    let value = value.trim();
    value.chars().count() < STANDS_ALONE_BELOW
        || value.parse::<f64>().is_ok()
        || (value.starts_with(['/', '~', '.', '\\']) || value.get(1..3) == Some(":\\"))
            && std::path::Path::new(value).exists()
        || reqwest::Url::parse(value).is_ok_and(|url| url.has_host())
}

/// `value` as given, without blanks around it, and without the scheme
/// before a credential (`Bearer …`, `Token …`); for `Basic …`, the user name
/// and password it encodes too.
fn plain_forms(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    let mut forms = vec![value.to_owned(), trimmed.to_owned()];
    if let Some((scheme, rest)) = trimmed.split_once(char::is_whitespace)
        && !scheme.is_empty()
        && scheme
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
    {
        let credential = rest.trim();
        forms.push(credential.to_owned());
        if scheme.eq_ignore_ascii_case("basic")
            && let Ok(decoded) = STANDARD.decode(credential)
            && let Ok(pair) = String::from_utf8(decoded)
        {
            if let Some((_, password)) = pair.split_once(':') {
                forms.push(password.to_owned());
            }
            forms.push(pair);
        }
    }
    forms.sort();
    forms.dedup();
    forms
}

/// The other ways `value` is written: in a URL, in a form, out of one, and
/// inside a JSON string.
fn encoded_forms(value: &str) -> Vec<String> {
    let mut upper = String::new();
    let mut lower = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            upper.push(char::from(byte));
            lower.push(char::from(byte));
        } else {
            // Writing to a string cannot fail.
            let _ = write!(upper, "%{byte:02X}");
            let _ = write!(lower, "%{byte:02x}");
        }
    }
    let mut forms = vec![upper.replace("%20", "+"), upper, lower];
    // Only the credential's own user-name characters escaped, as URLs keep
    // them (`p@ss` as `p%40ss`), read back.
    if value.contains('%') {
        forms.push(percent_decoded(value));
    }
    if value.contains('+') {
        forms.push(percent_decoded(&value.replace('+', " ")));
    }
    if let Ok(quoted) = serde_json::to_string(value) {
        forms.push(quoted[1..quoted.len() - 1].to_owned());
    }
    forms
}

fn percent_decoded(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| value.get(index + 1..index + 3))
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        if let Some(byte) = escaped {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// `text` without `secret`; a short one only where no letter or digit
/// touches it.
fn without(text: &str, secret: &str) -> String {
    if secret.chars().count() >= STANDS_ALONE_BELOW {
        return text.replace(secret, REDACTED);
    }
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    let mut before = None;
    while let Some(at) = rest.find(secret) {
        let end = at + secret.len();
        let previous = rest[..at].chars().next_back().or(before);
        let next = rest[end..].chars().next();
        shown.push_str(&rest[..at]);
        if previous.is_some_and(char::is_alphanumeric) || next.is_some_and(char::is_alphanumeric) {
            shown.push_str(secret);
        } else {
            shown.push_str(REDACTED);
        }
        before = secret.chars().next_back();
        rest = &rest[end..];
    }
    shown.push_str(rest);
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn a_header_s_value_is_hidden_in_every_form_an_error_quotes() {
        let secrets = Secrets::default();
        secrets.learn_headers(&headers(&[
            ("X-Acme", "blue/fox 42+lamp"),
            ("Authorization", "Bearer plain-words-here"),
            ("Accept", "application/json"),
        ]));
        for quoted in [
            "refused blue/fox 42+lamp",
            "refused blue%2Ffox%2042%2Blamp",
            "refused blue%2ffox%2042%2blamp",
            "refused blue%2Ffox+42%2Blamp",
            "refused Bearer plain-words-here",
            "refused [plain-words-here]",
        ] {
            let shown = secrets.scrub(quoted);
            assert!(!shown.contains("fox"), "{shown}");
            assert!(!shown.contains("words"), "{shown}");
            assert!(shown.starts_with("refused "), "{shown}");
        }
        assert_eq!(
            secrets.scrub("wants application/json"),
            "wants application/json"
        );
    }

    #[test]
    fn a_credential_kept_encoded_is_hidden_decoded_too() {
        let secrets = Secrets::default();
        secrets.learn_url("https://svc:p%40ss%2Fphrase@mcp.example/v1?api_key=lamp%20post&page=2");
        let shown = secrets.scrub("bad login p@ss/phrase or p%40ss%2Fphrase, key lamp post");
        assert!(!shown.contains("phrase"), "{shown}");
        assert!(!shown.contains("lamp"), "{shown}");
        let basic = Secrets::default();
        basic.learn(&format!("Basic {}", STANDARD.encode("svc:open-sesame")));
        assert_eq!(
            basic.scrub("no such user with open-sesame"),
            "no such user with <redacted>"
        );
    }

    #[test]
    fn a_short_secret_is_hidden_only_where_it_stands_alone() {
        let secrets = Secrets::default();
        secrets.learn_headers(&headers(&[("X-Api-Key", "port")]));
        assert_eq!(
            secrets.scrub("the report quoted port, on export"),
            "the report quoted <redacted>, on export"
        );
        // Too short to tell from anything else.
        secrets.learn("ab");
        assert_eq!(secrets.scrub("ab initio"), "ab initio");
    }

    #[test]
    fn variables_set_for_a_server_are_secret_unless_they_plainly_are_not() {
        let written = headers(&[
            ("ACME_WORKSPACE", "violet-harbor"),
            ("ACME_TOKEN", "kite"),
            ("PORT", "31234567"),
            ("NODE_ENV", "production"),
            ("ENDPOINT", "https://svc:harbor-light@db.example/one"),
            ("STORED", "${keychain:acme}"),
        ]);
        let mut values = written.clone();
        values.insert("STORED".into(), "seven".into());
        let secrets = Secrets::default();
        secrets.learn_env(&written, &values);
        assert_eq!(
            secrets.scrub("violet-harbor kite harbor-light seven"),
            "<redacted> <redacted> <redacted> <redacted>"
        );
        let plain = "production on 31234567 at db.example";
        assert_eq!(secrets.scrub(plain), plain);
    }

    #[test]
    fn arguments_and_sign_ins_are_learned_and_never_shown_by_debug() {
        let config: McpConfigureRequest = serde_json::from_value(serde_json::json!({
            "transport": "stdio",
            "command": "acme",
            "args": ["--token", "violet-one", "--api-key=violet-two", "--port", "8080"],
        }))
        .unwrap();
        let secrets = Secrets::of(&config);
        secrets.learn_sign_in(&serde_json::json!({
            "client_id": "public-client",
            "token_response": {"access_token": "violet-three", "refresh_token": "violet-four"},
        }));
        let shown =
            secrets.scrub("violet-one violet-two violet-three violet-four 8080 public-client");
        assert_eq!(
            shown,
            "<redacted> <redacted> <redacted> <redacted> 8080 public-client"
        );
        assert!(!format!("{secrets:?}").contains("violet"));
    }
}
