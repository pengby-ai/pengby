//! What an MCP server asks the person for while one of its tools runs: a
//! short form, or a page to open in the browser.
//!
//! The server sends a JSON Schema. It is read once, here, into the fields a
//! client draws, so every client shows the same form, and the answer is
//! checked against the same fields wherever it is typed and again before it
//! goes to the server.
use crate::{ThreadId, TurnId, without_escapes};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fmt};
use utoipa::ToSchema;

/// Server capability for `GET /v1/elicitations`, `POST /v1/elicitations/{id}`
/// and the `elicitation.requested` and `elicitation.resolved` events. A client
/// that does not see it has no such requests to show.
pub const MCP_ELICITATION_CAPABILITY: &str = "mcp.elicitation.v1";

/// The most fields one form may have.
pub const MAX_ELICITATION_FIELDS: usize = 64;
/// The most choices one field may offer.
const MAX_OPTIONS: usize = 500;
/// The most characters of a server's own text a client is given to show.
const MAX_MESSAGE: usize = 4_000;
const MAX_LABEL: usize = 400;
/// The longest address a server may ask the person to open.
const MAX_URL: usize = 8_192;

/// Something an MCP server waits for the person to answer. It is process-local
/// and goes away once answered, or once the call that raised it ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingElicitationInfo {
    pub id: String,
    /// The MCP server that asks, by its configured name.
    pub server_name: String,
    /// The tool that was running when it asked, by the server's own name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// What the server says it needs. Plain text, written by the server.
    pub message: String,
    pub request: ElicitationKind,
    pub thread_id: ThreadId,
    #[serde(default)]
    pub root_thread_id: Option<ThreadId>,
    #[serde(default)]
    pub turn_id: Option<TurnId>,
    /// The tool call that waits, by the id of its `tool_call` item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// How an MCP server wants its answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ElicitationKind {
    /// Values to fill in, in the order to show them. With no fields the server
    /// only wants a yes.
    Form { fields: Vec<ElicitationField> },
    /// A page the person finishes something on. What they do there stays
    /// between them and the page.
    #[serde(rename_all = "camelCase")]
    Url {
        /// `https`, or `http` on this computer (`127.0.0.1`, `localhost`).
        url: String,
        /// Where `url` leads: its scheme, host and port, in ASCII, to show
        /// before anything is opened.
        origin: String,
        /// The server's own id for this visit.
        elicitation_id: String,
    },
}

/// One value of a form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationField {
    /// The key the answer's `content` holds the value under.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
    /// The value is a password or a key: hide it while it is typed.
    #[serde(default)]
    pub secret: bool,
    pub input: ElicitationInput,
}

/// What a field takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ElicitationInput {
    /// A line of text.
    #[serde(rename_all = "camelCase")]
    Text {
        /// `email`, `uri`, `date` or `date-time` when the text must be one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_length: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    /// A number, a whole one when `integer`.
    Number {
        #[serde(default)]
        integer: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minimum: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        maximum: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<f64>,
    },
    /// Yes or no.
    Toggle {
        #[serde(default)]
        default: bool,
    },
    /// One of `options`.
    Choice {
        options: Vec<ElicitationOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    /// Any of `options`, or lines of the person's own when there are none.
    #[serde(rename_all = "camelCase")]
    Choices {
        #[serde(default)]
        options: Vec<ElicitationOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u64>,
        #[serde(default)]
        default: Vec<String>,
    },
}

/// A choice: what to show, and the value it stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationOption {
    pub value: String,
    pub label: String,
}

/// The person's answer to an MCP server.
#[derive(Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ElicitationReply {
    /// Go ahead: with the form's values by field name, or with none for a page
    /// the person has dealt with.
    Accept {
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        content: BTreeMap<String, Value>,
    },
    /// The person will not give this; the tool may go on without it.
    Decline,
    /// The person put the request away without choosing.
    Cancel,
}

/// Which answer an elicitation got: all other clients are told of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ElicitationAction {
    Accept,
    Decline,
    Cancel,
}

