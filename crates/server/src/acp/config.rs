//! What a session lets the user set: its models, modes and options, as the agent advertises
//! them and as the UI shows them.

use std::collections::HashSet;

use serde_json::{Value, json};

/// The option id the session's modes go by, for agents that keep them apart from options.
pub const MODE_OPTION: &str = "_zerux/session-mode";
/// An empty choice: the UI needs a name for it.
const EMPTY_CHOICE: &str = "_zerux/empty";
/// The model of an agent that lists none, or that the agent picks itself.
/// The mode of agents that review their own work, like Antigravity.
const AUTO_MODE: &str = "auto";
pub const DEFAULT_MODEL: &str = "default";

const MAX_DESCRIPTORS: usize = 16;
const MAX_CHOICES: usize = 64;
const MAX_TEXT: usize = 256;
const MAX_ID: usize = 128;
const MAX_NAME: usize = 160;
pub const MAX_DESCRIPTION: usize = 1_024;

/// The first `max` characters of `text`, unless it is blank.
pub fn bounded(text: &Value, max: usize) -> Option<String> {
    let text: String = text.as_str()?.trim().chars().take(max).collect();
    let text = text.trim_end();
    (!text.is_empty()).then(|| text.to_owned())
}

/// An id the agent must get back as it was: one that does not fit is left out, never cut.
pub fn opaque(id: &Value, max: usize) -> Option<&str> {
    id.as_str().filter(|id| !id.is_empty() && id.trim() == *id && id.chars().count() <= max)
}

/// A web address the user may be sent to.
pub fn web_url(url: &Value) -> Option<&str> {
    let url = url.as_str().filter(|url| url.len() <= 2_048 && !url.contains(char::is_whitespace))?;
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    (!rest.is_empty() && !rest.starts_with('/')).then_some(url)
}

/// What the agent last said about its session.
#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub options: Vec<Value>,
    /// `{ currentModeId, availableModes }`.
    pub modes: Value,
    /// `{ currentModelId, availableModels }`.
    pub models: Value,
}

/// How to set something in the session: the request and what it carries besides the session.
#[derive(Debug, PartialEq)]
pub struct Change {
    pub method: &'static str,
    pub params: Value,
}

fn is_thought_level(option: &Value) -> bool {
    option["category"] == "thought_level" || (option["category"] == "thinking" && option["type"] == "select")
}

/// The choices of a select option, out of their groups.
fn choices(option: &Value) -> Vec<&Value> {
    let entries = option["options"].as_array().into_iter().flatten();
    entries.flat_map(|entry| if entry["value"].is_string() { vec![entry] } else { entry["options"].as_array().into_iter().flatten().collect() }).collect()
}

fn offers(option: &Value, value: &str) -> bool {
    choices(option).iter().any(|choice| choice["value"] == value)
}

fn choice_id(value: &Value) -> Option<&str> {
    if value == "" { Some(EMPTY_CHOICE) } else { opaque(value, MAX_TEXT) }
}

/// Choices `(value, name, description)` for the UI. Past the limit only the current one is
/// added, since the UI must be able to show it.
fn shown_choices<'a>(all: impl Iterator<Item = (&'a Value, &'a Value, &'a Value)>, current: Option<&str>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut shown = Vec::new();
    for (value, name, description) in all {
        let Some(id) = choice_id(value).filter(|id| !seen.contains(id)) else { continue };
        if shown.len() >= MAX_CHOICES && Some(id) != current {
            continue;
        }
        seen.insert(id);
        let mut choice = json!({ "id": id, "label": bounded(name, MAX_TEXT).unwrap_or_else(|| id.to_owned()) });
        if let Some(description) = bounded(description, MAX_DESCRIPTION) {
            choice["description"] = json!(description);
        }
        shown.push(choice);
    }
    shown
}

fn ids(choices: &[Value]) -> HashSet<&str> {
    choices.iter().take(MAX_CHOICES).filter_map(|choice| choice["id"].as_str()).collect()
}

/// Copilot names its modes by address, such as `https://.../session-modes#plan`.
fn is_plan_mode(id: &str) -> bool {
    matches!(id.rsplit('#').next(), Some("plan" | "architect"))
}

impl Setup {
    /// Takes what a `session/new`, `load` or `resume` reply says.
    pub fn open(reply: &Value) -> Setup {
        Setup { options: reply["configOptions"].as_array().cloned().unwrap_or_default(), modes: reply["modes"].clone(), models: reply["models"].clone() }
    }

