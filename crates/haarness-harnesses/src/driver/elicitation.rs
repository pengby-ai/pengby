//! Forms MCP servers ask people to fill in, as questions.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::{Question, QuestionOption};

const YES: &str = "Yes";
const NO: &str = "No";

/// One question for each field of `schema`, in its order.
pub(super) fn questions(schema: &Value) -> Vec<Question> {
    let required = |name: &str| {
        schema["required"]
            .as_array()
            .is_some_and(|all| all.iter().any(|field| field == name))
    };
    let fields = schema["properties"].as_object().into_iter().flatten();
    fields
        .map(|(name, field)| {
            let title = field["title"].as_str().unwrap_or(name);
            let mut text = field["description"].as_str().unwrap_or(title).to_owned();
            if !required(name) {
                text.push_str(" (optional)");
            }
            let options = if field["type"] == "boolean" {
                [YES, NO]
                    .map(|label| (label.to_owned(), json!(null)))
                    .into()
            } else {
                choices(field)
            };
            Question {
                id: name.clone(),
                header: title.to_owned(),
                text,
                free_text: options.is_empty(),
                options: options
                    .into_iter()
                    .map(|(label, _)| QuestionOption {
                        label,
                        description: String::new(),
                    })
                    .collect(),
                multiple: field["type"] == "array",
                secret: field["format"] == "password",
            }
        })
        .collect()
}

/// The answers as the values `schema` wants. None when one it needs is
/// missing or is not of its kind.
pub(super) fn content(schema: &Value, answers: &BTreeMap<String, Vec<String>>) -> Option<Value> {
    let mut content = Map::new();
    for (name, field) in schema["properties"].as_object().into_iter().flatten() {
        let given: Vec<_> = answers
            .get(name)
            .into_iter()
            .flatten()
            .filter(|answer| !answer.trim().is_empty())
            .collect();
        let Some(first) = given.first() else {
            let required = schema["required"]
                .as_array()
                .is_some_and(|all| all.iter().any(|field| field == name.as_str()));
            if required {
                return None;
            }
            continue;
        };
        let value_of = |label: &str| {
            choices(field)
                .into_iter()
                .find(|(shown, _)| shown == label)
                .map_or_else(|| json!(label), |(_, value)| value)
        };
        let value = match field["type"].as_str() {
            Some("boolean") => json!(first.as_str() == YES),
            Some("integer") => json!(first.trim().parse::<i64>().ok()?),
            Some("number") => json!(first.trim().parse::<f64>().ok()?),
            Some("array") => given.iter().map(|answer| value_of(answer)).collect(),
            _ => value_of(first),
        };
        content.insert(name.clone(), value);
    }
    Some(Value::Object(content))
}

/// A field's choices: what to show, and the value each stands for.
fn choices(field: &Value) -> Vec<(String, Value)> {
    let field = if field["type"] == "array" {
        &field["items"]
    } else {
        field
    };
    if let Some(titled) = field["oneOf"]
        .as_array()
        .or_else(|| field["anyOf"].as_array())
    {
        return titled
            .iter()
            .filter_map(|choice| {
                let value = choice["const"].as_str()?;
                Some((
                    choice["title"].as_str().unwrap_or(value).to_owned(),
                    json!(value),
                ))
            })
            .collect();
    }
    let names = &field["enumNames"];
    field["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, value)| {
            let text = value.as_str()?;
            Some((
                names[index].as_str().unwrap_or(text).to_owned(),
                value.clone(),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Value {
        json!({
            "type": "object",
            "required": ["size", "count"],
            "properties": {
                "size": {"type": "string", "title": "Size", "enum": ["s", "l"],
                         "enumNames": ["Small", "Large"]},
                "count": {"type": "integer", "description": "How many?"},
                "gift": {"type": "boolean"},
                "tags": {"type": "array", "items": {"anyOf": [
                    {"const": "a", "title": "First"}, {"const": "b", "title": "Second"}]}}
            }
        })
    }

    #[test]
    fn a_form_becomes_questions_and_its_answers_the_forms_values() {
        let asked = questions(&schema());
        assert_eq!(asked.len(), 4);
        assert_eq!(asked[0].options[1].label, "Large");
        assert!(!asked[0].free_text && asked[1].free_text);
        assert_eq!(asked[1].text, "How many?");
        assert_eq!(asked[2].text, "gift (optional)");
        assert!(asked[3].multiple);
        let answers = BTreeMap::from([
            ("size".to_owned(), vec!["Large".to_owned()]),
            ("count".to_owned(), vec![" 3 ".to_owned()]),
            ("gift".to_owned(), vec!["No".to_owned()]),
            (
                "tags".to_owned(),
                vec!["First".to_owned(), "Second".to_owned()],
            ),
        ]);
        assert_eq!(
            content(&schema(), &answers),
            Some(json!({"size": "l", "count": 3, "gift": false, "tags": ["a", "b"]}))
        );
    }

    #[test]
    fn answers_a_form_cannot_take_are_no_answer() {
        let answers = |count: &str| {
            BTreeMap::from([
                ("size".to_owned(), vec!["Small".to_owned()]),
                ("count".to_owned(), vec![count.to_owned()]),
            ])
        };
        assert!(content(&schema(), &answers("many")).is_none());
        assert!(content(&schema(), &answers("")).is_none());
        assert_eq!(
            content(&schema(), &answers("1")),
            Some(json!({"size": "s", "count": 1}))
        );
        assert_eq!(
            content(&json!({"properties": {}}), &answers("1")),
            Some(json!({}))
        );
    }
}
