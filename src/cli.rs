use crate::{
    check,
    config::{Config, Interface},
    replay,
    report::Counts,
};
use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, ValueEnum};
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(
    name = "playback",
    bin_name = "playback",
    version,
    about = "Replay DuckDB SQL records against Dameng"
)]
#[command(group(clap::ArgGroup::new("action").required(true).args(["config", "list_interfaces", "dameng_plugin_info", "init", "completion"])))]
struct Cli {
    /// Run a replay using this TOML configuration.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Validate the ordered input without opening a target connection.
    #[arg(long, requires = "config")]
    check: bool,

    /// Create a JSON Lines replay journal or a complete offline check report.
    #[arg(long, requires = "config", value_name = "FILE")]
    report: Option<PathBuf>,

    /// Print the available executor interfaces.
    #[arg(long)]
    list_interfaces: bool,

    /// Create a replay configuration from the shipped example.
    #[arg(long, value_name = "FILE")]
    init: Option<PathBuf>,

    /// Generate a completion script for the standalone executable.
    #[arg(long, value_enum)]
    completion: Option<clap_complete::Shell>,

    /// Override the RUST_LOG filter with one verbosity level.
    #[arg(long, value_parser = ["off", "error", "warn", "info", "debug", "trace"])]
    log_level: Option<String>,

    /// Append diagnostic logs to a file.
    #[arg(long, value_name = "FILE")]
    log_file: Option<PathBuf>,

    /// Print offline metadata for the dm plugin manager.
    #[arg(long, hide = true)]
    dameng_plugin_info: bool,
}

fn init_logging(level: Option<&str>, file: Option<&Path>) -> Result<()> {
    let mut logger = env_logger::Builder::new();
    if let Some(level) = level {
        logger.parse_filters(level);
    } else {
        logger.parse_env(env_logger::Env::default().default_filter_or("info"));
    }
    if let Some(path) = file {
        let log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .context("open log file")?;
        logger.target(env_logger::Target::Pipe(Box::new(log)));
    }
    logger.init();
    Ok(())
}

async fn run_config(file: &Path, check: bool, report: Option<&Path>) -> Result<()> {
    let config = Config::load(file, check)?;
    if check {
        return check::run(&config, report).await;
    }
    let Counts {
        records,
        executions,
    } = replay::run(&config, report).await?;
    if executions == records {
        println!("completed: {records} records");
    } else {
        println!("completed: {records} records ({executions} executions)");
    }
    Ok(())
}

pub async fn run() -> Result<()> {
    let cli = Cli::parse();
    if cli.dameng_plugin_info {
        print!("{}", include_str!("../dm-plugin.toml"));
        return Ok(());
    }
    init_logging(cli.log_level.as_deref(), cli.log_file.as_deref())?;
    if let Some(file) = cli.config {
        return run_config(&file, cli.check, cli.report.as_deref()).await;
    }
    if let Some(shell) = cli.completion {
        clap_complete::generate(shell, &mut Cli::command(), "playback", &mut io::stdout());
    } else if let Some(path) = cli.init {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .context("create new configuration")?;
        file.write_all(include_bytes!("../replay.example.toml"))?;
    } else if cli.list_interfaces {
        let names = Interface::value_variants()
            .iter()
            .map(|interface| interface.to_possible_value().unwrap().get_name().to_owned())
            .collect::<Vec<_>>();
        println!("{}", names.join(" "));
    }
    Ok(())
}
