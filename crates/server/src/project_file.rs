//! `zerux.json`, the project's own settings checked in with it. The UI reads it for its forms; here
//! are the parts the server acts on. A file that is no JSON object counts as none.

use std::path::Path;

use serde_json::{Map, Value};

use crate::vcs::git;

pub const NAME: &str = "zerux.json";

pub struct ProjectFile(Map<String, Value>);

impl ProjectFile {
    fn parse(text: &str) -> Option<ProjectFile> {
        serde_json::from_str(text).ok().map(ProjectFile)
    }

    pub fn read(folder: &Path) -> Option<ProjectFile> {
        ProjectFile::parse(&std::fs::read_to_string(folder.join(NAME)).ok()?)
    }

    /// The file as the commit `reference` has it.
    pub async fn at(cwd: &Path, reference: &str) -> Option<ProjectFile> {
        ProjectFile::parse(&git::read(cwd, &["show", &format!("{reference}:{NAME}")]).await?)
    }

    pub fn text(&self, key: &str) -> Option<String> {
        text(self.0.get(key)?)
    }

    /// Repositories inside the project it does not want as its own, relative to it.
    pub fn ignored(&self) -> Vec<String> {
        self.0.get("ignoreRepositories").and_then(Value::as_array).into_iter().flatten().filter_map(text).collect()
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}