    /// Takes a session update about the configuration; false when it is about something else.
    pub fn update(&mut self, update: &Value) -> bool {
        match update["sessionUpdate"].as_str() {
            Some("config_option_update") => {
                if let Some(options) = update["configOptions"].as_array() {
                    self.options = options.clone();
                }
            }
            Some("current_mode_update") => {
                if self.modes.is_object() {
                    self.modes["currentModeId"] = update["currentModeId"].clone();
                }
                if let Some(option) = self.options.iter_mut().find(|option| option["category"] == "mode" && option["type"] == "select") {
                    option["currentValue"] = update["currentModeId"].clone();
                }
            }
            _ => return false,
        }
        true
    }

    /// Notes that `change` was made, with the agent's `reply` to it.
    pub fn made(&mut self, change: &Change, reply: &Value) {
        match change.method {
            "session/set_mode" => self.modes["currentModeId"] = change.params["modeId"].clone(),
            "session/set_model" => self.models["currentModelId"] = change.params["modelId"].clone(),
            _ => match reply["configOptions"].as_array() {
                Some(options) => self.options = options.clone(),
                None => {
                    if let Some(option) = self.options.iter_mut().find(|option| option["id"] == change.params["configId"]) {
                        option["currentValue"] = change.params["value"].clone();
                    }
                }
            },
        }
    }

    fn option(&self, id: &str) -> Option<&Value> {
        self.options.iter().find(|option| option["id"] == id)
    }

    fn model_option(&self) -> Option<&Value> {
        let select = |option: &&Value| option["type"] == "select";
        self.options.iter().filter(select).find(|option| option["category"] == "model").or_else(|| self.option("model").filter(select))
    }

    pub fn has_models(&self) -> bool {
        self.model_option().is_some() || self.models["availableModels"].as_array().is_some_and(|models| !models.is_empty())
    }

    /// The option `id` set to `value`, unless it is already or the agent does not offer it.
    pub fn set_option(&self, id: &str, value: &str) -> Option<Change> {
        let option = self.option(id)?;
        if option["type"] == "boolean" {
            let value = value.parse::<bool>().ok().filter(|value| option["currentValue"] != *value)?;
            return Some(Change { method: "session/set_config_option", params: json!({ "configId": id, "type": "boolean", "value": value }) });
        }
        let value = if value == EMPTY_CHOICE { "" } else { value };
        (option["currentValue"] != value && offers(option, value)).then(|| Change { method: "session/set_config_option", params: json!({ "configId": id, "value": value }) })
    }

    /// The session's mode set to `mode`, unless it is already or the agent does not offer it.
    pub fn set_mode(&self, mode: &str) -> Option<Change> {
        if self.modes["availableModes"].as_array().into_iter().flatten().any(|offered| offered["id"] == mode) {
            return (self.modes["currentModeId"] != mode).then(|| Change { method: "session/set_mode", params: json!({ "modeId": mode }) });
        }
        let option = self.options.iter().find(|option| option["category"] == "mode" && option["type"] == "select" && offers(option, mode))?;
        self.set_option(option["id"].as_str()?, mode)
    }

    /// The model set to `model`; an error when the agent has models but not this one.
    pub fn set_model(&self, model: &str) -> Result<Option<Change>, String> {
        let unknown = || Err(format!("The agent does not offer the model '{model}'. Pick another model."));
        if let Some(option) = self.model_option() {
            if option["currentValue"] == model {
                return Ok(None);
            }
            return if offers(option, model) { Ok(self.set_option(option["id"].as_str().unwrap_or_default(), model)) } else { unknown() };
        }
        let mut offered = self.models["availableModels"].as_array().into_iter().flatten().peekable();
        if offered.peek().is_none() || self.models["currentModelId"] == model {
            return Ok(None);
        }
        if offered.any(|offered| offered["modelId"] == model) {
            return Ok(Some(Change { method: "session/set_model", params: json!({ "modelId": model }) }));
        }
        unknown()
    }

    /// Whether the agent reviews its own work, asking only about what needs the user.
    pub fn is_auto(&self) -> bool {
        self.modes["currentModeId"] == AUTO_MODE
    }

    /// The change that puts the session in the agent's own Auto mode, or out of it.
    pub fn auto_change(&self, auto: bool) -> Option<Change> {
        if auto { self.set_mode(AUTO_MODE) } else { self.is_auto().then(|| self.set_mode("default")).flatten() }
    }

    /// The changes that put the session in plan mode, through its modes and mode options.
    pub fn plan_changes(&self) -> Vec<Change> {
        let mode = self.modes["availableModes"].as_array().into_iter().flatten().filter_map(|mode| mode["id"].as_str()).find(|id| is_plan_mode(id));
        let options = self.mode_options().filter_map(|option| {
            let plan = choices(option).into_iter().filter_map(|choice| choice["value"].as_str()).find(|value| is_plan_mode(value))?;
            self.set_option(option["id"].as_str()?, plan)
        });
        mode.and_then(|mode| self.set_mode(mode)).into_iter().chain(options).collect()
    }

