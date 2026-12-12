//! Session identity and input locations shared by validation, execution and reporting.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Default, Hash, Eq, PartialEq, Serialize, Deserialize)]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trx_id: Option<String>,
    pub sort_key: Value,
    #[serde(flatten)]
    pub session: SourceSession,
}

impl Location {
    pub fn auto_commit(&self) -> Option<bool> {
        self.trx_id
            .as_deref()?
            .trim()
            .parse::<i128>()
            .ok()
            .map(|id| id == 0)
    }
}
