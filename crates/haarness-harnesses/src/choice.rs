//! Which of an engine's models and reasoning levels a person means.
//!
//! People say "neon xhigh" or "Opus 5.6", and engines want `gemini-4-neon`
//! with `xhigh`. Everything that takes a model or an effort for an engine
//! reads it here, against the list the engine itself gave: a chat, work
//! handed over, an agent's definition, the settings and the drivers. No name
//! of a vendor or model is written down in this file; what may be left out
//! of a name follows from the list.

use std::fmt::Write as _;

use haarness_core::{EngineChoice, EngineFit};
use haarness_protocol::{EngineModelOption, MODEL_DEFAULT_EFFORT, REASONING_EFFORTS};

use crate::error::{HarnessError, HarnessResult};

/// The most models an error lists.
const LISTED: usize = 20;
/// The most models [`summary`] names.
const SUMMED: usize = 12;
/// A part of a name shorter than this says too little to go by.
const LEAST_PART: usize = 3;
/// Words people put around an effort.
const AROUND_EFFORT: &[&str] = &[
    "effort",
    "reasoning",
    "thinking",
    "level",
    "with",
    "at",
    "on",
    "and",
    "using",
];

/// What an engine can run with, as far as it has said.
#[derive(Debug, Clone, Copy)]
pub struct Offer<'a> {
    /// The engine's name to show.
    pub engine: &'a str,
    pub models: &'a [EngineModelOption],
    /// The model it runs when none is named.
    pub default_model: Option<&'a str>,
    /// It told the levels of its default model only, so those listed for the
    /// others are a guess.
    pub levels_guessed: bool,
    /// It takes models it does not list, as one with a provider of the
    /// person's own does.
    pub takes_unlisted: bool,
}

/// Why no model could be picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Miss<'a> {
    Unknown,
    /// These fit equally well.
    Several(Vec<&'a EngineModelOption>),
}

/// What is asked of an engine, once the sources were weighed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Asked<'a> {
    pub model: Option<&'a str>,
    /// Hand on a model the engine does not list, for it to judge.
    pub unlisted: bool,
    pub effort: Option<&'a str>,
    pub effort_yields: bool,
}

/// The model `text` means: by its id, its name, what is left of either
/// without the vendor and version, or a part only one model has.
pub fn resolve_model<'a>(
    models: &'a [EngineModelOption],
    text: &str,
) -> Result<&'a EngineModelOption, Miss<'a>> {
    match by_name(models, text) {
        Err(Miss::Unknown) => by_part(models, text),
        found => found,
    }
}

/// [`resolve_model`] for a text that may end with an effort: "opus high",
/// "neon at extra high effort". A model whose own name ends like that
/// (`pro-high`) keeps its name.
pub fn parse_model_and_effort<'a>(
    models: &'a [EngineModelOption],
    text: &str,
) -> Result<(&'a EngineModelOption, Option<String>), Miss<'a>> {
    match by_name(models, text) {
        Ok(model) => return Ok((model, None)),
        Err(Miss::Unknown) => {}
        Err(several) => return Err(several),
    }
    if let Some((rest, effort)) = split_effort(models, text) {
        match resolve_model(models, rest) {
            Ok(model) => return Ok((model, Some(effort))),
            Err(Miss::Unknown) => {}
            Err(several) => return Err(several),
        }
    }
    by_part(models, text).map(|model| (model, None))
}

/// The level of `levels` that `text` means, as the engine spells it.
pub fn resolve_effort<'a>(levels: &'a [String], text: &str) -> Option<&'a str> {
    let literal = text.trim();
    let wanted = effort_named(text);
    levels
        .iter()
        .find(|level| level.eq_ignore_ascii_case(literal))
        .or_else(|| levels.iter().find(|level| effort_named(level) == wanted))
        .map(String::as_str)
}

/// The usual spelling of an effort. Levels are an open set, so one that is
/// not known stays as it is, in lowercase.
#[must_use]
pub fn effort_named(text: &str) -> String {
    let mut words = words(text);
    while words.len() > 1
        && words
            .last()
            .is_some_and(|word| AROUND_EFFORT.contains(&word.as_str()))
    {
        words.pop();
    }
    match words.concat().as_str() {
        "xhigh" | "extrahigh" | "extra" | "veryhigh" => "xhigh".into(),
        "med" | "mid" => "medium".into(),
        "maximum" => "max".into(),
        "minimum" | "min" => "minimal".into(),
        _ => words.join("-"),
    }
}