/// The payload of `elicitation.resolved`. It never holds what was filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationResolvedEvent {
    pub id: String,
    pub thread_id: ThreadId,
    pub action: ElicitationAction,
}

impl ElicitationReply {
    #[must_use]
    pub const fn action(&self) -> ElicitationAction {
        match self {
            Self::Accept { .. } => ElicitationAction::Accept,
            Self::Decline => ElicitationAction::Decline,
            Self::Cancel => ElicitationAction::Cancel,
        }
    }
}

/// Without the values, so no log line can hold them.
impl fmt::Debug for ElicitationReply {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Accept { content } => write!(formatter, "Accept({} values)", content.len()),
            Self::Decline => formatter.write_str("Decline"),
            Self::Cancel => formatter.write_str("Cancel"),
        }
    }
}

/// Why a field's value cannot be sent. It never quotes the value.
#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationProblem {
    Missing,
    /// Not the kind of value the field takes.
    WrongKind,
    NotANumber,
    NotWhole,
    Below(f64),
    Above(f64),
    TooShort(u64),
    TooLong(u64),
    TooFew(u64),
    TooMany(u64),
    NotAChoice,
    /// Not the `email`, `uri`, `date` or `date-time` it must be.
    NotA(String),
    /// The form has no such field.
    Unknown,
}

impl fmt::Display for ElicitationProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => formatter.write_str("is required"),
            Self::WrongKind => formatter.write_str("is not the kind of value this field takes"),
            Self::NotANumber => formatter.write_str("must be a number"),
            Self::NotWhole => formatter.write_str("must be a whole number"),
            Self::Below(least) => write!(formatter, "must be at least {least}"),
            Self::Above(most) => write!(formatter, "must be at most {most}"),
            Self::TooShort(least) => write!(formatter, "needs at least {least} characters"),
            Self::TooLong(most) => write!(formatter, "takes at most {most} characters"),
            Self::TooFew(least) => write!(formatter, "needs at least {least} picked"),
            Self::TooMany(most) => write!(formatter, "takes at most {most} picked"),
            Self::NotAChoice => formatter.write_str("is not one of the choices"),
            Self::NotA(format) => write!(formatter, "is not a valid {format}"),
            Self::Unknown => formatter.write_str("is not a field of this form"),
        }
    }
}

impl ElicitationField {
    /// What to call the field.
    #[must_use]
    pub fn label(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }

    /// `value` as the server gets it, or what is wrong with it. A blank text
    /// counts as no value, as `None` does; an optional field without one is
    /// left out of the answer.
    ///
    /// # Errors
    /// The first [`ElicitationProblem`] the value has.
    pub fn checked(&self, value: Option<&Value>) -> Result<Option<Value>, ElicitationProblem> {
        let blank = match value {
            None | Some(Value::Null) => true,
            Some(Value::String(text)) => text.is_empty(),
            Some(_) => false,
        };
        let Some(value) = value.filter(|_| !blank) else {
            return if self.required {
                Err(ElicitationProblem::Missing)
            } else {
                Ok(None)
            };
        };
        self.input
            .checked(value, self.required)
            .map(|value| (!value.is_null()).then_some(value))
    }
}

