//! Fields shared by DuckDB rows, PARAMS correlation and report locations.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct Record {
    pub sql: Option<String>,
    pub tag: Option<String>,
    #[serde(flatten)]
    pub key: BindingKey,
}

#[derive(Clone, Hash, Eq, PartialEq, Deserialize, Serialize)]
pub struct BindingKey {
    #[serde(flatten)]
    pub session: SourceSession,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trx_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
}

impl BindingKey {
    pub fn auto_commit(&self) -> Option<bool> {
        self.trx_id
            .as_deref()?
            .trim()
            .parse::<i128>()
            .ok()
            .map(|id| id == 0)
    }
}

#[derive(Clone, Default, Hash, Eq, PartialEq, Deserialize, Serialize)]
pub struct SourceSession {
    pub scope: Option<String>,
    pub ep: Option<String>,
    pub sess_id: Option<String>,
}

impl SourceSession {
    pub fn identified(&self) -> bool {
        self.sess_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
    }
}

#[derive(Serialize)]
pub struct Location {
    pub input_row: u64,
    pub sort_key: serde_json::Value,
    #[serde(flatten)]
    pub key: BindingKey,
}
