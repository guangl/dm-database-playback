use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub replay: Replay,
    pub source: Source,
    pub executor: Executor,
    pub target: Target,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    #[default]
    Single,
    Source,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Replay {
    pub session_mode: SessionMode,
    pub connect_timeout_ms: Option<std::num::NonZeroU64>,
    pub statement_timeout_ms: Option<std::num::NonZeroU64>,
    pub auto_commit: Option<bool>,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OmittedLob {
    #[default]
    Empty,
    Error,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    #[serde(default)]
    pub omitted_lob: OmittedLob,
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
    pub fn load(file: &Path, check: bool) -> Result<Self> {
        let file = file.canonicalize().context("locate replay configuration")?;
        let mut config: Self =
            toml::from_str(&fs::read_to_string(&file)?).context("parse configuration")?;
        let base = file.parent().unwrap();
        config.source.database = base
            .join(&config.source.database)
            .canonicalize()
            .context("locate source database")?;
        if !check {
            config.executor.resolve_paths(base)?;
        }
        ensure!(!config.source.table.is_empty(), "source.table is empty");
        ensure!(
            config.replay.auto_commit.is_none() || config.executor.interface == Interface::Jdbc,
            "replay.auto_commit requires JDBC; configure other drivers through target settings"
        );
        Ok(config)
    }
}

impl Executor {
    // Offline checks need only the source. For replay, locate external artifacts
    // before opening an executor, even when the input table is empty.
    fn resolve_paths(&mut self, base: &Path) -> Result<()> {
        for path in [&mut self.driver_path, &mut self.runner_path]
            .into_iter()
            .flatten()
        {
            *path = base
                .join(&*path)
                .canonicalize()
                .with_context(|| format!("locate {}", path.display()))?;
        }
        // A bare command uses PATH. Keep the interpreter symlink intact for venvs.
        if let Some(runtime) = &mut self.runtime
            && runtime.components().count() > 1
        {
            *runtime = base.join(&*runtime);
        }
        Ok(())
    }
}