/// What the engine runs with, when `asked` are the sources that ask for
/// something, the one that counts most first, and `configured` is what the
/// person set for this engine.
///
/// Each of model and effort comes from the first source that names it. A
/// level the model does not take is a mistake where it was asked for
/// together with that model, and otherwise (a default, or an effort meant
/// for another model) gives way to the engine's own.
pub fn settle(
    offer: Offer<'_>,
    asked: &[EngineChoice],
    configured: &EngineChoice,
) -> HarnessResult<EngineFit> {
    let sources: Vec<EngineChoice> = asked
        .iter()
        .chain([configured])
        .map(|choice| whole(offer, choice))
        .collect();
    let first = |said: fn(&EngineChoice) -> Option<&String>| {
        sources
            .iter()
            .enumerate()
            .find_map(|(at, choice)| said(choice).map(|text| (at, text.as_str())))
    };
    let model = first(|choice| choice.model.as_ref());
    let effort = first(|choice| choice.effort.as_ref());
    let is_setting = |at: usize| at == asked.len();
    fit(
        offer,
        Asked {
            model: model.map(|(_, text)| text),
            // What a person wrote into the settings by hand may be a model
            // the engine takes without listing it.
            unlisted: model.is_some_and(|(at, text)| {
                is_setting(at) || sources[at].kept || configured.model.as_deref() == Some(text)
            }),
            effort: effort.map(|(_, text)| text),
            effort_yields: effort.is_some_and(|(at, _)| {
                is_setting(at) || model.is_some_and(|(named, _)| at > named)
            }),
        },
    )
}

/// `choice` with an effort written after the model in its own place.
fn whole(offer: Offer<'_>, choice: &EngineChoice) -> EngineChoice {
    let parsed = choice
        .model
        .as_deref()
        .map(|text| parse_model_and_effort(offer.models, text));
    match (parsed, &choice.effort) {
        (Some(Ok((model, Some(said)))), effort)
            if effort
                .as_deref()
                .is_none_or(|effort| effort_named(effort) == effort_named(&said)) =>
        {
            EngineChoice {
                model: Some(model.id.clone()),
                effort: Some(said),
                kept: choice.kept,
            }
        }
        _ => choice.clone(),
    }
}

/// `asked` in the engine's own terms, or why it cannot be had.
pub fn fit(offer: Offer<'_>, asked: Asked<'_>) -> HarnessResult<EngineFit> {
    let named = |text: Option<&'_ str>| {
        text.map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty() && !is_default(text))
    };
    let mut effort = named(asked.effort);
    let mut model = None;
    let mut unlisted = None;
    if let Some(text) = named(asked.model) {
        let found = match parse_model_and_effort(offer.models, &text) {
            // An effort named twice has to be the same one.
            Ok((_, Some(said)))
                if effort
                    .as_deref()
                    .is_some_and(|effort| effort_named(effort) != effort_named(&said)) =>
            {
                Err(Miss::Unknown)
            }
            Ok((found, said)) => {
                effort = effort.or(said);
                Ok(found)
            }
            Err(miss) => Err(miss),
        };
        match found {
            Ok(found) => model = Some(found),
            Err(Miss::Unknown)
                if offer.models.is_empty() || offer.takes_unlisted || asked.unlisted =>
            {
                unlisted = Some(text);
            }
            Err(miss) => return Err(no_model(offer, &text, &miss)),
        }
    }
    let effort = match effort {
        // Only the engine can tell what such a model takes.
        Some(effort) if unlisted.is_some() => Some(effort_named(&effort)),
        Some(effort) => fit_effort(offer, model, &effort, asked.effort_yields)?,
        None => None,
    };
    Ok(EngineFit {
        effort_yields: asked.effort_yields && effort.is_some(),
        model_name: model.map(|model| model.name.clone()),
        model: model.map(|model| model.id.clone()).or(unlisted),
        effort,
    })
}

fn fit_effort(
    offer: Offer<'_>,
    model: Option<&EngineModelOption>,
    effort: &str,
    yields: bool,
) -> HarnessResult<Option<String>> {
    let own = || {
        let id = offer.default_model?;
        offer.models.iter().find(|model| model.id == id)
    };
    let guessed = offer.levels_guessed
        && model.is_some_and(|model| offer.default_model != Some(model.id.as_str()));
    let tells = offer
        .models
        .iter()
        .any(|model| !model.reasoning_efforts.is_empty());
    let Some(model) = model.or_else(own).filter(|_| tells) else {
        return Ok(Some(effort_named(effort)));
    };
    if let Some(level) = resolve_effort(&model.reasoning_efforts, effort) {
        return Ok(Some(level.to_owned()));
    }
    if guessed {
        return Ok(Some(effort_named(effort)));
    }
    if yields {
        return Ok(None);
    }
    Err(no_effort(
        offer.engine,
        Some(&model.name),
        &model.reasoning_efforts,
        effort,
    ))
}

/// `effort` as the engine spells it, where any of its models takes it.
pub fn any_effort(offer: Offer<'_>, effort: &str) -> HarnessResult<String> {
    let mut levels: Vec<String> = Vec::new();
    for level in offer
        .models
        .iter()
        .flat_map(|model| &model.reasoning_efforts)
    {
        if !levels.contains(level) {
            levels.push(level.clone());
        }
    }
    if levels.is_empty() {
        return Ok(effort_named(effort));
    }
    resolve_effort(&levels, effort)
        .map(ToOwned::to_owned)
        .ok_or_else(|| no_effort(offer.engine, None, &levels, effort))
}

