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
    pub file_column: Option<String>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, clap::ValueEnum)]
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
        let mut config: Self =
            toml::from_str(&fs::read_to_string(&file)?).context("parse configuration")?;
        let base = file.parent().unwrap();
        config.source.database = base
            .join(&config.source.database)
            .canonicalize()
            .context("locate source database")?;
        for path in [
            &mut config.executor.driver_path,
            &mut config.executor.runner_path,
        ]
        .into_iter()
        .flatten()
        {
            *path = base
                .join(&*path)
                .canonicalize()
                .with_context(|| format!("locate {}", path.display()))?;
        }
        if let Some(path) = &mut config.executor.runtime
            && path.components().count() > 1
        {
            *path = base.join(&*path);
        }
        ensure!(!config.source.table.is_empty(), "source.table is empty");
        Ok(config)
    }
}
