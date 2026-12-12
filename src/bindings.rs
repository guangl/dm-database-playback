//! Correlate PARAMS rows with executions in log order, independently of the driver.
mod frame;
mod params;
mod sql;
#[cfg(test)]
mod tests;

use crate::{
    config::OmittedLob,
    record::{BindingKey, Record, SourceSession},
};
use anyhow::{Context, Result, ensure};
use std::{collections::HashMap, rc::Rc};

pub use frame::Execution;
pub use params::OmittedValues;

const MISSING: &str = "missing PARAMS for this file, ep, sess_id, trx_id and statement";

#[derive(Hash, PartialEq, Eq)]
struct StatementKey {
    session: SourceSession,
    statement: String,
}

// Plain SQL rows need no key. Only parameter rows and their consumers come here.
fn binding_parts(key: BindingKey) -> Result<(StatementKey, String)> {
    ensure!(key.session.identified(), "binding key needs sess_id");
    let trx = key
        .trx_id
        .filter(|id| !id.trim().is_empty())
        .context("binding key needs trx_id")?;
    let statement = key
        .statement
        .filter(|id| !id.trim().is_empty())
        .context("binding key needs statement")?;
    Ok((
        StatementKey {
            session: key.session,
            statement,
        },
        trx,
    ))
}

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

type Group = Rc<[params::Parameter]>;
// Failed PARAMS rows keep their original group position during a full offline check.
type PendingGroup = Result<Group, u64>;

#[derive(Default)]
struct ParameterSets {
    pending: Vec<PendingGroup>,
    last: Option<PendingGroup>,
}

impl ParameterSets {
    /// A fresh batch is consumed exactly once. Without new PARAMS the next
    /// execution repeats only the final group, including its failure if any.
    fn take_batch(&mut self, required: usize) -> Result<Vec<Group>> {
        let batch = if let Some(last) = self.pending.last() {
            self.last = Some(last.clone());
            std::mem::take(&mut self.pending)
        } else {
            self.last.iter().cloned().collect()
        };

        let mut groups = Vec::with_capacity(batch.len());
        let mut unavailable = Vec::new();
        for (index, item) in batch.into_iter().enumerate() {
            match item {
                Ok(group) => groups.push(group),
                Err(row) => unavailable.push((index + 1, row)),
            }
        }
        if !unavailable.is_empty() {
            return Err(UnavailableGroups(unavailable).into());
        }
        for (i, group) in groups.iter().enumerate() {
            ensure!(
                group.len() == required,
                "PARAMS count differs from placeholder count in group {}/{}: expected {required}, got {}",
                i + 1,
                groups.len(),
                group.len()
            );
        }
        Ok(groups)
    }
}

type Transactions = HashMap<String, ParameterSets>;

/// DM may log PARAMS under an internal transaction and the execution under 0.
/// Exact pending groups win. Otherwise transfer only an unambiguous batch.
fn resolve_auto_commit(transactions: &mut Transactions, trx: &str) -> Result<()> {
    if transactions.get(trx).is_some_and(|p| !p.pending.is_empty()) {
        return Ok(());
    }
    let mut candidates = transactions.iter().filter(|(_, p)| !p.pending.is_empty());
    if let Some((internal, _)) = candidates.next() {
        ensure!(
            candidates.next().is_none(),
            "ambiguous pending PARAMS for auto-commit execution"
        );
        let internal = internal.clone();
        let pending = transactions
            .remove(&internal)
            .expect("selected existing transaction");
        transactions.insert(trx.to_owned(), pending);
    }
    Ok(())
}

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

    fn queue(&mut self, key: BindingKey, sql: &str, input_row: u64) -> Result<()> {
        let (statement, trx) = binding_parts(key)?;
        let params = self
            .statements
            .entry(statement)
            .or_default()
            .entry(trx)
            .or_default();
        match params::parse(sql, self.omitted_lob) {
            Ok((group, omitted)) => {
                self.empty_lob_values += omitted;
                params.pending.push(Ok(group.into()));
                Ok(())
            }
            Err(error) => {
                params.pending.push(Err(input_row));
                Err(error)
            }
        }
    }

    fn groups(&mut self, key: BindingKey, required: usize) -> Result<Vec<Group>> {
        if required == 0 {
            return Ok(vec![Rc::from([])]);
        }
        let auto_commit = key.auto_commit() == Some(true);
        let (statement, trx) = binding_parts(key)?;
        let transactions = self.statements.get_mut(&statement).context(MISSING)?;
        if auto_commit {
            resolve_auto_commit(transactions, &trx)?;
        }
        transactions
            .get_mut(&trx)
            .context(MISSING)?
            .take_batch(required)
    }

    pub fn execution(&mut self, row: Record, input_row: u64) -> Result<Option<Execution>> {
        let sql = row
            .sql
            .filter(|s| !s.is_empty())
            .context("invalid or null SQL")?;
        if row.tag.as_deref().unwrap_or_default().is_empty()
            && sql.trim_start().starts_with("PARAMS(")
        {
            self.queue(row.key, sql.trim(), input_row)?;
            return Ok(None);
        }
        // NUL is legal in bound binary data but cannot cross a C SQL API.
        ensure!(!sql.contains('\0'), "SQL contains a NUL byte");
        let (markers, required) = sql::markers(&sql)?;
        let groups = self.groups(row.key, required)?;
        Ok(Some(Execution {
            sql,
            markers,
            groups,
        }))
    }
}
