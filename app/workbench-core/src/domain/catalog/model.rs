use super::super::runs::{ObjectKey, Reference};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Capability {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub dependencies: Vec<ObjectKey>,
    pub permissions: Vec<String>,
    pub entry: String,
    pub scope: String,
    pub write: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Metadata {
    pub keywords: Vec<String>,
    pub refs: Vec<Reference>,
    pub capability: Option<Capability>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub object: ObjectKey,
    pub title: String,
    pub project_id: Option<String>,
    pub summary: String,
    pub locator: String,
    pub version: String,
    pub availability: String,
    #[serde(default)]
    pub metadata: Metadata,
    pub expected_revision: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub object: ObjectKey,
    pub project_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub locator: String,
    pub version: String,
    pub availability: String,
    pub metadata: Metadata,
    pub revision: Option<i64>,
    pub updated_at: String,
}

/// Only a host can supply dynamically available actions. Optional permissions
/// restrict which native entities can be searched inside an extension.
#[derive(Default)]
pub struct Catalog {
    pub actions: Vec<Item>,
    pub enabled: Vec<String>,
    pub permissions: Option<Vec<String>>,
}

impl Catalog {
    pub(super) fn allows(&self, permission: &str) -> bool {
        self.permissions
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|p| p == permission))
    }
    pub(super) fn running(&self, source: &str) -> bool {
        !source.starts_with("plugin/") || self.enabled.iter().any(|s| s == source)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Search {
    pub query: String,
    pub project_id: Option<String>,
    pub kind: Option<String>,
    pub source: Option<String>,
    pub capabilities_only: bool,
    pub history: bool,
    pub limit: Option<usize>,
    pub offset: usize,
    pub byte_budget: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    pub object: ObjectKey,
    pub project_id: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}
