//! Putting Gemini's streamed function calls back together.
//!
//! Asked to, Gemini 3 and later send a call's arguments while they are being
//! written: the call's name first, then pieces, each a value and the place it
//! belongs at, with a long string spread over several of them. What marks the
//! end of a call varies: a chunk that no longer says more is coming, an empty
//! chunk after it, or nothing but the next call or the end of the reply when
//! the last thing written was a string. [`CallAssembler`] keeps the one call
//! being written and hands it out once, at the first of those signs.

use std::{
    collections::HashSet,
    sync::{LazyLock, Mutex, PoisonError},
};

use serde_json::{Map, Value, json};

/// The endpoints and models that turned streamed arguments down, or sent some
/// that could not be read. They are not asked again until Pengby restarts.
static WHOLE_CALLS_ONLY: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(Mutex::default);

/// Whether to ask `model` for a call's arguments while it writes them. Gemini
/// 3.1 Flash-Lite is the one model since Gemini 3 that cannot send them.
pub(crate) fn streams_arguments(base_url: &str, model: &str) -> bool {
    let name = model.rsplit('/').next().unwrap_or(model);
    crate::gemini::gemini_version(name).is_some_and(|(generation, _)| generation >= 3)
        && !name.starts_with("gemini-3.1-flash-lite")
        && !WHOLE_CALLS_ONLY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(base_url.to_owned(), model.to_owned()))
}

/// Ask `model` at `base_url` for whole calls from now on.
pub(crate) fn ask_for_whole_calls(base_url: &str, model: &str) {
    WHOLE_CALLS_ONLY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert((base_url.to_owned(), model.to_owned()));
}

/// Whether a 400 with `body` is about something else than the request's
/// fields, by Google's own marks: the region or the account (a status other
/// than the one for a bad field), the key, or the length of the request. Any
/// other may be about streamed arguments, which a gateway can refuse in any
/// words.
pub(crate) fn names_another_reason(body: &str) -> bool {
    let answer: Value = serde_json::from_str(body).unwrap_or_default();
    // Some endpoints wrap the error in a list of one.
    let error = answer.get(0).unwrap_or(&answer).get("error");
    let Some(error) = error else {
        return false;
    };
    error["status"]
        .as_str()
        .is_some_and(|status| status != "INVALID_ARGUMENT")
        || error["details"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|detail| detail["reason"] == "API_KEY_INVALID")
        || error["message"]
            .as_str()
            .is_some_and(|message| message.to_ascii_lowercase().contains("token count"))
}

/// The request's setting for streamed arguments, next to any mode it sets.
pub(crate) fn set_streamed_arguments(body: &mut Value, on: bool) {
    if on {
        body["toolConfig"]["functionCallingConfig"]["streamFunctionCallArguments"] = json!(true);
        return;
    }
    let Some(config) = body
        .pointer_mut("/toolConfig/functionCallingConfig")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    config.remove("streamFunctionCallArguments");
    if config.is_empty()
        && let Some(body) = body.as_object_mut()
    {
        body.remove("toolConfig");
    }
}

/// A call whose arguments are all in.
#[derive(Debug, PartialEq)]
pub(crate) struct FunctionCall {
    pub id: Option<String>,
    pub name: String,
    pub arguments: Value,
    pub signature: Option<Value>,
}

/// What a chunk of a reply added.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Progress {
    /// The model started writing a call that is not finished yet.
    pub started: bool,
    pub finished: Vec<FunctionCall>,
}

struct OpenCall {
    call: FunctionCall,
    /// The last chunk did not announce more. The call is kept until the reply
    /// moves on, since an empty closing chunk may still follow.
    ended: bool,
}

#[derive(Default)]
pub(crate) struct CallAssembler {
    open: Option<OpenCall>,
}