/// The models in one line for an agent that picks one, those with the same
/// levels together: `opus (Opus 5.6), haiku [low, high]; old`.
#[must_use]
pub fn summary(models: &[EngineModelOption]) -> String {
    let mut groups: Vec<(&[String], Vec<String>)> = Vec::new();
    // An engine's entry for its own choice is what leaving the model out is.
    let real = models.iter().filter(|model| !is_default(&model.id));
    let more = real.clone().count().saturating_sub(SUMMED);
    for model in real.take(SUMMED) {
        let id = words(&model.id);
        let told = words(&model.name).iter().all(|word| id.contains(word));
        let name = if told {
            model.id.clone()
        } else {
            format!("{} ({})", model.id, model.name)
        };
        let levels = model.reasoning_efforts.as_slice();
        match groups.iter_mut().find(|(other, _)| *other == levels) {
            Some((_, names)) => names.push(name),
            None => groups.push((levels, vec![name])),
        }
    }
    let mut lines: Vec<String> = groups
        .into_iter()
        .map(|(levels, names)| {
            let names = names.join(", ");
            if levels.is_empty() {
                names
            } else {
                format!("{names} [{}]", levels.join(", "))
            }
        })
        .collect();
    if more > 0 {
        lines.push(format!("and {more} more"));
    }
    lines.join("; ")
}

/// Whether `text` asks for the engine's own choice.
#[must_use]
pub fn is_default(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case(MODEL_DEFAULT_EFFORT)
}

/// A model for a list: `gemini-4-neon (Gemini Neon) [low, high]`.
fn listed(offer: Offer<'_>, model: &EngineModelOption) -> String {
    let mut line = model.id.clone();
    if squashed(&model.id) != squashed(&model.name) {
        let _ = write!(line, " ({})", model.name);
    }
    let guessed = offer.levels_guessed && offer.default_model != Some(model.id.as_str());
    if !guessed && !model.reasoning_efforts.is_empty() {
        let _ = write!(line, " [{}]", model.reasoning_efforts.join(", "));
    }
    line
}

pub(crate) fn no_model(offer: Offer<'_>, text: &str, miss: &Miss<'_>) -> HarnessError {
    let list = |models: &[&EngineModelOption]| {
        let mut lines: Vec<String> = models
            .iter()
            .take(LISTED)
            .map(|model| listed(offer, model))
            .collect();
        if models.len() > LISTED {
            lines.push(format!("and {} more", models.len() - LISTED));
        }
        lines.join(", ")
    };
    HarnessError::Settings(match miss {
        Miss::Unknown => format!(
            "{} has no model \"{text}\". Its models: {}.",
            offer.engine,
            list(&offer.models.iter().collect::<Vec<_>>())
        ),
        Miss::Several(models) => format!(
            "\"{text}\" could be any of these {} models: {}. Name one of them.",
            offer.engine,
            list(models)
        ),
    })
}

/// The error for an effort `model` does not take, which takes `levels`.
pub(crate) fn no_effort(
    engine: &str,
    model: Option<&str>,
    levels: &[String],
    effort: &str,
) -> HarnessError {
    let effort = effort.trim();
    let who = model.map_or_else(|| engine.to_owned(), |model| format!("{model} on {engine}"));
    HarnessError::Settings(if levels.is_empty() {
        format!(
            "{who} has no reasoning effort to set, so \"{effort}\" cannot be used. Leave the \
             effort out."
        )
    } else {
        format!(
            "{who} has no reasoning effort \"{effort}\". It takes: {}.",
            levels.join(", ")
        )
    })
}

/// The words of a name, without what stands between them.
fn words(text: &str) -> Vec<String> {
    spans(text)
        .into_iter()
        .map(|(from, to)| text[from..to].to_lowercase())
        .collect()
}

/// Where each word of `text` begins and ends.
fn spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut from = None;
    for (at, character) in text.char_indices() {
        match (character.is_alphanumeric(), from) {
            (true, None) => from = Some(at),
            (false, Some(start)) => {
                spans.push((start, at));
                from = None;
            }
            _ => {}
        }
    }
    spans.extend(from.map(|start| (start, text.len())));
    spans
}

fn squashed(text: &str) -> String {
    words(text).concat()
}

fn is_version(word: &str) -> bool {
    word.strip_prefix('v')
        .unwrap_or(word)
        .starts_with(|first: char| first.is_ascii_digit())
}

/// An id without the provider before it (`openai/gpt-6.1-sol`).
fn own_id(id: &str) -> &str {
    id.rsplit('/')
        .next()
        .filter(|id| !id.is_empty())
        .unwrap_or(id)
}

