use crate::config::{Config, Interface};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

pub fn command(c: &Config, temp: &Path) -> Result<Command> {
    let e = &c.executor;
    let runtime = |default: &str| Command::new(e.runtime.as_deref().unwrap_or(Path::new(default)));
    let driver = || {
        e.driver_path
            .as_deref()
            .context("executor.driver_path is required")
    };
    let runner = || {
        e.runner_path
            .as_deref()
            .context("executor.runner_path is required")
    };
    ensure!(
        e.dsn.is_none() || (matches!(e.interface, Interface::Odbc) && e.driver_path.is_none()),
        "executor.dsn requires ODBC and conflicts with driver_path"
    );
    ensure!(
        matches!(e.interface, Interface::Jdbc | Interface::Dpi)
            || (c.target.user_env.is_none() && c.target.password_env.is_none()),
        "user_env and password_env apply to JDBC and DPI"
    );
    let mut cmd = match e.interface {
        Interface::Python => {
            let mut p = runtime("python3");
            p.args(["-u", "-c", include_str!("../python/worker.py")]);
            p
        }
        Interface::Dpi | Interface::Odbc => {
            if matches!(e.interface, Interface::Dpi) {
                driver()?;
            }
            let mut native = Command::new(runner()?);
            if let Some(dsn) = &e.dsn {
                native.env("PLAYBACK_DSN", dsn);
            } else {
                native.env_remove("PLAYBACK_DSN");
            }
            native
        }
        Interface::Nodejs => {
            driver()?;
            let mut p = runtime("node");
            p.args([
                "--input-type=module",
                "-e",
                include_str!("../nodejs/worker.mjs"),
            ]);
            p
        }
        Interface::Jdbc => {
            let source = temp.join("PlaybackJdbc.java");
            fs::write(&source, include_str!("../java-jdbc/PlaybackJdbc.java"))?;
            let mut p = runtime("java");
            p.arg("--class-path").arg(driver()?).arg(source);
            p
        }
        Interface::Csharp => {
            driver()?;
            ensure!(e.provider_type.is_some(), "executor.provider_type required");
            let mut p = runtime("dotnet");
            p.arg(runner()?);
            p
        }
        Interface::Go => {
            driver()?;
            Command::new(runner()?)
        }
    };
    if let Some(path) = &e.driver_path {
        cmd.env("PLAYBACK_DRIVER", path);
    } else {
        cmd.env_remove("PLAYBACK_DRIVER");
    }
    cmd.env("PLAYBACK_MODULE", e.module.as_deref().unwrap_or(""));
    cmd.env(
        "PLAYBACK_PROVIDER_TYPE",
        e.provider_type.as_deref().unwrap_or(""),
    );
    let mut conn = std::env::var(&c.target.connection_env).with_context(|| {
        format!(
            "missing target environment variable {}",
            c.target.connection_env
        )
    })?;
    if matches!(e.interface, Interface::Odbc) {
        let selector = e.dsn.as_ref().map(|s| ("DSN", s.as_str())).or_else(|| {
            e.driver_path
                .as_ref()
                .and_then(|p| p.to_str())
                .map(|p| ("DRIVER", p))
        });
        if let Some((key, value)) = selector {
            conn = format!("{key}={{{}}};{conn}", value.replace('}', "}}"));
        }
    }
    for (key, var) in [
        ("PLAYBACK_USER", &c.target.user_env),
        ("PLAYBACK_PASSWORD", &c.target.password_env),
    ] {
        if let Some(var) = var {
            cmd.env(
                key,
                std::env::var(var)
                    .with_context(|| format!("missing target environment variable {var}"))?,
            );
        } else {
            ensure!(
                !matches!(e.interface, Interface::Dpi),
                "DPI requires target.user_env and target.password_env"
            );
            cmd.env_remove(key);
        }
    }
    cmd.env("PLAYBACK_CONNECTION", conn);
    Ok(cmd)
}