impl ElicitationInput {
    fn checked(&self, value: &Value, required: bool) -> Result<Value, ElicitationProblem> {
        match self {
            Self::Text {
                format,
                min_length,
                max_length,
                ..
            } => {
                let text = value.as_str().ok_or(ElicitationProblem::WrongKind)?;
                let length = text.chars().count() as u64;
                if let Some(least) = min_length.filter(|least| length < *least) {
                    return Err(ElicitationProblem::TooShort(least));
                }
                if let Some(most) = max_length.filter(|most| length > *most) {
                    return Err(ElicitationProblem::TooLong(most));
                }
                match format {
                    Some(format) if !fits(format, text) => {
                        Err(ElicitationProblem::NotA(format.clone()))
                    }
                    _ => Ok(value.clone()),
                }
            }
            Self::Number {
                integer,
                minimum,
                maximum,
                ..
            } => {
                let number = value
                    .as_f64()
                    .filter(|number| number.is_finite())
                    .ok_or(ElicitationProblem::NotANumber)?;
                if *integer && number.fract() != 0.0 {
                    return Err(ElicitationProblem::NotWhole);
                }
                if let Some(least) = minimum.filter(|least| number < *least) {
                    return Err(ElicitationProblem::Below(least));
                }
                if let Some(most) = maximum.filter(|most| number > *most) {
                    return Err(ElicitationProblem::Above(most));
                }
                Ok(if *integer {
                    whole(value)
                } else {
                    value.clone()
                })
            }
            Self::Toggle { .. } => value
                .is_boolean()
                .then(|| value.clone())
                .ok_or(ElicitationProblem::WrongKind),
            Self::Choice { options, .. } => {
                let picked = value.as_str().ok_or(ElicitationProblem::WrongKind)?;
                options
                    .iter()
                    .any(|option| option.value == picked)
                    .then(|| value.clone())
                    .ok_or(ElicitationProblem::NotAChoice)
            }
            Self::Choices {
                options,
                min_items,
                max_items,
                ..
            } => {
                let picked = value.as_array().ok_or(ElicitationProblem::WrongKind)?;
                for one in picked {
                    let one = one.as_str().ok_or(ElicitationProblem::WrongKind)?;
                    if !options.is_empty() && !options.iter().any(|option| option.value == one) {
                        return Err(ElicitationProblem::NotAChoice);
                    }
                }
                if picked.is_empty() && !required {
                    return Ok(Value::Null);
                }
                let count = picked.len() as u64;
                if picked.is_empty() && min_items.is_none_or(|least| least == 0) {
                    return Err(ElicitationProblem::Missing);
                }
                if let Some(least) = min_items.filter(|least| count < *least) {
                    return Err(ElicitationProblem::TooFew(least));
                }
                if let Some(most) = max_items.filter(|most| count > *most) {
                    return Err(ElicitationProblem::TooMany(most));
                }
                Ok(value.clone())
            }
        }
    }
}

/// A whole number without a fraction part (`3.0` as `3`), where it fits one.
fn whole(value: &Value) -> Value {
    if value.is_i64() || value.is_u64() {
        return value.clone();
    }
    value
        .as_f64()
        .and_then(|number| format!("{number:.0}").parse::<i64>().ok())
        .map_or_else(|| value.clone(), Value::from)
}

fn fits(format: &str, text: &str) -> bool {
    match format {
        "email" => text.split_once('@').is_some_and(|(name, host)| {
            !name.is_empty()
                && !host.is_empty()
                && !host.contains('@')
                && !text.contains(char::is_whitespace)
        }),
        "uri" => url::Url::parse(text).is_ok(),
        "date" => text.len() == 10 && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok(),
        "date-time" => DateTime::parse_from_rfc3339(text).is_ok(),
        _ => true,
    }
}