impl CallAssembler {
    /// Read one `functionCall` and the thought signature sent with it. An
    /// error says why its pieces cannot be put together; the call they belong
    /// to must not run.
    pub(crate) fn chunk(
        &mut self,
        chunk: &Value,
        signature: Option<&Value>,
    ) -> Result<Progress, String> {
        let mut progress = Progress::default();
        let name = chunk["name"].as_str().filter(|name| !name.is_empty());
        let id = chunk["id"].as_str().filter(|id| !id.is_empty());
        let pieces = chunk["partialArgs"].as_array();
        let whole = chunk.get("args").filter(|args| !args.is_null());
        let more = chunk["willContinue"].as_bool().unwrap_or(false);

        let same_call = self
            .open
            .as_ref()
            .is_some_and(|open| id.is_some() && open.call.id.as_deref() == id);
        if let Some(name) = name
            && !same_call
        {
            progress.finished.extend(self.take());
            let call = FunctionCall {
                id: id.map(str::to_owned),
                name: name.to_owned(),
                arguments: whole.cloned().unwrap_or(Value::Null),
                signature: signature.cloned(),
            };
            if whole.is_some() && pieces.is_none() && !more {
                progress.finished.push(call);
                return Ok(progress);
            }
            progress.started = more || pieces.is_some();
            self.open = Some(OpenCall { call, ended: false });
        } else if let Some(open) = &mut self.open {
            if let (Some(known), Some(id)) = (&open.call.id, id)
                && known != id
            {
                return Err("a piece of one function call arrived inside another".into());
            }
            if open.call.id.is_none() {
                open.call.id = id.map(str::to_owned);
            }
            if open.call.signature.is_none() {
                open.call.signature = signature.cloned();
            }
            if let Some(whole) = whole {
                let (Some(whole), Some(arguments)) =
                    (whole.as_object(), object(&mut open.call.arguments))
                else {
                    return Err("a function call's arguments are not an object".into());
                };
                arguments.extend(whole.clone());
            }
        } else if pieces.is_some_and(|pieces| !pieces.is_empty()) {
            return Err("arguments arrived for a function call that never started".into());
        } else {
            // The end of a call that is already out.
            return Ok(progress);
        }

        let Some(open) = &mut self.open else {
            return Ok(progress);
        };
        let mut unfinished_text = false;
        for piece in pieces.into_iter().flatten() {
            write_piece(&mut open.call.arguments, piece)?;
            unfinished_text = piece["willContinue"].as_bool().unwrap_or(false);
        }
        if more || pieces.is_some() {
            // A call that streams has an object, even one that takes nothing.
            object(&mut open.call.arguments);
        }
        open.ended = !more && !unfinished_text;
        // The empty chunk that closes a call.
        if open.ended && name.is_none() && pieces.is_none() && whole.is_none() {
            progress.finished.extend(self.take());
        }
        Ok(progress)
    }

    /// The reply went on to something else: a call waiting only for its
    /// closing chunk is finished.
    pub(crate) fn moved_on(&mut self) -> Option<FunctionCall> {
        self.open.as_ref()?.ended.then(|| self.take()).flatten()
    }

    /// The reply ended. Where the model stopped by itself (`complete`), a call
    /// whose last chunk still announced more is whole too: Gemini may say
    /// nothing after a call's last string. In a reply that was cut, only a
    /// call that had ended is.
    pub(crate) fn reply_ended(&mut self, complete: bool) -> Option<FunctionCall> {
        let call = self.moved_on();
        if call.is_some() {
            return call;
        }
        let left = self.take();
        if complete { left } else { None }
    }

    fn take(&mut self) -> Option<FunctionCall> {
        self.open.take().map(|open| open.call)
    }
}

/// `value` as an object, made one if nothing is there yet.
fn object(value: &mut Value) -> Option<&mut Map<String, Value>> {
    if value.is_null() {
        *value = json!({});
    }
    value.as_object_mut()
}

/// One step of a piece's path.
#[derive(Debug, PartialEq)]
enum Step {
    Key(String),
    Index(usize),
}