/// The words models begin with that tell whose they are, as `gemini` and
/// `claude` do: a name repeats it, or several models share it.
fn vendors(models: &[EngineModelOption]) -> Vec<String> {
    let begin = |model: &EngineModelOption| {
        let mut words = words(own_id(&model.id)).into_iter();
        let first = words.next().filter(|word| !is_version(word))?;
        words.any(|word| !is_version(&word)).then_some(first)
    };
    let all: Vec<_> = models.iter().map(begin).collect();
    let mut vendors: Vec<String> = models
        .iter()
        .zip(&all)
        .filter_map(|(model, first)| {
            let first = first.as_ref()?;
            let shared = || {
                all.iter()
                    .filter(|other| other.as_ref() == Some(first))
                    .count()
                    > 1
            };
            (words(&model.name).first() == Some(first) || shared()).then(|| first.clone())
        })
        .collect();
    vendors.sort();
    vendors.dedup();
    vendors
}

/// `words` without the vendor they begin with, where something is left.
fn without_vendor(words: &[String], vendors: &[String]) -> Option<Vec<String>> {
    let (first, rest) = words.split_first()?;
    (vendors.contains(first) && !rest.is_empty()).then(|| rest.to_vec())
}

/// What a model can be called.
struct Names {
    /// Its id and its name, with and without the vendor.
    full: Vec<Vec<String>>,
    /// The same without versions.
    bare: Vec<Vec<String>>,
}

impl Names {
    fn of(model: &EngineModelOption, vendors: &[String]) -> Self {
        let id = words(own_id(&model.id));
        let name = words(&model.name);
        // A name's first word is the vendor only where the id says so too:
        // "Orchestrator (Neon)" is not the "Neon" of a vendor Orchestrator.
        let same = name.first() == id.first();
        let short_name = without_vendor(&name, vendors).filter(|_| same);
        let full: Vec<Vec<String>> = [without_vendor(&id, vendors), Some(id), short_name]
            .into_iter()
            .flatten()
            .chain([name])
            .collect();
        let bare = full
            .iter()
            .map(|words| {
                words
                    .iter()
                    .filter(|word| !is_version(word))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .filter(|words| !words.is_empty())
            .collect();
        Self { full, bare }
    }
}

/// The one model `is` holds for; `Unknown` leaves the question open.
fn only(
    models: &[EngineModelOption],
    is: impl Fn(&EngineModelOption) -> bool,
) -> Result<&EngineModelOption, Miss<'_>> {
    let mut fitting: Vec<_> = models.iter().filter(|model| is(model)).collect();
    match fitting.len() {
        0 => Err(Miss::Unknown),
        1 => Ok(fitting.remove(0)),
        _ => Err(Miss::Several(fitting)),
    }
}

/// The first rule that fits any model decides.
fn first_of<'a>(
    rules: &[&dyn Fn() -> Result<&'a EngineModelOption, Miss<'a>>],
) -> Result<&'a EngineModelOption, Miss<'a>> {
    rules
        .iter()
        .map(|rule| rule())
        .find(|found| *found != Err(Miss::Unknown))
        .unwrap_or(Err(Miss::Unknown))
}

/// The model `text` names in full, or but for its vendor and version.
fn by_name<'a>(
    models: &'a [EngineModelOption],
    text: &str,
) -> Result<&'a EngineModelOption, Miss<'a>> {
    let text = text.trim();
    let said = words(text);
    if said.is_empty() {
        return Err(Miss::Unknown);
    }
    let run = said.concat();
    let vendors = vendors(models);
    let short = without_vendor(&said, &vendors);
    let calls = |names: &[Vec<String>]| {
        names.contains(&said) || short.as_ref().is_some_and(|short| names.contains(short))
    };
    first_of(&[
        &|| only(models, |model| model.id == text),
        &|| only(models, |model| model.id.eq_ignore_ascii_case(text)),
        &|| {
            only(models, |model| {
                model.name.to_lowercase() == text.to_lowercase()
            })
        },
        &|| {
            only(models, |model| {
                squashed(&model.id) == run || squashed(&model.name) == run
            })
        },
        &|| only(models, |model| calls(&Names::of(model, &vendors).full)),
        &|| only(models, |model| calls(&Names::of(model, &vendors).bare)),
    ])
}

/// The model that alone has every word of `text`, or `text` within a word.
fn by_part<'a>(
    models: &'a [EngineModelOption],
    text: &str,
) -> Result<&'a EngineModelOption, Miss<'a>> {
    let said = words(text);
    let run = said.concat();
    if said.is_empty() {
        return Err(Miss::Unknown);
    }
    let has_words = |model: &EngineModelOption| {
        let mut own = words(&model.id);
        own.extend(words(&model.name));
        said.iter().all(|word| own.contains(word))
    };
    let has_part = |model: &EngineModelOption| {
        run.chars().count() >= LEAST_PART
            && (squashed(&model.id).contains(&run) || squashed(&model.name).contains(&run))
    };
    first_of(&[&|| only(models, has_words), &|| only(models, has_part)])
}

