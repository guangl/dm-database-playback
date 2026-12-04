use crate::{
    config::{Config, Interface},
    replay,
};
use anyhow::Result;
use clap::{Parser, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "playback",
    version,
    about = "Replay DuckDB SQL records against Dameng"
)]
#[group(required = true, multiple = false)]
struct Cli {
    /// Run a replay using this TOML configuration.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Print the available executor interfaces.
    #[arg(long)]
    list_interfaces: bool,

    /// Print offline metadata for the dm plugin manager.
    #[arg(long, hide = true)]
    dameng_plugin_info: bool,
}

pub async fn run() -> Result<()> {
    let cli = Cli::parse();
    if let Some(file) = cli.config {
        let count = replay::run(Config::load(&file)?).await?;
        println!("completed: {count} records");
    } else if cli.list_interfaces {
        let names = Interface::value_variants()
            .iter()
            .map(|interface| interface.to_possible_value().unwrap().get_name().to_owned())
            .collect::<Vec<_>>();
        println!("{}", names.join(" "));
    } else {
        println!(concat!(
            "api_version = 1\nid = \"@guangl/playback\"\ncommand = \"playback\"\n",
            "name = \"SQL playback\"\ndescription = \"Replay DuckDB SQL records against Dameng\"\n",
            "version = \"",
            env!("CARGO_PKG_VERSION"),
            "\""
        ));
    }
    Ok(())
}