/// The steps of a path such as `$.edits[0].text` or `$['my key'][2]`.
fn steps(path: &str) -> Option<Vec<Step>> {
    let mut rest = path.strip_prefix('$')?;
    let mut steps = Vec::new();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            if end == 0 {
                return None;
            }
            steps.push(Step::Key(after[..end].to_owned()));
            rest = &after[end..];
            continue;
        }
        let after = rest.strip_prefix('[')?;
        if let Some(quote) = after
            .chars()
            .next()
            .filter(|mark| matches!(mark, '\'' | '"'))
        {
            let mut key = String::new();
            let mut characters = after.char_indices().skip(1);
            let end = loop {
                match characters.next()? {
                    (_, '\\') => key.push(characters.next()?.1),
                    (at, mark) if mark == quote => break at + 1,
                    (_, character) => key.push(character),
                }
            };
            steps.push(Step::Key(key));
            rest = after[end..].strip_prefix(']')?;
        } else {
            let end = after.find(']')?;
            steps.push(Step::Index(after[..end].parse().ok()?));
            rest = &after[end + 1..];
        }
    }
    (!steps.is_empty()).then_some(steps)
}

/// Write one piece into a call's arguments: text goes on after the text
/// already at its place, anything else takes the place.
fn write_piece(arguments: &mut Value, piece: &Value) -> Result<(), String> {
    // A path holds argument names, never what the model wrote into them.
    let path = piece["jsonPath"].as_str().unwrap_or_default();
    let unreadable = || format!("a piece of a function call has no readable place: {path:?}");
    let mut place = &mut *arguments;
    let mut new = false;
    for step in steps(path).ok_or_else(unreadable)? {
        match step {
            Step::Key(key) => {
                let fields = object(place).ok_or_else(unreadable)?;
                new = !fields.contains_key(&key);
                place = fields.entry(key).or_insert(Value::Null);
            }
            Step::Index(index) => {
                if place.is_null() {
                    *place = json!([]);
                }
                let items = place.as_array_mut().ok_or_else(unreadable)?;
                // Pieces come in order, so a gap means one was missed.
                if index > items.len() {
                    return Err(unreadable());
                }
                new = index == items.len();
                if new {
                    items.push(Value::Null);
                }
                place = &mut items[index];
            }
        }
    }
    if let Some(text) = piece.get("stringValue").and_then(Value::as_str) {
        match place {
            Value::String(written) => written.push_str(text),
            place => *place = json!(text),
        }
    } else if let Some(number) = piece.get("numberValue").filter(|value| value.is_number()) {
        *place = whole_number(number);
    } else if let Some(flag) = piece.get("boolValue").and_then(Value::as_bool) {
        *place = json!(flag);
    } else if piece.get("nullValue").is_some() {
        *place = Value::Null;
    } else if new {
        // Only text comes in parts, so one that is to go on starts empty.
        // Anything else without a value could be an empty list as well as
        // empty text, and guessing would run a call the model did not make.
        if !piece["willContinue"].as_bool().unwrap_or(false) {
            return Err(format!(
                "a piece of a function call came without its value: {path:?}"
            ));
        }
        *place = json!("");
    }
    Ok(())
}