/// A form's `given` values as the server gets them, or what is wrong with
/// each field, in the form's order.
///
/// # Errors
/// Every field whose value cannot be sent, by its name.
pub fn elicitation_content(
    fields: &[ElicitationField],
    given: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Value>, Vec<(String, ElicitationProblem)>> {
    let mut content = BTreeMap::new();
    let mut problems = Vec::new();
    for field in fields {
        match field.checked(given.get(&field.name)) {
            Ok(Some(value)) => {
                content.insert(field.name.clone(), value);
            }
            Ok(None) => {}
            Err(problem) => problems.push((field.name.clone(), problem)),
        }
    }
    problems.extend(
        given
            .keys()
            .filter(|name| !fields.iter().any(|field| field.name == **name))
            .map(|name| (name.clone(), ElicitationProblem::Unknown)),
    );
    if problems.is_empty() {
        Ok(content)
    } else {
        Err(problems)
    }
}

/// A server's own text, ready to show: no terminal escapes or control
/// characters, and cut when very long.
#[must_use]
pub fn elicitation_text(text: &str) -> String {
    shown(text, MAX_MESSAGE)
}

fn shown(text: &str, most: usize) -> String {
    let clean: String = without_escapes(text)
        .chars()
        .filter(|character| {
            *character == '\n'
                || !(character.is_control()
                    || matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        })
        .collect();
    let clean = clean.trim();
    if clean.chars().count() <= most {
        return clean.to_owned();
    }
    let mut cut: String = clean.chars().take(most).collect();
    cut.push('…');
    cut
}

/// The page `raw` a server wants opened, as [`ElicitationKind::Url`] holds it.
/// Only a web page is: `https` anywhere, or `http` on this computer. An address
/// that signs in as someone (`https://bank.example@elsewhere.example`) reads as
/// another site than it is, so it is refused too.
///
/// # Errors
/// Why the address is not opened, for the server that sent it.
pub fn elicitation_url(raw: &str, elicitation_id: &str) -> Result<ElicitationKind, String> {
    if raw.len() > MAX_URL {
        return Err("the address is too long".into());
    }
    if raw
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("the address has spaces or control characters".into());
    }
    let url = url::Url::parse(raw).map_err(|_| "the address is not a valid URL".to_owned())?;
    let host = url
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or("the address names no host")?;
    match url.scheme() {
        "https" => {}
        "http" if matches!(host, "127.0.0.1" | "localhost") => {}
        _ => {
            return Err(
                "only https addresses, or http on 127.0.0.1 or localhost, can be opened".into(),
            );
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the address must not carry a user name or password".into());
    }
    Ok(ElicitationKind::Url {
        origin: url.origin().ascii_serialization(),
        elicitation_id: elicitation_id.to_owned(),
        url: url.into(),
    })
}

/// The form a server's `requestedSchema` describes.
///
/// # Errors
/// Which part of the schema no form can be made of, for the server that sent
/// it.
pub fn elicitation_form(schema: &Value) -> Result<ElicitationKind, String> {
    let empty = serde_json::Map::new();
    let properties = match schema.get("properties") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(properties)) => properties,
        Some(_) => return Err("`properties` is not an object".into()),
    };
    if properties.len() > MAX_ELICITATION_FIELDS {
        return Err(format!(
            "a form takes at most {MAX_ELICITATION_FIELDS} fields"
        ));
    }
    let required = schema.get("required").and_then(Value::as_array);
    let fields = properties
        .iter()
        .map(|(name, property)| {
            let required =
                required.is_some_and(|names| names.iter().any(|one| one == name.as_str()));
            field(name, property, required).map_err(|problem| format!("field `{name}` {problem}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ElicitationKind::Form { fields })
}

fn field(name: &str, property: &Value, required: bool) -> Result<ElicitationField, String> {
    let schema = without_null(property);
    let text = |key: &str| {
        property
            .get(key)
            .or_else(|| schema.get(key))
            .and_then(Value::as_str)
            .map(|text| shown(text, MAX_LABEL))
            .filter(|text| !text.is_empty())
    };
    let title = text("title");
    let default = property.get("default").or_else(|| schema.get("default"));
    let mut input = input(schema, default)?;
    let secret = matches!(input, ElicitationInput::Text { .. })
        && (schema.get("format").and_then(Value::as_str) == Some("password")
            || schema.get("writeOnly") == Some(&Value::Bool(true))
            || names_a_secret(name)
            || title.as_deref().is_some_and(names_a_secret));
    // Nobody could see what a hidden field came filled in with.
    if secret && let ElicitationInput::Text { default, .. } = &mut input {
        *default = None;
    }
    Ok(ElicitationField {
        name: name.to_owned(),
        description: text("description").filter(|text| Some(text) != title.as_ref()),
        title,
        required,
        secret,
        input,
    })
}

/// The schema of the value itself, where a library wrote an optional one as
/// `anyOf` with `null`.
fn without_null(property: &Value) -> &Value {
    let real = |all: &'_ Value| -> Option<usize> {
        let all = all.as_array()?;
        let mut kinds = all.iter().enumerate().filter(|(_, one)| {
            one.get("type").and_then(Value::as_str) != Some("null") && one.get("type").is_some()
        });
        let (index, _) = kinds.next()?;
        (kinds.next().is_none() && all.len() == 2).then_some(index)
    };
    ["anyOf", "oneOf"]
        .iter()
        .filter_map(|key| property.get(*key))
        .find_map(|all| real(all).map(|index| &all[index]))
        .filter(|_| property.get("type").is_none())
        .unwrap_or(property)
}

fn input(schema: &Value, default: Option<&Value>) -> Result<ElicitationInput, String> {
    let kind = match schema.get("type") {
        Some(Value::String(kind)) => Some(kind.as_str()),
        Some(Value::Array(kinds)) => kinds
            .iter()
            .filter_map(Value::as_str)
            .find(|kind| *kind != "null"),
        _ => None,
    };
    let count = |key: &str| schema.get(key).and_then(Value::as_u64);
    let bound = |key: &str| schema.get(key).and_then(Value::as_f64);
    let default_text = || default.and_then(Value::as_str).map(str::to_owned);
    match kind {
        Some("boolean") => Ok(ElicitationInput::Toggle {
            default: default.and_then(Value::as_bool).unwrap_or_default(),
        }),
        Some(kind @ ("number" | "integer")) => Ok(ElicitationInput::Number {
            integer: kind == "integer",
            minimum: bound("minimum"),
            maximum: bound("maximum"),
            default: default.and_then(Value::as_f64),
        }),
        Some("array") => {
            let items = schema.get("items").unwrap_or(&Value::Null);
            let options = options(items)?;
            if options.is_empty()
                && !matches!(items.get("type").and_then(Value::as_str), Some("string"))
            {
                return Err("is a list of something other than text".into());
            }
            Ok(ElicitationInput::Choices {
                default: default
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|value| {
                        options.is_empty() || options.iter().any(|option| option.value == *value)
                    })
                    .map(str::to_owned)
                    .collect(),
                options,
                min_items: count("minItems"),
                max_items: count("maxItems"),
            })
        }
        Some("string") | None => {
            let options = options(schema)?;
            if !options.is_empty() {
                return Ok(ElicitationInput::Choice {
                    default: default_text()
                        .filter(|value| options.iter().any(|option| option.value == *value)),
                    options,
                });
            }
            if kind.is_none() {
                return Err("has no type".into());
            }
            Ok(ElicitationInput::Text {
                format: schema
                    .get("format")
                    .and_then(Value::as_str)
                    .filter(|format| matches!(*format, "email" | "uri" | "date" | "date-time"))
                    .map(str::to_owned),
                min_length: count("minLength"),
                max_length: count("maxLength"),
                default: default_text(),
            })
        }
        Some(kind) => Err(format!(
            "has type `{}`, which no form field takes",
            shown(kind, 40)
        )),
    }
}

/// The choices of `schema`: `oneOf` or `anyOf` with a `const` and a `title`
/// each, or an `enum` with names beside it in `enumNames`.
fn options(schema: &Value) -> Result<Vec<ElicitationOption>, String> {
    let option = |value: &str, label: Option<&str>| ElicitationOption {
        value: value.to_owned(),
        label: label
            .map(|label| shown(label, MAX_LABEL))
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| shown(value, MAX_LABEL)),
    };
    let titled = ["oneOf", "anyOf"]
        .iter()
        .find_map(|key| schema.get(*key).and_then(Value::as_array));
    let options: Vec<_> = if let Some(titled) = titled {
        titled
            .iter()
            .filter_map(|one| {
                let value = one.get("const")?.as_str()?;
                Some(option(value, one.get("title").and_then(Value::as_str)))
            })
            .collect()
    } else {
        let names = schema.get("enumNames").and_then(Value::as_array);
        schema
            .get("enum")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, value)| {
                let name = names.and_then(|names| names.get(index)?.as_str());
                Some(option(value.as_str()?, name))
            })
            .collect()
    };
    if options.len() > MAX_OPTIONS {
        return Err(format!("offers more than {MAX_OPTIONS} choices"));
    }
    Ok(options)
}

