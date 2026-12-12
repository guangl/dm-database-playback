//! Correlate ordered PARAMS groups with executions of the same source statement.
mod frame;
mod params;
mod sql;

use crate::{
    config::OmittedLob,
    source::{Location, SourceSession},
};
use anyhow::{Context, Result, ensure};
pub use params::OmittedValues;
use params::Parameter;
pub use sql::Control;
use sql::Template;
use std::{collections::HashMap, rc::Rc};

#[derive(Debug)]
pub struct UnavailableGroups(pub Vec<(usize, u64)>);
impl std::fmt::Display for UnavailableGroups {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unavailable PARAMS for groups and input rows {:?}",
            self.0
        )
    }
}
impl std::error::Error for UnavailableGroups {}

type Parameters = Rc<[Parameter]>;
// Keep the source row of a rejected group so a full audit can find all its users.
type Group = Result<Parameters, u64>;

#[derive(Hash, PartialEq, Eq)]
struct StatementKey {
    session: SourceSession,
    statement: String,
}

fn key(location: &Location) -> Result<(StatementKey, &str)> {
    ensure!(location.session.identified(), "binding key needs sess_id");
    let trx = location
        .trx_id
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .context("binding key needs trx_id")?;
    let statement = location
        .statement
        .as_ref()
        .filter(|v| !v.trim().is_empty())
        .context("binding key needs statement")?;
    Ok((
        StatementKey {
            session: location.session.clone(),
            statement: statement.clone(),
        },
        trx,
    ))
}

#[derive(Default)]
struct Transactions {
    pending: HashMap<String, Vec<Group>>,
    last: HashMap<String, Group>,
}

impl Transactions {
    fn push(&mut self, trx: &str, group: Group) {
        self.last.remove(trx);
        self.pending.entry(trx.to_owned()).or_default().push(group);
    }

    fn take(&mut self, trx: &str, automatic: bool) -> Result<Vec<Group>> {
        // A completion with trx_id=0 may follow PARAMS with an internal ID.
        // Only pending groups participate; never search historical transactions.
        let pending = if automatic && !self.pending.contains_key(trx) {
            ensure!(
                self.pending.len() <= 1,
                "ambiguous pending PARAMS for auto-commit execution"
            );
            self.pending.drain().next().map(|(_, groups)| groups)
        } else {
            self.pending.remove(trx)
        };
        if let Some(groups) = pending {
            self.last
                .insert(trx.to_owned(), groups.last().unwrap().clone());
            Ok(groups)
        } else {
            Ok(vec![self.last.get(trx).context(MISSING)?.clone()])
        }
    }
}

const MISSING: &str = "missing PARAMS for this file, ep, sess_id, trx_id and statement";

#[derive(Default)]
pub struct Bindings {
    statements: HashMap<StatementKey, Transactions>,
    omitted_lob: OmittedLob,
    pub empty_lob_values: usize,
}

impl Bindings {
    pub fn new(omitted_lob: OmittedLob) -> Self {
        Self {
            omitted_lob,
            ..Self::default()
        }
    }

    pub fn push(&mut self, location: &Location, sql: Result<&str>) -> Result<()> {
        let (statement, trx) = key(location)?;
        let transactions = self.statements.entry(statement).or_default();
        let parsed = sql.and_then(|sql| params::parse(sql, self.omitted_lob));
        match parsed {
            Ok((params, omitted)) => {
                self.empty_lob_values += omitted;
                transactions.push(trx, Ok(params.into()));
                Ok(())
            }
            Err(error) => {
                transactions.push(trx, Err(location.input_row));
                Err(error)
            }
        }
    }

    fn take(&mut self, location: &Location) -> Result<Vec<Group>> {
        let (statement, trx) = key(location)?;
        self.statements
            .get_mut(&statement)
            .context(MISSING)?
            .take(trx, location.auto_commit() == Some(true))
    }

    pub fn bind(&mut self, location: &Location, sql: String) -> Result<Execution> {
        ensure!(!sql.trim().is_empty(), "invalid or null SQL");
        let template = Template::parse(sql).inspect_err(|_| {
            // An invalid marker still ends the batch. Never append the next
            // execution's parameters to this batch during a full audit.
            let _ = self.take(location);
        })?;
        let groups = if template.required == 0 {
            Vec::new()
        } else {
            validate_groups(self.take(location)?, template.required)?
        };
        Ok(Execution { template, groups })
    }
}

fn validate_groups(groups: Vec<Group>, required: usize) -> Result<Vec<Parameters>> {
    let unavailable: Vec<_> = groups
        .iter()
        .enumerate()
        .filter_map(|(i, group)| group.as_ref().err().map(|row| (i + 1, *row)))
        .collect();
    if !unavailable.is_empty() {
        return Err(UnavailableGroups(unavailable).into());
    }
    let total = groups.len();
    let mut validated = Vec::with_capacity(total);
    for (i, group) in groups.into_iter().enumerate() {
        let params = group.expect("unavailable groups rejected above");
        ensure!(
            params.len() == required,
            "PARAMS count differs from placeholder count in group {}/{}: expected {required}, got {}",
            i + 1,
            total,
            params.len()
        );
        validated.push(params);
    }
    Ok(validated)
}

pub struct Execution {
    template: Template,
    groups: Vec<Parameters>,
}

impl Execution {
    pub fn control(&self) -> Control {
        self.template.control
    }

    pub fn count(&self) -> usize {
        self.groups.len().max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::frame::hex;
    use super::*;
    use crate::config::Interface;

    #[test]
    fn isolates_files_and_validates_slots() {
        let mut bindings = Bindings::default();
        let mut location = Location {
            input_row: 1,
            statement: Some("s".into()),
            trx_id: Some("1".into()),
            sort_key: serde_json::json!([1]),
            session: SourceSession {
                sess_id: Some("a".into()),
                scope: Some("a".into()),
                ep: None,
            },
        };
        bindings
            .push(
                &location,
                Ok("PARAMS(SEQNO, TYPE, DATA)={(0,VARCHAR,'x'),(1,INT,42)}"),
            )
            .unwrap();
        for (scope, sql) in [
            ("b", "select ?"),
            ("a", "select ?"),
            ("a", "select :0"),
            ("a", "select :1,?"),
        ] {
            location.session.scope = Some(scope.into());
            assert!(bindings.bind(&location, sql.into()).is_err());
        }
        let execution = bindings
            .bind(&location, "select :2,:1 as \"?\", ':8'".into())
            .unwrap();
        assert_eq!(
            execution.frames(Interface::Csharp).next().unwrap(),
            format!(
                "{}\tS3432\tS78",
                hex(b"select CAST(:p1 AS INT),:p2 as \"?\", ':8'")
            )
        );
    }
}