/// Gemini writes every number as a float. One without a fraction is written
/// as the integer it is, which tools that count lines or milliseconds need.
fn whole_number(number: &Value) -> Value {
    /// Above this a float no longer holds every integer.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match number.as_f64() {
        Some(float) if number.is_f64() && float.fract() == 0.0 && float.abs() <= EXACT => {
            #[allow(clippy::cast_possible_truncation)]
            let whole = float as i64;
            json!(whole)
        }
        _ => number.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, arguments: Value) -> FunctionCall {
        FunctionCall {
            id: None,
            name: name.into(),
            arguments,
            signature: None,
        }
    }

    /// Every call the chunks make, ending with a reply that stopped by itself.
    fn read(chunks: &[Value]) -> Vec<FunctionCall> {
        let mut calls = CallAssembler::default();
        let mut finished = Vec::new();
        for chunk in chunks {
            finished.extend(calls.chunk(chunk, None).unwrap().finished);
        }
        finished.extend(calls.reply_ended(true));
        assert!(calls.reply_ended(true).is_none(), "a call came out twice");
        finished
    }

    #[test]
    fn only_a_refusal_that_may_be_about_the_fields_is_asked_about_again() {
        for (body, another) in [
            (
                json!({"error":{"status":"FAILED_PRECONDITION","message":"User location"}}),
                true,
            ),
            (
                json!([{"error":{"status":"FAILED_PRECONDITION","message":"Billing"}}]),
                true,
            ),
            (
                json!({"error":{"status":"INVALID_ARGUMENT","message":"API key not valid.",
                "details":[{"reason":"API_KEY_INVALID"}]}}),
                true,
            ),
            (
                json!({"error":{"status":"INVALID_ARGUMENT",
                "message":"The input token count (2000000) exceeds the maximum"}}),
                true,
            ),
            (
                json!({"error":{"status":"INVALID_ARGUMENT",
                "message":"Unknown name \"streamFunctionCallArguments\""}}),
                false,
            ),
            (json!({"error":{"message":"unsupported field"}}), false),
            (json!({"error":"bad request"}), false),
            (json!({"detail":"nope"}), false),
        ] {
            assert_eq!(names_another_reason(&body.to_string()), another, "{body}");
        }
        for body in ["", "<html>400</html>"] {
            assert!(!names_another_reason(body), "{body}");
        }
    }

    #[test]
    fn text_split_over_chunks_is_joined_in_order() {
        assert_eq!(
            read(&[
                json!({"name":"write","willContinue":true}),
                json!({"partialArgs":[{"jsonPath":"$.path","stringValue":"notes","willContinue":true}],"willContinue":true}),
                json!({"partialArgs":[
                    {"jsonPath":"$.path","stringValue":".md"},
                    {"jsonPath":"$.content","stringValue":"# Títle\n","willContinue":true}
                ],"willContinue":true}),
                json!({"partialArgs":[{"jsonPath":"$.content","stringValue":"\"quoted\" 🙂","willContinue":true}],"willContinue":true}),
                json!({"partialArgs":[{"jsonPath":"$.content","stringValue":""}],"willContinue":true}),
                json!({}),
            ]),
            [call(
                "write",
                json!({"path":"notes.md","content":"# Títle\n\"quoted\" 🙂"})
            )]
        );
    }

    #[test]
    fn nested_objects_and_lists_are_built_from_their_paths() {
        assert_eq!(
            read(&[
                json!({"name":"edit","willContinue":true,"partialArgs":[
                    {"jsonPath":"$.edits[0].old","stringValue":"a"},
                    {"jsonPath":"$.edits[0].new","stringValue":"b","willContinue":true}
                ]}),
                json!({"willContinue":true,"partialArgs":[
                    {"jsonPath":"$.edits[0].new","stringValue":"c"},
                    {"jsonPath":"$.edits[1]['old']","stringValue":"d"},
                    {"jsonPath":"$.edits[1][\"new.name\"]","nullValue":"NULL_VALUE"},
                    {"jsonPath":"$.options.depth.limit","numberValue":3.0},
                    {"jsonPath":"$.options.ratio","numberValue":0.5},
                    {"jsonPath":"$.options.all","boolValue":false},
                    {"jsonPath":"$.grid[0][0]","numberValue":1},
                    {"jsonPath":"$.grid[0][1]","numberValue":-2.0}
                ]}),
                json!({}),
            ]),
            [call(
                "edit",
                json!({
                    "edits":[{"old":"a","new":"bc"},{"old":"d","new.name":null}],
                    "options":{"depth":{"limit":3},"ratio":0.5,"all":false},
                    "grid":[[1,-2]]
                })
            )]
        );
    }

    /// The end of a call that finishes with a string comes in several forms,
    /// and each gives the call exactly once.
    #[test]
    fn a_call_that_ends_right_after_its_last_text_comes_out_once() {
        let whole = call("read", json!({"path":"a.txt"}));
        let start = json!({"name":"read","willContinue":true});
        let text = |more_text: bool, more: bool| json!({"partialArgs":[{"jsonPath":"$.path","stringValue":"a.txt","willContinue":more_text}],"willContinue":more});
        for ending in [
            // Nothing after the last text, whatever it announced.
            vec![text(true, true)],
            vec![text(false, true)],
            vec![text(true, false)],
            // The chunk with the last text ends the call.
            vec![text(false, false)],
            // An empty chunk ends it, after text that did or did not.
            vec![text(true, true), json!({})],
            vec![text(false, false), json!({})],
            vec![text(false, false), json!({"willContinue":false})],
            // The text is closed by an empty piece, with or without a value.
            vec![
                text(true, true),
                json!({"partialArgs":[{"jsonPath":"$.path"}],"willContinue":true}),
                json!({}),
            ],
            vec![
                text(true, true),
                json!({"partialArgs":[{"jsonPath":"$.path","stringValue":""}]}),
            ],
            // Two closing chunks.
            vec![text(false, false), json!({}), json!({})],
        ] {
            let mut chunks = vec![start.clone()];
            chunks.extend(ending);
            assert_eq!(
                read(&chunks),
                [call("read", json!({"path":"a.txt"}))],
                "{chunks:?}"
            );
            // The next call neither loses this one nor repeats it.
            chunks.push(json!({"name":"list","args":{"path":"."}}));
            assert_eq!(
                read(&chunks),
                [
                    call("read", whole.arguments.clone()),
                    call("list", json!({"path":"."}))
                ],
                "{chunks:?}"
            );
        }
    }

    #[test]
    fn calls_written_one_after_another_stay_apart() {
        let city = |city: &str| json!({"partialArgs":[{"jsonPath":"$.city","stringValue":city,"willContinue":true}],"willContinue":true});
        let start = json!({"name":"weather","willContinue":true});
        let expected = [
            call("weather", json!({"city":"New Delhi"})),
            call("weather", json!({"city":"San Francisco"})),
        ];
        assert_eq!(
            read(&[
                start.clone(),
                city("New "),
                city("Delhi"),
                json!({}),
                start.clone(),
                city("San Francisco"),
                json!({}),
            ]),
            expected
        );
        // Without the closing chunks, the next name ends the call before it.
        assert_eq!(
            read(&[
                start.clone(),
                city("New Delhi"),
                start,
                city("San Francisco")
            ]),
            expected
        );
    }

    #[test]
    fn a_repeated_id_goes_on_with_its_call() {
        let mut calls = CallAssembler::default();
        let chunk = |text: &str| json!({"id":"c1","name":"read","partialArgs":[{"jsonPath":"$.path","stringValue":text}],"willContinue":true});
        assert!(calls.chunk(&chunk("a."), None).unwrap().started);
        let second = calls.chunk(&chunk("txt"), Some(&json!("sig"))).unwrap();
        assert_eq!(second, Progress::default());
        assert_eq!(
            calls.reply_ended(true),
            Some(FunctionCall {
                id: Some("c1".into()),
                name: "read".into(),
                arguments: json!({"path":"a.txt"}),
                signature: Some(json!("sig")),
            })
        );
    }

    #[test]
    fn whole_calls_come_out_at_once_and_as_they_are() {
        let mut calls = CallAssembler::default();
        let progress = calls
            .chunk(
                &json!({"id":"c1","name":"read","args":{"limit":2.0}}),
                Some(&json!("sig")),
            )
            .unwrap();
        assert_eq!(
            progress,
            Progress {
                started: false,
                finished: vec![FunctionCall {
                    id: Some("c1".into()),
                    name: "read".into(),
                    arguments: json!({"limit":2.0}),
                    signature: Some(json!("sig")),
                }],
            }
        );
        assert!(calls.reply_ended(true).is_none());
        // One that takes nothing waits for what follows it, and keeps saying
        // that no arguments were sent.
        assert_eq!(
            read(&[json!({"name":"status"})]),
            [call("status", Value::Null)]
        );
        // Streamed, it has none either way.
        assert_eq!(
            read(&[json!({"name":"status","willContinue":true}), json!({})]),
            [call("status", json!({}))]
        );
    }

    #[test]
    fn a_cut_reply_keeps_only_the_call_that_had_ended() {
        let start = json!({"name":"write","willContinue":true});
        let mut cut = CallAssembler::default();
        cut.chunk(&start, None).unwrap();
        cut.chunk(
            &json!({"partialArgs":[{"jsonPath":"$.content","stringValue":"half","willContinue":true}],"willContinue":true}),
            None,
        )
        .unwrap();
        assert!(cut.moved_on().is_none());
        assert!(cut.reply_ended(false).is_none());
        assert!(cut.reply_ended(true).is_none(), "the cut call came back");

        let mut ended = CallAssembler::default();
        ended.chunk(&start, None).unwrap();
        ended
            .chunk(
                &json!({"partialArgs":[{"jsonPath":"$.content","stringValue":"all"}]}),
                None,
            )
            .unwrap();
        assert_eq!(
            ended.reply_ended(false),
            Some(call("write", json!({"content":"all"})))
        );
    }

    #[test]
    fn pieces_that_do_not_fit_together_are_refused() {
        let start = json!({"name":"edit","willContinue":true,"partialArgs":[{"jsonPath":"$.path","stringValue":"a"}]});
        for (piece, why) in [
            (json!({"jsonPath":"$.edits[1]","stringValue":"x"}), "a gap"),
            (
                json!({"jsonPath":"$.path.inner","stringValue":"x"}),
                "inside text",
            ),
            (
                json!({"jsonPath":"$.path[0]","stringValue":"x"}),
                "a list in text",
            ),
            (json!({"jsonPath":"path","stringValue":"x"}), "no root"),
            (json!({"jsonPath":"$","stringValue":"x"}), "the root itself"),
            (
                json!({"jsonPath":"$..x","stringValue":"x"}),
                "an empty name",
            ),
            (
                json!({"jsonPath":"$['x","stringValue":"x"}),
                "an open quote",
            ),
            (json!({"jsonPath":"$[*]","stringValue":"x"}), "a wildcard"),
            (json!({"stringValue":"x"}), "no path"),
            (json!({"jsonPath":"$.edits"}), "no value"),
        ] {
            let mut calls = CallAssembler::default();
            calls.chunk(&start, None).unwrap();
            assert!(
                calls
                    .chunk(&json!({"partialArgs":[piece],"willContinue":true}), None)
                    .is_err(),
                "{why}"
            );
        }
        let piece = json!({"partialArgs":[{"jsonPath":"$.path","stringValue":"a"}]});
        assert!(CallAssembler::default().chunk(&piece, None).is_err());
        let mut calls = CallAssembler::default();
        calls
            .chunk(&json!({"id":"c1","name":"read","willContinue":true}), None)
            .unwrap();
        let mut other = piece;
        other["id"] = json!("c2");
        assert!(calls.chunk(&other, None).is_err());
    }

    #[test]
    fn only_models_that_can_stream_arguments_are_asked_to() {
        let base = "https://streams.example";
        for model in [
            "gemini-3-pro-preview",
            "gemini-3.8-flash",
            "gemini-4-argon",
            "gemini-helium",
            "models/gemini-3.5-flash-lite",
        ] {
            assert!(streams_arguments(base, model), "{model}");
        }
        for model in [
            "gemini-2.5-pro",
            "gemini-2.0-flash",
            "gemini-3.1-flash-lite",
            "gemini-3.1-flash-lite-preview",
            "gemini-flash-latest",
            "gemma-4-31b-it",
        ] {
            assert!(!streams_arguments(base, model), "{model}");
        }
        ask_for_whole_calls(base, "gemini-3.8-flash");
        assert!(!streams_arguments(base, "gemini-3.8-flash"));
        assert!(streams_arguments(
            "https://other.example",
            "gemini-3.8-flash"
        ));
    }

    #[test]
    fn the_setting_leaves_the_rest_of_the_request_as_it_was() {
        for before in [
            json!({"contents":[]}),
            json!({"contents":[],"toolConfig":{"functionCallingConfig":{"mode":"ANY"}}}),
        ] {
            let mut body = before.clone();
            set_streamed_arguments(&mut body, true);
            assert_eq!(
                body["toolConfig"]["functionCallingConfig"]["streamFunctionCallArguments"],
                true
            );
            set_streamed_arguments(&mut body, false);
            assert_eq!(body, before);
        }
    }
}