/// `text` without the effort it ends with, and that effort.
fn split_effort<'t>(models: &[EngineModelOption], text: &'t str) -> Option<(&'t str, String)> {
    let around = |spans: &mut Vec<(usize, usize)>| {
        while spans.last().is_some_and(|(from, to)| {
            AROUND_EFFORT.contains(&text[*from..*to].to_lowercase().as_str())
        }) {
            spans.pop();
        }
    };
    let is_level = |effort: &str| {
        REASONING_EFFORTS.contains(&effort)
            || models
                .iter()
                .flat_map(|model| &model.reasoning_efforts)
                .any(|level| level.eq_ignore_ascii_case(effort))
    };
    let mut spans = spans(text);
    around(&mut spans);
    // "extra high" before "high".
    [2, 1].into_iter().find_map(|length| {
        let at = spans.len().checked_sub(length).filter(|at| *at > 0)?;
        let effort = effort_named(&text[spans[at].0..]);
        if !is_level(&effort) {
            return None;
        }
        let mut rest = spans[..at].to_vec();
        around(&mut rest);
        rest.last().map(|(_, to)| (&text[..*to], effort))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, name: &str, efforts: &str) -> EngineModelOption {
        EngineModelOption {
            id: id.into(),
            name: name.into(),
            reasoning_efforts: efforts.split_whitespace().map(ToOwned::to_owned).collect(),
            ..EngineModelOption::default()
        }
    }

    /// What Antigravity 1.6.7 offers.
    fn antigravity() -> Vec<EngineModelOption> {
        vec![
            model("gemini-4-neon", "Gemini Neon", "low medium high xhigh"),
            model("gemini-pro-orchestrator-neon", "Orchestrator (Neon)", ""),
            model("gemini-4-carbon", "Gemini Carbon", "low medium high"),
            model("gemini-pro-orchestrator", "Orchestrator (Carbon)", ""),
            model("gemini-helium", "Gemini Helium", "low medium high xhigh"),
            model(
                "gemini-4-hydrogen",
                "Gemini Hydrogen",
                "low medium high xhigh",
            ),
            model("claude-opus-5-5", "Claude Opus 5.5", "low medium high"),
            model("claude-sonnet-5-5", "Claude Sonnet 5.5", "low medium high"),
        ]
    }

    /// What Claude Code 2.1.358 offers.
    fn claude() -> Vec<EngineModelOption> {
        let all = "low medium high xhigh max";
        vec![
            model("default", "Default (recommended)", all),
            model("opus", "Opus 5.6", all),
            model("fable", "Fable 5.2", all),
            model("sonnet", "Sonnet 5.6", all),
            model("haiku", "Haiku 5.5", all),
            model("claude-opus-5-5", "Opus 5.5", all),
            model("claude-sonnet-5-5", "Sonnet 5.5", all),
            model("claude-haiku-4-5-20251001", "Haiku 4.5", ""),
            model("claude-opus-5", "Opus 5", all),
            model("claude-opus-4-6", "Opus 4.6", "low medium high max"),
        ]
    }

    /// What Codex 0.177.3 offers.
    fn codex() -> Vec<EngineModelOption> {
        let usual = "low medium high xhigh max";
        vec![
            model(
                "gpt-6.3-astra",
                "GPT-6.3-Astra",
                "low medium high xhigh max ultra persistent",
            ),
            model("gpt-6.2-astra", "GPT-6.2-Astra", usual),
            model("gpt-6.2-sol", "GPT-6.2-Sol", usual),
            model("gpt-6.1-terra", "GPT-6.1 Terra", usual),
            model("gpt-6.1-sol", "GPT-6.1-Sol", usual),
            model("gpt-6-sol", "GPT-6-Sol", usual),
            model("gpt-5.6-luna", "GPT-5.6-Luna", "low medium high"),
        ]
    }

    fn offer(models: &[EngineModelOption]) -> Offer<'_> {
        Offer {
            engine: "Engine",
            models,
            default_model: models.first().map(|model| model.id.as_str()),
            levels_guessed: false,
            takes_unlisted: false,
        }
    }

    #[track_caller]
    fn means(models: &[EngineModelOption], text: &str, id: &str) {
        let found = resolve_model(models, text).map(|model| model.id.as_str());
        assert_eq!(found, Ok(id), "{text}");
    }

    #[track_caller]
    fn several(models: &[EngineModelOption], text: &str, ids: &[&str]) {
        let Err(Miss::Several(found)) = resolve_model(models, text) else {
            panic!("{text} should fit several models");
        };
        let found: Vec<_> = found.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(found, ids, "{text}");
    }

    #[test]
    fn a_model_is_found_by_what_people_call_it() {
        let models = antigravity();
        for (text, id) in [
            ("gemini-4-neon", "gemini-4-neon"),
            ("Gemini-4-NEON", "gemini-4-neon"),
            ("Gemini Neon", "gemini-4-neon"),
            ("gemini 4 neon", "gemini-4-neon"),
            (" neon ", "gemini-4-neon"),
            ("Neon", "gemini-4-neon"),
            ("carbon", "gemini-4-carbon"),
            ("helium", "gemini-helium"),
            ("hydrogen", "gemini-4-hydrogen"),
            ("hydro", "gemini-4-hydrogen"),
            ("orchestrator neon", "gemini-pro-orchestrator-neon"),
            ("Orchestrator (Neon)", "gemini-pro-orchestrator-neon"),
            ("neon orchestrator", "gemini-pro-orchestrator-neon"),
            ("gemini orchestrator neon", "gemini-pro-orchestrator-neon"),
            ("orchestrator carbon", "gemini-pro-orchestrator"),
            ("gemini-pro-orchestrator", "gemini-pro-orchestrator"),
            ("opus", "claude-opus-5-5"),
            ("opus 5.5", "claude-opus-5-5"),
            ("claude sonnet", "claude-sonnet-5-5"),
        ] {
            means(&models, text, id);
        }
        several(
            &models,
            "orchestrator",
            &["gemini-pro-orchestrator-neon", "gemini-pro-orchestrator"],
        );
        for text in ["nonexistent-model", "opus 6", "on", "", " - "] {
            assert_eq!(resolve_model(&models, text), Err(Miss::Unknown), "{text}");
        }
    }

    #[test]
    fn an_alias_of_an_engine_comes_before_the_versions_it_stands_for() {
        let models = claude();
        for (text, id) in [
            ("opus", "opus"),
            ("Opus", "opus"),
            ("sonnet", "sonnet"),
            ("haiku", "haiku"),
            ("fable", "fable"),
            ("claude opus", "opus"),
            ("Opus 5.6", "opus"),
            ("claude-opus-5-6", "opus"),
            ("opus 5.5", "claude-opus-5-5"),
            ("claude opus 5.5", "claude-opus-5-5"),
            ("claude-opus-5", "claude-opus-5"),
            ("opus 5", "claude-opus-5"),
            ("haiku 4.5", "claude-haiku-4-5-20251001"),
        ] {
            means(&models, text, id);
        }
    }

    #[test]
    fn a_version_tells_models_of_one_name_apart() {
        let models = codex();
        for (text, id) in [
            ("gpt-6.2-sol", "gpt-6.2-sol"),
            ("GPT 6.2 Sol", "gpt-6.2-sol"),
            ("gpt6.2-sol", "gpt-6.2-sol"),
            ("6.2 sol", "gpt-6.2-sol"),
            ("sol 6.2", "gpt-6.2-sol"),
            ("gpt-6-sol", "gpt-6-sol"),
            ("6 sol", "gpt-6-sol"),
            ("terra", "gpt-6.1-terra"),
            ("luna", "gpt-5.6-luna"),
        ] {
            means(&models, text, id);
        }
        several(&models, "sol", &["gpt-6.2-sol", "gpt-6.1-sol", "gpt-6-sol"]);
        several(&models, "gpt-6.2", &["gpt-6.2-astra", "gpt-6.2-sol"]);
    }

    #[test]
    fn names_of_any_engine_are_read_the_same_way() {
        let models = [
            model("acme/fast-1", "Fast", ""),
            model("acme/deep-coder", "Deep Coder", ""),
            model("other/deep-coder", "Deep Coder", ""),
        ];
        means(&models, "fast", "acme/fast-1");
        means(&models, "acme/deep-coder", "acme/deep-coder");
        several(
            &models,
            "deep-coder",
            &["acme/deep-coder", "other/deep-coder"],
        );
        // One of a kind is not a vendor of anything.
        let models = [
            model("sonnet-5", "Sonnet 5", ""),
            model("sonnet-6", "Sonnet 6", ""),
        ];
        several(&models, "sonnet", &["sonnet-5", "sonnet-6"]);
        means(&models, "sonnet 6", "sonnet-6");
        assert_eq!(resolve_model(&[], "anything"), Err(Miss::Unknown));
    }

    #[test]
    fn efforts_are_read_in_any_spelling() {
        for (text, effort) in [
            ("xhigh", "xhigh"),
            ("XHigh", "xhigh"),
            ("x-high", "xhigh"),
            ("extra-high", "xhigh"),
            ("Extra High", "xhigh"),
            ("extra_high", "xhigh"),
            ("extra high effort", "xhigh"),
            ("Extra", "xhigh"),
            ("med", "medium"),
            ("HIGH", "high"),
            ("high reasoning effort", "high"),
            ("Ultra", "ultra"),
            ("deep-2", "deep-2"),
        ] {
            assert_eq!(effort_named(text), effort, "{text}");
        }
        // An engine's own spelling is what it gets.
        let levels = ["Low", "extra-high"].map(str::to_owned);
        assert_eq!(resolve_effort(&levels, "xhigh"), Some("extra-high"));
        assert_eq!(resolve_effort(&levels, "low"), Some("Low"));
        assert_eq!(resolve_effort(&levels, "medium"), None);
    }

    #[test]
    fn an_effort_may_follow_the_model() {
        let models = antigravity();
        let parse = |text: &str| {
            parse_model_and_effort(&models, text)
                .map(|(model, effort)| (model.id.clone(), effort.unwrap_or_default()))
        };
        let is = |id: &str, effort: &str| Ok((id.to_owned(), effort.to_owned()));
        for text in [
            "neon xhigh",
            "Neon XHIGH",
            "neon extra high",
            "neon x-high",
            "neon-xhigh",
            "gemini-4-neon:xhigh",
            "Gemini Neon (extra-high)",
            "neon with xhigh effort",
            "neon at extra high thinking",
            "neon, xhigh",
        ] {
            assert_eq!(parse(text), is("gemini-4-neon", "xhigh"), "{text}");
        }
        assert_eq!(
            parse("Orchestrator (Neon) high"),
            is("gemini-pro-orchestrator-neon", "high")
        );
        assert_eq!(parse("neon"), is("gemini-4-neon", ""));
        assert_eq!(parse("xhigh"), Err(Miss::Unknown));
        assert_eq!(parse("unheard-of high"), Err(Miss::Unknown));
        assert!(matches!(parse("orchestrator high"), Err(Miss::Several(_))));

        // A level only this engine has, and a model named like one.
        let models = codex();
        let found = parse_model_and_effort(&models, "gpt-6.3-astra persistent");
        assert_eq!(
            found.map(|(_, effort)| effort),
            Ok(Some("persistent".into()))
        );
        let models = [
            model("pro-high", "Pro (High)", ""),
            model("pro-low", "Pro (Low)", ""),
            model("pro", "Pro", "low high"),
        ];
        let found = parse_model_and_effort(&models, "pro high");
        assert_eq!(
            found.map(|(model, effort)| (model.id.as_str(), effort)),
            Ok(("pro-high", None))
        );
    }

    fn choice(model: &str, effort: &str) -> EngineChoice {
        EngineChoice::new(Some(model), Some(effort))
    }

    #[track_caller]
    fn settles(asked: &[EngineChoice], configured: &EngineChoice, model: &str, effort: &str) {
        let models = antigravity();
        let fit = settle(offer(&models), asked, configured).unwrap();
        assert_eq!(fit.model.as_deref().unwrap_or_default(), model);
        assert_eq!(fit.effort.as_deref().unwrap_or_default(), effort);
    }

    #[test]
    fn the_first_source_that_names_something_decides_it() {
        let none = EngineChoice::default();
        let set = choice("carbon", "high");
        settles(&[], &none, "", "");
        settles(std::slice::from_ref(&none), &set, "gemini-4-carbon", "high");
        settles(&[choice("helium", "low")], &set, "gemini-helium", "low");
        settles(&[choice("helium low", "")], &set, "gemini-helium", "low");
        // Both of a source's words come before a later source's.
        settles(
            &[choice("", "low"), choice("neon xhigh", "")],
            &set,
            "gemini-4-neon",
            "low",
        );
        settles(&[choice("neon", "")], &set, "gemini-4-neon", "high");
        // The engine's own can be asked for over a default.
        settles(&[choice("default", "default")], &set, "", "");
        settles(&[choice("", "default")], &set, "gemini-4-carbon", "");
    }

    #[test]
    fn an_effort_nobody_asked_for_with_this_model_gives_way() {
        let set = choice("neon", "xhigh");
        settles(&[choice("carbon", "")], &set, "gemini-4-carbon", "");
        settles(
            &[choice("orchestrator neon", "")],
            &set,
            "gemini-pro-orchestrator-neon",
            "",
        );
        settles(
            &[choice("carbon", ""), choice("neon", "xhigh")],
            &EngineChoice::default(),
            "gemini-4-carbon",
            "",
        );
        // A default that does not fit itself does not stand in the way.
        settles(&[], &choice("carbon", "xhigh"), "gemini-4-carbon", "");
    }

    #[test]
    fn an_effort_that_was_asked_for_is_never_dropped_silently() {
        let models = antigravity();
        let error = |asked: EngineChoice, set: EngineChoice| {
            settle(offer(&models), &[asked], &set)
                .unwrap_err()
                .to_string()
        };
        let none = EngineChoice::default();
        assert_eq!(
            error(choice("carbon", "xhigh"), none.clone()),
            "Gemini Carbon on Engine has no reasoning effort \"xhigh\". It takes: low, medium, \
             high."
        );
        assert_eq!(
            error(choice("carbon xhigh", ""), none.clone()),
            error(choice("carbon", "xhigh"), none.clone())
        );
        assert!(
            error(choice("orchestrator neon", "low"), none.clone())
                .starts_with("Orchestrator (Neon) on Engine has no reasoning effort to set")
        );
        // Also where the model is the configured or the engine's own one.
        assert!(error(choice("", "xhigh"), choice("carbon", "low")).contains("Gemini Carbon"));
        assert!(error(choice("", "max"), none.clone()).contains("Gemini Neon"));
        // Two efforts at once are one too many.
        assert!(error(choice("neon xhigh", "low"), none).contains("no model \"neon xhigh\""));
        settles(
            &[choice("neon xhigh", "x-high")],
            &choice("", ""),
            "gemini-4-neon",
            "xhigh",
        );
    }

    #[test]
    fn an_error_tells_what_can_be_had_instead() {
        let models = antigravity();
        let unknown = settle(
            offer(&models),
            &[choice("nonexistent-model", "")],
            &EngineChoice::default(),
        );
        let unknown = unknown.unwrap_err().to_string();
        assert!(
            unknown.starts_with(
                "Engine has no model \"nonexistent-model\". Its models: gemini-4-neon (Gemini \
                 Neon) [low, medium, high, xhigh], gemini-pro-orchestrator-neon (Orchestrator \
                 (Neon)), "
            ),
            "{unknown}"
        );
        let models = codex();
        let several = settle(
            offer(&models),
            &[choice("sol high", "")],
            &EngineChoice::default(),
        );
        let several = several.unwrap_err().to_string();
        assert!(
            several.contains("gpt-6.2-sol [low, medium, high, xhigh, max], gpt-6.1-sol ["),
            "{several}"
        );
        assert!(!several.contains("terra"), "{several}");
    }

    #[test]
    fn models_are_summed_up_by_their_levels() {
        assert_eq!(
            summary(&antigravity()),
            "gemini-4-neon, gemini-helium, gemini-4-hydrogen [low, medium, high, xhigh]; \
             gemini-pro-orchestrator-neon, gemini-pro-orchestrator (Orchestrator (Carbon)); \
             gemini-4-carbon, claude-opus-5-5, claude-sonnet-5-5 [low, medium, high]"
        );
        let claude = summary(&claude());
        assert!(
            claude.starts_with("opus (Opus 5.6), fable (Fable 5.2), "),
            "{claude}"
        );
        let many: Vec<_> = (0..30)
            .map(|number| model(&format!("m{number}"), "M", ""))
            .collect();
        assert!(summary(&many).ends_with("; and 18 more"));
        assert_eq!(summary(&[]), "");
    }

    #[test]
    fn an_effort_for_any_model_is_one_that_some_model_takes() {
        let models = antigravity();
        assert_eq!(any_effort(offer(&models), "Extra high").unwrap(), "xhigh");
        let error = any_effort(offer(&models), "max").unwrap_err().to_string();
        assert_eq!(
            error,
            "Engine has no reasoning effort \"max\". It takes: low, medium, high, xhigh."
        );
        assert_eq!(any_effort(offer(&[]), "max").unwrap(), "max");
    }

    #[test]
    fn what_an_engine_does_not_tell_is_left_for_it_to_judge() {
        let asked = [choice("some-model", "x-high")];
        let none = EngineChoice::default();
        let fit = settle(offer(&[]), &asked, &none).unwrap();
        assert_eq!(fit.model.as_deref(), Some("some-model"));
        assert_eq!(fit.effort.as_deref(), Some("xhigh"));

        // Models without any efforts: the engine may still take one.
        let models = [model("one", "One", ""), model("two", "Two", "")];
        let fit = settle(offer(&models), &[choice("two", "high")], &none).unwrap();
        assert_eq!(fit.effort.as_deref(), Some("high"));

        // Levels seen with another model say nothing of this one.
        let models = [model("one", "One", "low"), model("two", "Two", "low")];
        let guessing = Offer {
            levels_guessed: true,
            ..offer(&models)
        };
        assert!(settle(guessing, &[choice("two", "high")], &none).is_ok());
        assert!(settle(guessing, &[choice("one", "high")], &none).is_err());
        let error = settle(guessing, &[choice("three", "")], &none).unwrap_err();
        assert!(
            error.to_string().ends_with("Its models: one [low], two."),
            "{error}"
        );

        // So is any model where an engine takes more than it lists.
        let open = Offer {
            takes_unlisted: true,
            ..offer(&models)
        };
        let fit = settle(open, &[choice("local-model", "")], &none).unwrap();
        assert_eq!(fit.model.as_deref(), Some("local-model"));

        // So is a model that was settled on before.
        let kept = EngineChoice::kept(Some("gone-model"), None);
        let fit = settle(offer(&models), &[kept], &none).unwrap();
        assert_eq!(fit.model.as_deref(), Some("gone-model"));

        // A model a person set by hand, and asks for by the same name.
        let set = choice("hidden-model", "");
        for asked in [&[][..], &[choice("hidden-model", "high")]] {
            let fit = settle(offer(&models), asked, &set).unwrap();
            assert_eq!(fit.model.as_deref(), Some("hidden-model"));
        }
    }
}
