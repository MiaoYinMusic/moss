//! The actions, by group. An action is a struct with its parameters. The comments on it
//! and its fields are what agents read, so they say what it does in plain words, with
//! units and limits.

mod notes;
mod timing;
mod tracks;

use std::sync::OnceLock;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::Problem;
use crate::stage::Stage;

/// Something that can be done in a project.
pub struct Action {
    pub name: &'static str,
    /// Such as "Timing".
    pub group: &'static str,
    /// A request that works, as JSON without "do".
    pub example: &'static str,
    schema: fn() -> Value,
    run: fn(Value, &mut Stage) -> Result<Value, Problem>,
}

pub(crate) trait Act: DeserializeOwned + JsonSchema {
    /// Returns what has been done, in the words of the request.
    fn act(self, stage: &mut Stage) -> Result<Value, Problem>;
}

const fn action<A: Act>(name: &'static str, group: &'static str, example: &'static str) -> Action {
    Action {
        name,
        group,
        example,
        schema: schema_of::<A>,
        run: |input, stage| {
            let action: A = serde_json::from_value(input)
                .map_err(|error| Problem::new(format!("the parameters do not fit: {error}")))?;
            action.act(stage)
        },
    }
}

fn schema_of<A: JsonSchema>() -> Value {
    // Without references, because not every model follows them.
    let settings =
        SchemaSettings::draft2020_12().with(|settings| settings.inline_subschemas = true);
    let mut schema = settings
        .into_generator()
        .into_root_schema_for::<A>()
        .to_value();
    if let Some(object) = schema.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
    }
    schema
}

impl Action {
    /// What it does, and its parameters, as a JSON schema.
    pub fn schema(&self) -> &Value {
        static SCHEMAS: OnceLock<Vec<Value>> = OnceLock::new();
        let schemas = SCHEMAS.get_or_init(|| all().iter().map(|a| (a.schema)()).collect());
        let index = all().iter().position(|action| action.name == self.name);
        index.map_or(&Value::Null, |index| &schemas[index])
    }

    pub fn about(&self) -> &str {
        self.schema()["description"].as_str().unwrap_or_default()
    }
}

/// All of them, by group.
pub fn all() -> &'static [Action] {
    const ALL: &[&[Action]] = &[tracks::ACTIONS, notes::ACTIONS, timing::ACTIONS];
    static JOINED: OnceLock<Vec<Action>> = OnceLock::new();
    JOINED.get_or_init(|| {
        let copy = |action: &Action| Action { ..*action };
        ALL.iter()
            .flat_map(|group| group.iter().map(copy))
            .collect()
    })
}

/// The actions that fit these words best, the best one first. All of them for no words.
pub fn find(words: &str) -> Vec<&'static Action> {
    let words: Vec<String> = (words.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(|word| stem(&word.to_lowercase()).to_owned())
        .collect();
    let score = |action: &Action| -> usize {
        let name = action.name.to_lowercase();
        let about = format!("{} {}", action.group, action.about()).to_lowercase();
        let of_word = |word: &String| match (name.contains(word), about.contains(word)) {
            (true, _) => 3,
            (_, true) => 1,
            _ => 0,
        };
        words.iter().map(of_word).sum()
    };
    let mut found: Vec<_> = all().iter().map(|action| (score(action), action)).collect();
    found.retain(|(score, _)| words.is_empty() || *score > 0);
    found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    found.into_iter().map(|(_, action)| action).collect()
}

/// "notes" also finds what is said of a note.
fn stem(word: &str) -> &str {
    match word.strip_suffix('s') {
        Some(stem) if stem.len() > 2 => stem,
        _ => word,
    }
}

pub(crate) fn run(request: &Value, stage: &mut Stage) -> Result<Value, Problem> {
    let mut input = request.clone();
    let name = input.as_object_mut().and_then(|object| object.remove("do"));
    let Some(Value::String(name)) = name else {
        return Err(Problem::new(
            "each action is an object with “do”, the name of the action, and its parameters",
        ));
    };
    let Some(action) = all().iter().find(|action| action.name == name) else {
        let near: Vec<_> = find(&name).into_iter().take(3).map(|a| a.name).collect();
        let hint = match near.is_empty() {
            true => "Search for an action first".to_owned(),
            false => format!("Did you mean {}?", near.join(", ")),
        };
        return Err(Problem::new(format!("there is no action “{name}”. {hint}")));
    };
    let mut report = (action.run)(input, stage).map_err(|problem| Problem {
        text: format!("{name}: {}", problem.text),
        ..problem
    })?;
    if !report.is_object() {
        report = serde_json::json!({});
    }
    report["do"] = Value::String(name);
    Ok(report)
}
