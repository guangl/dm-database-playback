use crate::config::{Config, Executor, Interface};
use anyhow::{Context, Result, ensure};
use std::{ffi::OsStr, path::Path};
use tokio::process::Command;

pub fn validate(config: &Config) -> Result<()> {
    let executor = &config.executor;
    let target = &config.target;
    ensure!(
        executor.dsn.is_none()
            || (executor.interface == Interface::Odbc && executor.driver_path.is_none()),
        "executor.dsn requires ODBC and conflicts with driver_path"
    );
    ensure!(
        matches!(executor.interface, Interface::Jdbc | Interface::Dpi)
            || (target.user_env.is_none() && target.password_env.is_none()),
        "user_env and password_env apply to JDBC and DPI"
    );
    ensure!(
        executor.interface != Interface::Dpi
            || (target.user_env.is_some() && target.password_env.is_some()),
        "DPI requires target.user_env and target.password_env"
    );
    Ok(())
}

fn read_env(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("missing target environment variable {name}"))
}

fn optional_env(cmd: &mut Command, key: &str, value: Option<&OsStr>) {
    if let Some(value) = value {
        cmd.env(key, value);
    } else {
        cmd.env_remove(key);
    }
}

fn connection_string(executor: &Executor, target: String) -> String {
    if executor.interface == Interface::Odbc {
        let selector = executor.dsn.as_deref().map(|s| ("DSN", s)).or_else(|| {
            executor
                .driver_path
                .as_deref()?
                .to_str()
                .map(|p| ("DRIVER", p))
        });
        if let Some((key, value)) = selector {
            return format!("{key}={{{}}};{target}", value.replace('}', "}}"));
        }
    }
    target
}

pub fn apply(cmd: &mut Command, config: &Config) -> Result<()> {
    let executor = &config.executor;
    let target = &config.target;
    optional_env(
        cmd,
        "PLAYBACK_AUTO_COMMIT",
        config
            .replay
            .auto_commit
            .map(|v| OsStr::new(if v { "true" } else { "false" })),
    );
    optional_env(
        cmd,
        "PLAYBACK_DRIVER",
        executor.driver_path.as_deref().map(Path::as_os_str),
    );
    optional_env(cmd, "PLAYBACK_DSN", executor.dsn.as_deref().map(OsStr::new));
    cmd.env("PLAYBACK_MODULE", executor.module.as_deref().unwrap_or(""));
    cmd.env(
        "PLAYBACK_PROVIDER_TYPE",
        executor.provider_type.as_deref().unwrap_or(""),
    );
    cmd.env(
        "PLAYBACK_CONNECTION",
        connection_string(executor, read_env(&target.connection_env)?),
    );
    for (key, name) in [
        ("PLAYBACK_USER", &target.user_env),
        ("PLAYBACK_PASSWORD", &target.password_env),
    ] {
        let value = name.as_deref().map(read_env).transpose()?;
        optional_env(cmd, key, value.as_deref().map(OsStr::new));
    }
    Ok(())
}
