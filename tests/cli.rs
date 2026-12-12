mod common;
use common::{fixture, replay};
use std::{fs, process::Command};

#[test]
fn rust_is_controller_only() {
    let binary = env!("CARGO_BIN_EXE_playback");
    let list = Command::new(binary)
        .arg("--list-interfaces")
        .output()
        .unwrap();
    let interfaces = String::from_utf8(list.stdout).unwrap();
    assert_eq!(interfaces.split_whitespace().count(), 7);
    assert!(!interfaces.split_whitespace().any(|i| i == "rust"));
    let dir = fixture("create table events(seq int, sql varchar)");
    let file = dir.path().join("run.toml");
    let config = fs::read_to_string(&file)
        .unwrap()
        .replace("interface = \"python\"", "interface = \"rust\"");
    fs::write(file, config).unwrap();
    assert!(!replay(dir.path()).status.success());
}

#[test]
fn standalone_cli_metadata_and_usage() {
    for (flag, expected, success) in [
        ("--help", "--config <FILE>", true),
        ("--version", env!("CARGO_PKG_VERSION"), true),
        ("--dameng-plugin-info", "@guangl/playback", true),
        ("--invalid", "Usage: playback", false),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_playback"))
            .arg(flag)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success);
        let message = if success { out.stdout } else { out.stderr };
        assert!(
            String::from_utf8_lossy(&message).contains(expected),
            "{flag}: {}",
            String::from_utf8_lossy(&message)
        );
    }
}

#[test]
fn clap_rejects_missing_and_conflicting_actions() {
    for args in [
        &[][..],
        &["--list-interfaces", "--config", "absent.toml"][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_playback"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("Usage: playback"));
    }
}

#[test]
fn installed_cli_scaffold() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_playback"))
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap()
    };
    let metadata = run(&["--dameng-plugin-info", "--log-file", "missing/dir/log"]);
    assert!(metadata.status.success());
    assert!(metadata.stderr.is_empty());
    let info: toml::Table = toml::from_str(std::str::from_utf8(&metadata.stdout).unwrap()).unwrap();
    assert_eq!(info["api_version"].as_integer(), Some(1));
    assert_eq!(info["id"].as_str(), Some("@guangl/playback"));
    assert_eq!(info["command"].as_str(), Some("playback"));
    assert_eq!(info["version"].as_str(), Some(env!("CARGO_PKG_VERSION")));
    assert!(run(&["--init", "cfg"]).status.success());
    assert_eq!(
        fs::read(dir.path().join("cfg")).unwrap(),
        include_bytes!("../replay.example.toml")
    );
    fs::write(dir.path().join("cfg"), "local").unwrap();
    assert!(!run(&["--init", "cfg"]).status.success());
    assert_eq!(fs::read(dir.path().join("cfg")).unwrap(), b"local");
    let completion = run(&["--completion", "powershell"]);
    assert!(
        String::from_utf8(completion.stdout)
            .unwrap()
            .contains("Register-ArgumentCompleter")
    );
    assert!(
        !run(&[
            "--config",
            "missing",
            "--log-level",
            "debug",
            "--log-file",
            "replay.log"
        ])
        .status
        .success()
    );
    assert!(
        fs::read_to_string(dir.path().join("replay.log"))
            .unwrap()
            .contains("locate replay configuration")
    );
}

#[test]
fn installed_binary_keeps_the_public_command_name() {
    let dir = tempfile::tempdir().unwrap();
    let installed = dir
        .path()
        .join(format!("plugin-abc{}", std::env::consts::EXE_SUFFIX));
    let binary = env!("CARGO_BIN_EXE_playback");
    fs::copy(binary, &installed).unwrap();
    for arg in ["--help", "--invalid"] {
        let direct = Command::new(binary).arg(arg).output().unwrap();
        let plugin = Command::new(&installed).arg(arg).output().unwrap();
        assert_eq!(direct.status.code(), plugin.status.code());
        assert_eq!(direct.stdout, plugin.stdout);
        assert_eq!(direct.stderr, plugin.stderr);
    }
}
