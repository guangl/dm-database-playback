mod config;
mod executor;
mod replay;

use anyhow::{Result, bail};
use std::path::Path;

fn main() -> std::process::ExitCode {
    if let Err(e) = run() {
        eprintln!("playback: {e:#}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--dameng-plugin-info" => println!(
            "api_version = 1\nid = \"@guangl/playback\"\ncommand = \"playback\"\nname = \"SQL playback\"\ndescription = \"Replay DuckDB SQL records against Dameng\"\nversion = \"{}\"",
            env!("CARGO_PKG_VERSION")
        ),
        [flag] if flag == "--help" || flag == "-h" => {
            println!("playback --config FILE\nplayback --list-interfaces")
        }
        [flag] if flag == "--version" => println!("playback {}", env!("CARGO_PKG_VERSION")),
        [flag] if flag == "--list-interfaces" => {
            println!("jdbc python nodejs csharp dpi odbc go")
        }
        [flag, file] if flag == "--config" => replay::run(config::Config::load(Path::new(file))?)?,
        _ => bail!("usage: playback --config FILE (see --help)"),
    }
    Ok(())
}