    fn mode_options(&self) -> impl Iterator<Item = &Value> {
        self.options.iter().filter(|option| option["type"] == "select" && (option["category"] == "mode" || option["category"] == "collaboration_mode"))
    }

    /// The mode and mode options as they are, to go back to after a plan.
    pub fn modes_now(&self) -> Vec<(String, String)> {
        let mode = self.modes["currentModeId"].as_str().map(|mode| (MODE_OPTION.to_owned(), mode.to_owned()));
        let options = self.mode_options().filter_map(|option| Some((option["id"].as_str()?.to_owned(), option["currentValue"].as_str()?.to_owned())));
        mode.into_iter().chain(options).collect()
    }

    /// The models as the UI lists them, with the options that go with each; an agent that lists
    /// none has its default.
    pub fn shown_models(&self) -> Vec<Value> {
        let (current, listed): (&Value, Vec<(&Value, &Value)>) = match self.model_option() {
            Some(option) => (&option["currentValue"], choices(option).into_iter().map(|choice| (&choice["value"], &choice["name"])).collect()),
            None => (&self.models["currentModelId"], self.models["availableModels"].as_array().into_iter().flatten().map(|model| (&model["modelId"], &model["name"])).collect()),
        };
        let descriptors = self.descriptors();
        // What only fits the current model says nothing about the others.
        let own: HashSet<&Value> = self.options.iter().filter(|option| is_thought_level(option) || option["category"] == "model_config").map(|option| &option["id"]).collect();
        let shared: Vec<&Value> = descriptors.iter().filter(|descriptor| !own.contains(&descriptor["id"])).collect();
        let mut seen = HashSet::new();
        let mut models = Vec::new();
        for (id, name) in listed {
            let Some(slug) = opaque(id, MAX_ID).filter(|slug| seen.insert(*slug)) else { continue };
            let is_current = current == id;
            let mut model = json!({
                "slug": slug, "name": bounded(name, MAX_NAME).unwrap_or_else(|| slug.to_owned()), "isCustom": false,
                "capabilities": { "optionDescriptors": if is_current { json!(descriptors) } else { json!(shared) } },
            });
            if is_current {
                model["isDefault"] = json!(true);
            }
            models.push(model);
        }
        if models.is_empty() {
            models.push(json!({ "slug": DEFAULT_MODEL, "name": "Agent default", "isCustom": false, "isDefault": true, "capabilities": { "optionDescriptors": descriptors } }));
        }
        models
    }

    /// The session's options as the UI's controls. Models and collaboration modes have controls
    /// of their own.
    pub fn descriptors(&self) -> Vec<Value> {
        let mut seen = HashSet::new();
        let mut shown = Vec::new();
        let mut has_mode = false;
        let mut thought_levels = Vec::new();
        for option in self.options.iter().filter(|option| option["category"] != "model" && option["category"] != "collaboration_mode") {
            if self.model_option().is_some_and(|model| model["id"] == option["id"]) {
                continue;
            }
            let Some(id) = opaque(&option["id"], MAX_TEXT).filter(|id| !seen.contains(id)) else { continue };
            let mut descriptor = json!({ "id": id, "label": bounded(&option["name"], MAX_TEXT).unwrap_or_else(|| id.to_owned()) });
            if let Some(description) = bounded(&option["description"], MAX_DESCRIPTION) {
                descriptor["description"] = json!(description);
            }
            if option["type"] == "boolean" {
                descriptor["type"] = json!("boolean");
                descriptor["currentValue"] = json!(option["currentValue"] == true);
            } else {
                let current = choice_id(&option["currentValue"]);
                let choices = shown_choices(choices(option).into_iter().map(|choice| (&choice["value"], &choice["name"], &choice["description"])), current);
                if choices.is_empty() {
                    continue;
                }
                if let Some(current) = current.filter(|current| choices.iter().any(|choice| choice["id"] == *current)) {
                    descriptor["currentValue"] = json!(current);
                }
                if is_thought_level(option) {
                    descriptor["role"] = json!("reasoning");
                    thought_levels.push(choices.clone());
                }
                descriptor["type"] = json!("select");
                descriptor["options"] = json!(choices);
            }
            if option["category"] == "mode" {
                descriptor["role"] = json!("mode");
                has_mode = true;
            }
            seen.insert(id);
            shown.push(descriptor);
        }
        if !has_mode {
            let current = choice_id(&self.modes["currentModeId"]);
            let modes = self.modes["availableModes"].as_array().into_iter().flatten().map(|mode| (&mode["id"], &mode["name"], &mode["description"]));
            let choices = shown_choices(modes, current);
            // Some agents repeat their reasoning levels as modes; one control is enough.
            if choices.len() > 1 && !thought_levels.iter().any(|levels| ids(levels) == ids(&choices)) {
                let mut descriptor = json!({
                    "id": MODE_OPTION, "label": "Mode", "description": "Session mode advertised by the ACP agent.", "type": "select", "options": choices, "role": "mode",
                });
                if let Some(current) = current {
                    descriptor["currentValue"] = json!(current);
                }
                shown.push(descriptor);
            }
        }
        shown.truncate(MAX_DESCRIPTORS);
        shown
    }
}

