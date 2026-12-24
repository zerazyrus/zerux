//! A form an agent asks the user to fill in (`elicitation/create`), as the UI's questions, and
//! the answers back as the values its schema wants.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

#[derive(Debug)]
enum Kind {
    Text { may_be_empty: bool },
    Number { integer: bool },
    Flag,
    /// One of these values, by the label the user sees.
    Choice(Vec<(String, String)>),
    /// Several of them, at least and at most this many.
    Choices(Vec<(String, String)>, usize, usize),
}

#[derive(Debug)]
struct Field {
    id: String,
    kind: Kind,
    required: bool,
    /// The free-text field that takes an answer which is none of the choices.
    other: Option<String>,
}

#[derive(Debug)]
pub struct Form {
    fields: Vec<Field>,
    pub questions: Vec<Value>,
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// The label, description and value of each choice; None when one is not a plain text. Labels
/// that would look the same show their values.
fn choices(plain: &Value, titled: &Value) -> Option<Vec<(String, String, String)>> {
    let mut choices: Vec<(String, String, String)> = match (plain.as_array(), titled.as_array()) {
        (Some(values), _) => values.iter().map(|value| value.as_str().map(|v| (v.trim().to_owned(), v.trim().to_owned(), v.to_owned()))).collect::<Option<_>>()?,
        (_, Some(entries)) => {
            let choice = |entry: &Value| {
                let value = entry["const"].as_str()?;
                let label = text(&entry["title"]).unwrap_or_else(|| value.trim().to_owned());
                Some((label.clone(), text(&entry["description"]).unwrap_or(label), value.to_owned()))
            };
            entries.iter().map(choice).collect::<Option<_>>()?
        }
        _ => return None,
    };
    let mut counts = HashMap::new();
    choices.iter().for_each(|(label, ..)| *counts.entry(label.clone()).or_insert(0) += 1);
    if counts.contains_key("") || counts.values().any(|count| *count > 1) {
        for (label, description, value) in &mut choices {
            let quoted = json!(value).to_string();
            if description == label {
                *description = quoted.clone();
            }
            *label = quoted;
        }
    }
    (!choices.is_empty()).then_some(choices)
}

impl Form {
    /// The form of a `requestedSchema`; None when it holds a field the UI cannot ask.
    pub fn read(schema: &Value, message: &str) -> Option<Form> {
        let required = |id: &str| schema["required"].as_array().is_some_and(|all| all.iter().any(|name| name == id));
        let mut fields = Vec::new();
        let mut shown = Vec::new();
        for (id, property) in schema["properties"].as_object().into_iter().flatten() {
            if id.is_empty() || id.trim() != id {
                return None;
            }
            let pairs = |all: &[(String, String, String)]| all.iter().map(|(label, _, value)| (label.clone(), value.clone())).collect::<Vec<_>>();
            let (kind, options) = match property["type"].as_str()? {
                "string" if property["enum"].is_null() && property["oneOf"].is_null() => (Kind::Text { may_be_empty: property["minLength"].as_u64().unwrap_or(0) == 0 }, Vec::new()),
                "string" => {
                    let options = choices(&property["enum"], &property["oneOf"])?;
                    (Kind::Choice(pairs(&options)), options)
                }
                "array" => {
                    let options = choices(&property["items"]["enum"], &property["items"]["anyOf"])?;
                    let least = property["minItems"].as_u64().unwrap_or(0) as usize;
                    let most = property["maxItems"].as_u64().map_or(usize::MAX, |most| most as usize);
                    if most == 0 || least > most || least > options.len() {
                        return None;
                    }
                    (Kind::Choices(pairs(&options), least, most), options)
                }
                "boolean" => (Kind::Flag, [("true", "Yes"), ("false", "No")].map(|(value, says)| (value.to_owned(), says.to_owned(), value.to_owned())).to_vec()),
                kind @ ("number" | "integer") => (Kind::Number { integer: kind == "integer" }, Vec::new()),
                _ => return None,
            };
            fields.push(Field { id: id.clone(), kind, required: required(id), other: None });
            shown.push((property, options));
        }
        // An optional `<id>_other` text is where the free-text answer to the choice `<id>` goes.
        for index in 0..fields.len() {
            if !matches!(fields[index].kind, Kind::Choice(_)) || fields[index].required {
                continue;
            }
            let names = [format!("{}__other", fields[index].id), format!("{}_other", fields[index].id)];
            let other = names.into_iter().find(|name| fields.iter().any(|field| field.id == *name && !field.required && matches!(field.kind, Kind::Text { .. })));
            fields[index].other = other;
        }
        let folded: Vec<String> = fields.iter().filter_map(|field| field.other.clone()).collect();
        let mut questions = Vec::new();
        for (field, (property, options)) in fields.iter().zip(shown).filter(|(field, _)| !folded.contains(&field.id)) {
            let options: Vec<Value> = options.iter().map(|(label, description, _)| json!({ "label": label, "description": description })).collect();
            let mut question = json!({
                "id": field.id, "header": text(&property["title"]).unwrap_or_else(|| format!("Question {}", questions.len() + 1)),
                "question": text(&property["description"]).unwrap_or_else(|| message.to_owned()), "options": options,
            });
            if !matches!(field.kind, Kind::Text { .. } | Kind::Number { .. }) && field.other.is_none() {
                question["allowCustomAnswer"] = json!(false);
            }
            match field.kind {
                Kind::Choices(_, least, _) => {
                    question["multiSelect"] = json!(true);
                    if least > 1 {
                        question["minSelections"] = json!(least);
                    }
                    if least > 0 && field.required {
                        question["required"] = json!(true);
                    }
                }
                _ if !field.required => question["required"] = json!(false),
                _ => {}
            }
            questions.push(question);
        }
        (!questions.is_empty()).then_some(Form { fields, questions })
    }

