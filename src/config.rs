use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub source: Source,
    pub executor: Executor,
    pub target: Target,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub database: PathBuf,
    pub table: String,
    pub sql_column: Option<String>,
    pub order_by: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub connection_env: String,
    pub user_env: Option<String>,
    pub password_env: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interface {
    Jdbc,
    Python,
    Nodejs,
    Csharp,
    Dpi,
    Odbc,
    Go,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Executor {
    pub interface: Interface,
    pub driver_path: Option<PathBuf>,
    pub runtime: Option<PathBuf>,
    pub runner_path: Option<PathBuf>,
    pub module: Option<String>,
    pub provider_type: Option<String>,
    pub dsn: Option<String>,
}
impl Config {
    pub fn load(file: &Path) -> Result<Self> {
        let file = file.canonicalize().context("locate replay configuration")?;
        let mut c: Self =
            toml::from_str(&fs::read_to_string(&file)?).context("parse configuration")?;
        let base = file.parent().unwrap();
        c.source.database = base
            .join(&c.source.database)
            .canonicalize()
            .context("locate source database")?;
        for path in [&mut c.executor.driver_path, &mut c.executor.runner_path]
            .into_iter()
            .flatten()
        {
            *path = base
                .join(&*path)
                .canonicalize()
                .with_context(|| format!("locate {}", path.display()))?;
        }
        if let Some(path) = &mut c.executor.runtime
            && path.components().count() > 1
        {
            *path = base.join(&*path);
        }
        ensure!(!c.source.table.is_empty(), "source.table is empty");
        Ok(c)
    }
}
fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}
impl Source {
    pub fn query(&self) -> Result<String> {
        let sql = ident(self.sql_column.as_deref().unwrap_or("sql"));
        let order = match &self.order_by {
            Some(cols) => {
                ensure!(!cols.is_empty(), "order_by needs a deterministic key");
                cols.iter().map(|s| ident(s)).collect::<Vec<_>>().join(",")
            }
            None => "rowid".into(),
        };
        let table = self
            .table
            .split('.')
            .map(ident)
            .collect::<Vec<_>>()
            .join(".");
        Ok(format!(
            "SELECT coalesce('S' || hex(encode({sql})), 'NULL') FROM {table} ORDER BY {order}"
        ))
    }
}