/// The agent's commands as the UI lists them: slash commands, and the skills some agents put
/// among them.
pub fn commands(advertised: &Value) -> (Vec<Value>, Vec<Value>) {
    let (mut commands, mut skills) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    for command in advertised.as_array().into_iter().flatten() {
        let Some(name) = opaque(&command["name"], MAX_ID).filter(|name| seen.insert(name.to_lowercase())) else { continue };
        let skill = name.strip_prefix('$').or_else(|| (command["_meta"]["cognition.ai/category"] == "Skills").then_some(name));
        let mut shown = match skill {
            Some("") => continue,
            Some(skill) => json!({ "name": skill, "path": format!("acp://skill/{skill}"), "scope": "agent", "enabled": true }),
            None => json!({ "name": name }),
        };
        if let Some(description) = bounded(&command["description"], MAX_DESCRIPTION) {
            shown["description"] = json!(description);
        }
        if skill.is_some() {
            skills.push(shown);
            continue;
        }
        if let Some(hint) = bounded(&command["input"]["hint"], MAX_DESCRIPTION) {
            shown["input"] = json!({ "hint": hint });
        }
        commands.push(shown);
    }
    (commands, skills)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Setup {
        Setup::open(&json!({
            "configOptions": [
                { "id": "m", "name": "Model", "category": "model", "type": "select", "currentValue": "a", "options": [
                    { "group": "g", "name": "G", "options": [{ "value": "a", "name": "A" }, { "value": "b", "name": "B" }] }] },
                { "id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": "low", "options": [{ "value": "low", "name": "Low" }, { "value": "high", "name": "High" }] },
                { "id": "web", "name": "Web", "type": "boolean", "currentValue": false },
            ],
            "modes": { "currentModeId": "code", "availableModes": [{ "id": "code", "name": "Code" }, { "id": "https://x/modes#plan", "name": "Plan" }] },
        }))
    }

    #[test]
    fn models_come_with_the_options_that_fit_them() {
        let models = setup().shown_models();
        let ids = |model: &Value| model["capabilities"]["optionDescriptors"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!((models[0]["slug"].as_str(), ids(&models[0])), (Some("a"), vec!["effort".into(), "web".into(), MODE_OPTION.into()]));
        assert_eq!((models[1]["slug"].as_str(), ids(&models[1])), (Some("b"), vec!["web".into(), MODE_OPTION.into()]));
        assert_eq!(Setup::default().shown_models()[0]["slug"], DEFAULT_MODEL);
    }

    #[test]
    fn only_what_differs_and_is_offered_is_set() {
        let setup = setup();
        assert_eq!(setup.set_model("a"), Ok(None));
        assert_eq!(setup.set_model("b").unwrap().unwrap().params, json!({ "configId": "m", "value": "b" }));
        assert!(setup.set_model("c").is_err());
        assert_eq!(Setup::default().set_model("c"), Ok(None));
        assert_eq!(setup.set_option("web", "true").unwrap().params["value"], true);
        assert_eq!((setup.set_option("web", "false"), setup.set_option("effort", "max"), setup.set_mode("code")), (None, None, None));
    }

    #[test]
    fn a_plan_goes_in_and_back_out() {
        let mut setup = setup();
        let before = setup.modes_now();
        let changes = setup.plan_changes();
        assert_eq!(changes, [Change { method: "session/set_mode", params: json!({ "modeId": "https://x/modes#plan" }) }]);
        setup.made(&changes[0], &json!({}));
        assert_eq!(before, [(MODE_OPTION.to_owned(), "code".to_owned())]);
        assert!(setup.set_mode("code").is_some());
    }

    #[test]
    fn skills_are_told_from_commands() {
        let (commands, skills) = commands(&json!([{ "name": "review", "description": "Reviews", "input": { "hint": "what" } }, { "name": "$pdf" }, { "name": "Review" }]));
        assert_eq!(commands, [json!({ "name": "review", "description": "Reviews", "input": { "hint": "what" } })]);
        assert_eq!(skills[0]["name"], "pdf");
    }
}
