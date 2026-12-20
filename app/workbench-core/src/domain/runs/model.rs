//! Public handoff data. A provider may additionally preserve its own definition
//! snapshot and event payload, which are never interpreted by the core.
use super::super::model::Todo;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct ObjectKey {
    pub source: String,
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub object: ObjectKey,
    pub relation: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Method {
    pub object: ObjectKey,
    pub version: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub goal: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub deliverables: Vec<String>,
    #[serde(default)]
    pub boundaries: Vec<String>,
    pub authorization: String,
    #[serde(default)]
    pub basis: Vec<String>,
    pub method: Option<Method>,
    #[serde(default)]
    pub parameters: Value,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub actor: String,
    pub kind: String,
    pub state: String,
    pub summary: String,
    #[serde(default)]
    pub details: Details,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Details {
    pub current_goal: Option<String>,
    pub current_authorization: Option<String>,
    pub action: String,
    pub deliverable: String,
    pub blockers: Vec<String>,
    pub next: String,
    pub evidence: Vec<String>,
    pub refs: Vec<Reference>,
    pub data: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub project_id: String,
    pub todo_id: Option<String>,
    pub expected_todo: Option<Todo>,
    #[serde(default)]
    pub exclusive: bool,
    pub origin: Origin,
    pub event: Event,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Append {
    pub run_id: String,
    pub expected_revision: i64,
    pub expected_todo: Option<Todo>,
    pub event: Event,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub project_id: Option<String>,
    pub todo_id: Option<String>,
    pub provider: Option<String>,
    pub object: Option<ObjectKey>,
    pub active: bool,
    pub offset: usize,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub run_id: String,
    pub after: Option<i64>,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub run_id: String,
    pub project_id: String,
    pub todo_id: Option<String>,
    pub title: Option<String>,
    pub task_status: Option<String>,
    pub provider: String,
    pub goal: String,
    pub authorization: String,
    pub revision: i64,
    pub state: String,
    pub actor: String,
    pub kind: String,
    pub summary: String,
    pub action: String,
    pub deliverable: String,
    pub blockers: Vec<String>,
    pub next: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub items: Vec<Summary>,
    pub next_offset: Option<usize>,
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub revision: i64,
    pub at: String,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Debug, Serialize)]
pub struct Record {
    pub current: Summary,
    pub origin: Origin,
    pub latest: Entry,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<Entry>>,
    pub next_after: Option<i64>,
}