/// Whether a field called `name` holds a secret although its schema does not
/// say so: MCP has no way to say it, and servers ask all the same.
fn names_a_secret(name: &str) -> bool {
    let mut words = String::with_capacity(name.len() + 4);
    let mut lower = false;
    for character in name.chars() {
        if character.is_uppercase() && lower {
            words.push(' ');
        }
        lower = character.is_lowercase() || character.is_ascii_digit();
        if character.is_alphanumeric() {
            words.extend(character.to_lowercase());
        } else {
            words.push(' ');
        }
    }
    let words: Vec<&str> = words.split_whitespace().collect();
    matches!(
        words.last(),
        Some(&("password" | "passphrase" | "passcode" | "secret" | "token" | "apikey"))
    ) || matches!(
        words.as_slice(),
        [.., "api" | "access" | "private" | "secret", "key"]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(schema: &Value) -> Vec<ElicitationField> {
        match elicitation_form(schema).expect("a form") {
            ElicitationKind::Form { fields } => fields,
            ElicitationKind::Url { .. } => unreachable!(),
        }
    }

    fn given(content: &Value) -> BTreeMap<String, Value> {
        serde_json::from_value(content.clone()).unwrap()
    }

    fn booking() -> Value {
        json!({
            "type": "object",
            "required": ["guest", "nights", "room", "extras"],
            "properties": {
                "guest": {"type": "string", "title": "Guest", "minLength": 2, "maxLength": 5},
                "nights": {"type": "integer", "minimum": 1, "maximum": 14, "default": 2},
                "budget": {"type": "number", "maximum": 99.5},
                "room": {"type": "string", "enum": ["s", "d"], "enumNames": ["Single", "Double"],
                         "default": "d"},
                "view": {"type": "string", "oneOf": [
                    {"const": "sea", "title": "Sea side"}, {"const": "yard"}]},
                "extras": {"type": "array", "minItems": 1, "maxItems": 2, "default": ["wifi", "?"],
                           "items": {"type": "string", "enum": ["wifi", "parking", "meals"]}},
                "late": {"type": "boolean", "default": true},
                "contact": {"type": "string", "format": "email"},
                "door": {"type": "string", "format": "password", "default": "0000"}
            }
        })
    }

    #[test]
    fn a_schema_becomes_fields_in_the_servers_order() {
        let fields = fields(&booking());
        let names: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "guest", "nights", "budget", "room", "view", "extras", "late", "contact", "door"
            ]
        );
        assert!(fields[0].required && !fields[2].required);
        assert_eq!(fields[0].label(), "Guest");
        assert_eq!(fields[1].label(), "nights");
        assert_eq!(
            fields[1].input,
            ElicitationInput::Number {
                integer: true,
                minimum: Some(1.0),
                maximum: Some(14.0),
                default: Some(2.0)
            }
        );
        let ElicitationInput::Choice { options, default } = &fields[3].input else {
            panic!("room is a choice");
        };
        assert_eq!(options[1].label, "Double");
        assert_eq!(default.as_deref(), Some("d"));
        let ElicitationInput::Choice { options, .. } = &fields[4].input else {
            panic!("view is a choice");
        };
        assert_eq!(
            (options[0].label.as_str(), options[1].label.as_str()),
            ("Sea side", "yard")
        );
        let ElicitationInput::Choices { default, .. } = &fields[5].input else {
            panic!("extras takes several");
        };
        assert_eq!(
            default,
            &["wifi"],
            "a default that is no choice is left out"
        );
        assert_eq!(fields[6].input, ElicitationInput::Toggle { default: true });
        // A hidden value never comes filled in.
        assert!(fields[8].secret);
        assert!(matches!(
            &fields[8].input,
            ElicitationInput::Text { default: None, .. }
        ));
    }

    #[test]
    fn values_are_checked_and_blank_optional_ones_left_out() {
        let fields = fields(&booking());
        let good = given(&json!({
            "guest": "Ada", "nights": 3.0, "budget": 12.5, "room": "s", "view": "",
            "extras": ["meals"], "late": false, "contact": "ada@example.com", "door": "x"
        }));
        let sent = elicitation_content(&fields, &good).unwrap();
        assert_eq!(sent["nights"], json!(3));
        assert_eq!(sent["late"], json!(false));
        assert!(!sent.contains_key("view"));

        let bad = given(&json!({
            "guest": "A", "nights": 15, "budget": "many", "room": "suite", "extras": [],
            "late": "yes", "contact": "ada", "door": 7, "sneaky": 1
        }));
        let problems = elicitation_content(&fields, &bad).unwrap_err();
        assert_eq!(
            problems,
            [
                ("guest", ElicitationProblem::TooShort(2)),
                ("nights", ElicitationProblem::Above(14.0)),
                ("budget", ElicitationProblem::NotANumber),
                ("room", ElicitationProblem::NotAChoice),
                ("extras", ElicitationProblem::TooFew(1)),
                ("late", ElicitationProblem::WrongKind),
                ("contact", ElicitationProblem::NotA("email".into())),
                ("door", ElicitationProblem::WrongKind),
                ("sneaky", ElicitationProblem::Unknown),
            ]
            .map(|(name, problem)| (name.to_owned(), problem))
        );
        let problems = elicitation_content(&fields, &BTreeMap::new()).unwrap_err();
        assert!(
            problems
                .iter()
                .all(|(_, problem)| *problem == ElicitationProblem::Missing
                    || matches!(problem, ElicitationProblem::TooFew(_)))
        );
        assert_eq!(problems.len(), 4);
    }

    #[test]
    fn text_formats_and_lengths_count_characters() {
        let check = |format: &str, text: &str| {
            fields(&json!({"properties": {"v": {"type": "string", "format": format}}}))[0]
                .checked(Some(&json!(text)))
                .is_ok()
        };
        assert!(check("date", "2026-12-30") && !check("date", "30/12/2026"));
        assert!(!check("date", "2026-13-01") && !check("date", "2026-1-1"));
        assert!(check("date-time", "2026-12-30T10:00:00Z") && !check("date-time", "today"));
        assert!(check("uri", "https://example.com") && !check("uri", "example"));
        assert!(!check("email", "a b@example.com") && !check("email", "@example.com"));
        assert!(check("postcode", "anything"), "a format MCP does not name");
        let short = fields(&json!({"properties": {"v": {"type": "string", "maxLength": 2}}}));
        assert!(short[0].checked(Some(&json!("éé"))).is_ok());
        assert!(short[0].checked(Some(&json!("ééé"))).is_err());
    }

    #[test]
    fn lists_of_free_text_and_optional_types_are_understood() {
        let fields = fields(&json!({"properties": {
            "tags": {"type": "array", "items": {"type": "string"}},
            "note": {"anyOf": [{"type": "string"}, {"type": "null"}], "title": "Note",
                     "default": null},
            "size": {"type": ["integer", "null"]}
        }}));
        assert!(
            matches!(&fields[0].input, ElicitationInput::Choices { options, .. }
            if options.is_empty())
        );
        assert_eq!(
            fields[0].checked(Some(&json!(["a", "b"]))),
            Ok(Some(json!(["a", "b"])))
        );
        assert_eq!(fields[0].checked(Some(&json!([]))), Ok(None));
        assert_eq!(fields[1].label(), "Note");
        assert!(matches!(fields[1].input, ElicitationInput::Text { .. }));
        assert!(matches!(
            fields[2].input,
            ElicitationInput::Number { integer: true, .. }
        ));
    }

    #[test]
    fn a_schema_no_form_can_show_is_refused_by_field() {
        for (property, part) in [
            (json!({"type": "object"}), "type `object`"),
            (
                json!({"type": "array", "items": {"type": "number"}}),
                "list of",
            ),
            (json!({"title": "What"}), "no type"),
        ] {
            let error = elicitation_form(&json!({"properties": {"x": property}})).unwrap_err();
            assert!(error.contains("`x`") && error.contains(part), "{error}");
        }
        let many: serde_json::Map<_, _> = (0..=MAX_ELICITATION_FIELDS)
            .map(|index| (format!("f{index}"), json!({"type": "string"})))
            .collect();
        assert!(elicitation_form(&json!({"properties": many})).is_err());
        assert_eq!(fields(&json!({"type": "object"})).len(), 0);
    }

    #[test]
    fn names_that_say_secret_are_hidden() {
        for name in [
            "password",
            "dbPassword",
            "API key",
            "api_key",
            "accessToken",
            "client-secret",
        ] {
            assert!(names_a_secret(name), "{name}");
        }
        for name in [
            "max_tokens",
            "token_count",
            "keyboard",
            "key",
            "passwordHint",
            "name",
        ] {
            assert!(!names_a_secret(name), "{name}");
        }
    }

    #[test]
    fn only_web_pages_open() {
        let origin = |raw: &str| match elicitation_url(raw, "e-1") {
            Ok(ElicitationKind::Url { origin, .. }) => Some(origin),
            _ => None,
        };
        assert_eq!(
            origin("https://Accounts.Example.com:8443/start?x=1#y").as_deref(),
            Some("https://accounts.example.com:8443")
        );
        assert_eq!(
            origin("http://127.0.0.1:9/cb").as_deref(),
            Some("http://127.0.0.1:9")
        );
        assert_eq!(
            origin("http://localhost/cb").as_deref(),
            Some("http://localhost")
        );
        // A look-alike host shows as what it is.
        assert_eq!(
            origin("https://pаypal.com/").as_deref(),
            Some("https://xn--pypal-4ve.com")
        );
        for raw in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,hi",
            "http://example.com",
            "http://127.0.0.1.example.com/",
            "http://localhost.example.com/",
            "ftp://127.0.0.1/",
            "https://bank.example@elsewhere.example/",
            "https://user:pw@example.com/",
            "https://example.com/a b",
            "https://example.com/\u{1b}[2J",
            "https://",
            "vscode://open",
            "/relative",
            "",
        ] {
            assert_eq!(origin(raw), None, "{raw:?}");
        }
        assert!(elicitation_url(&format!("https://e.com/{}", "a".repeat(MAX_URL)), "").is_err());
    }

    #[test]
    fn what_a_server_writes_cannot_steer_a_terminal() {
        assert_eq!(
            elicitation_text(" Pick\u{1b}[31m one\u{7}\n\u{202e}now "),
            "Pick one\nnow"
        );
        assert!(elicitation_text(&"a".repeat(MAX_MESSAGE + 1)).ends_with('…'));
    }

    #[test]
    fn replies_read_as_mcp_words_and_never_print_values() {
        let reply: ElicitationReply =
            serde_json::from_value(json!({"action": "accept", "content": {"door": "hunter2"}}))
                .unwrap();
        assert_eq!(reply.action(), ElicitationAction::Accept);
        assert_eq!(format!("{reply:?}"), "Accept(1 values)");
        let bare: ElicitationReply = serde_json::from_value(json!({"action": "accept"})).unwrap();
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({"action": "accept"})
        );
        let decline: ElicitationReply =
            serde_json::from_value(json!({"action": "decline"})).unwrap();
        assert_eq!(decline, ElicitationReply::Decline);
        assert!(serde_json::from_value::<ElicitationReply>(json!({"action": "allow"})).is_err());
    }

    #[test]
    fn a_pending_request_reads_back_as_it_was_sent() {
        let info = PendingElicitationInfo {
            id: "e".into(),
            server_name: "hotel".into(),
            tool: Some("book".into()),
            message: "Who stays?".into(),
            request: elicitation_form(&booking()).unwrap(),
            thread_id: ThreadId::new(),
            root_thread_id: None,
            turn_id: None,
            call_id: None,
            created_at: Utc::now(),
        };
        let wire = serde_json::to_value(&info).unwrap();
        assert_eq!(wire["request"]["mode"], "form");
        assert_eq!(wire["request"]["fields"][0]["input"]["minLength"], 2);
        assert_eq!(
            serde_json::from_value::<PendingElicitationInfo>(wire).unwrap(),
            info
        );
    }
}