    /// The agent's answer to the form; one that lacks a required field cancels it.
    pub fn respond(&self, answers: &Value) -> Value {
        let folded: Vec<&String> = self.fields.iter().filter_map(|field| field.other.as_ref()).collect();
        let mut content = Map::new();
        for field in self.fields.iter().filter(|field| !folded.contains(&&field.id)) {
            let answer = &answers[&field.id];
            if let Some(value) = typed(&field.kind, answer) {
                content.insert(field.id.clone(), value);
            } else if let (Some(other), Some(said)) = (&field.other, text(answer)) {
                content.insert(other.clone(), json!(said));
            } else if field.required {
                return json!({ "action": "cancel" });
            }
        }
        json!({ "action": "accept", "content": content })
    }
}

fn typed(kind: &Kind, answer: &Value) -> Option<Value> {
    // A label names its value; the UI may also send the value itself.
    let pick = |choices: &[(String, String)], said: &Value| {
        let said = said.as_str()?;
        choices.iter().find(|(label, _)| label == said).or_else(|| choices.iter().find(|(_, value)| value == said)).map(|(_, value)| json!(value))
    };
    match kind {
        Kind::Text { may_be_empty } => answer.as_str().filter(|text| *may_be_empty || !text.is_empty()).map(|text| json!(text)),
        Kind::Flag => answer.as_bool().or_else(|| answer.as_str()?.parse().ok()).map(|flag| json!(flag)),
        Kind::Number { integer: true } => answer.as_i64().or_else(|| answer.as_str()?.trim().parse().ok()).map(|number| json!(number)),
        Kind::Number { integer: false } => answer.as_f64().or_else(|| answer.as_str()?.trim().parse().ok()).filter(|number| number.is_finite()).map(|number| json!(number)),
        Kind::Choice(choices) => pick(choices, answer),
        Kind::Choices(choices, least, most) => {
            let said = answer.as_array()?;
            let mut picked: Vec<Value> = Vec::new();
            for value in said.iter().filter_map(|said| pick(choices, said)) {
                if !picked.contains(&value) {
                    picked.push(value);
                }
            }
            // Only unknown choices is not the same as choosing none.
            (picked.len() >= *least && picked.len() <= *most && (said.is_empty() || !picked.is_empty())).then(|| json!(picked))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_go_back_as_the_schema_types_them() {
        let schema = json!({ "required": ["count", "size"], "properties": {
            "count": { "type": "integer" }, "sure": { "type": "boolean" }, "tags": { "type": "array", "items": { "type": "string", "enum": ["a", "b"] } },
            "size": { "type": "string", "oneOf": [{ "const": "s", "title": "Small" }, { "const": "l", "title": "Large" }] },
        } });
        let form = Form::read(&schema, "Tell me").unwrap();
        assert_eq!(form.questions.len(), 4);
        assert_eq!(form.questions[0]["question"], "Tell me");
        let answer = form.respond(&json!({ "count": " 3 ", "sure": "true", "tags": ["b", "b"], "size": "Large" }));
        assert_eq!(answer, json!({ "action": "accept", "content": { "count": 3, "sure": true, "tags": ["b"], "size": "l" } }));
        assert_eq!(form.respond(&json!({ "count": "many", "size": "Small" })), json!({ "action": "cancel" }));
    }

    #[test]
    fn a_text_beside_a_choice_takes_its_other_answer() {
        let schema = json!({ "properties": { "db": { "type": "string", "enum": ["sqlite"] }, "db_other": { "type": "string" } } });
        let form = Form::read(&schema, "Which?").unwrap();
        assert_eq!((form.questions.len(), form.questions[0].get("allowCustomAnswer")), (1, None));
        assert_eq!(form.respond(&json!({ "db": "postgres" }))["content"], json!({ "db_other": "postgres" }));
        assert_eq!(form.respond(&json!({ "db": "sqlite" }))["content"], json!({ "db": "sqlite" }));
    }

    #[test]
    fn a_field_the_ui_cannot_ask_refuses_the_form() {
        assert!(Form::read(&json!({ "properties": { "x": { "type": "object" } } }), "").is_none());
        assert!(Form::read(&json!({}), "").is_none());
    }
}
