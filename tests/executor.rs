mod common;
use common::{fixture, replay};
use std::fs;
#[cfg(unix)]
use std::process::Command;

#[test]
fn rejects_missing_driver_before_connecting() {
    let dir = fixture("create table events(seq int,sql varchar)");
    let file = dir.path().join("run.toml");
    let config = fs::read_to_string(&file)
        .unwrap()
        .replace("module = \"sqlite3\"", "driver_path = \"missing\"");
    fs::write(file, config).unwrap();
    let out = replay(dir.path());
    assert!(!out.status.success());
    assert!(!dir.path().join("out.db").exists());
}

#[test]
#[cfg(unix)]
fn dispatches_each_interface_with_its_configured_driver() {
    use std::os::unix::fs::PermissionsExt;
    let dir = fixture(
        "create table events(seq int, sql varchar); insert into events values (1,'select 1')",
    );
    let path = dir.path();
    fs::write(path.join("driver"), "").unwrap();
    let runner = path.join("probe");
    fs::write(
        &runner,
        r#"#!/usr/bin/env python3
import os,sys
from pathlib import Path
mode=os.environ['TEST_INTERFACE']
driver=str(Path(os.environ['TEST_BASE'])/'driver')
args=sys.argv[1:]
if mode=='jdbc':
    assert args[:2]==['--class-path',driver] and Path(args[2]).is_file()
elif mode=='nodejs':
    assert '--input-type=module' in args
elif mode=='csharp':
    assert args==[str(Path(os.environ['TEST_BASE'])/'probe')]
    assert os.environ['PLAYBACK_PROVIDER_TYPE']=='Test.Provider'
elif mode=='dpi':
    assert os.environ['PLAYBACK_USER']=='test' and os.environ['PLAYBACK_PASSWORD']=='secret'
elif mode.startswith('odbc'):
    selector='DSN={sample}}name}' if mode=='odbc-dsn' else 'DRIVER={'+driver+'}'
    assert os.environ['PLAYBACK_CONNECTION']==selector+';target'
if mode!='odbc-dsn':
    assert os.environ['PLAYBACK_DRIVER']==driver
print('READY test',flush=True)
assert bytes.fromhex(input())==b'select 1'
print('OK',flush=True)
"#,
    )
    .unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    for mode in ["jdbc", "nodejs", "csharp", "dpi", "odbc", "odbc-dsn", "go"] {
        let interface = mode.split('-').next().unwrap();
        let selector = if mode == "odbc-dsn" {
            "dsn='sample}name'"
        } else {
            "driver_path='driver'"
        };
        let credentials = if mode == "dpi" {
            "user_env='TEST_USER'\npassword_env='TEST_PASSWORD'"
        } else {
            ""
        };
        let config = format!(
            "[source]\ndatabase='input.duckdb'\ntable='events'\n[executor]\ninterface='{interface}'\n{selector}\nruntime='./probe'\nrunner_path='probe'\nprovider_type='Test.Provider'\n[target]\nconnection_env='TEST_TARGET'\n{credentials}"
        );
        fs::write(path.join("run.toml"), config).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_playback"))
            .arg("--config")
            .arg(path.join("run.toml"))
            .env("TEST_BASE", path.canonicalize().unwrap())
            .env("TEST_INTERFACE", mode)
            .env("TEST_TARGET", "target")
            .env("TEST_USER", "test")
            .env("TEST_PASSWORD", "secret")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "completed: 1 records"
        );
    }
}

#[test]
fn invalid_executor_configuration_reports_specific_cause() {
    let dir = fixture("create table events(seq int,sql varchar)");
    let file = dir.path().join("run.toml");
    for (executor, target, expected) in [
        (
            "interface='python'\ndsn='DSN'",
            "connection_env='PLAYBACK_TEST_TARGET'",
            "executor.dsn requires ODBC",
        ),
        (
            "interface='go'",
            "connection_env='PLAYBACK_TEST_TARGET'\nuser_env='X'",
            "user_env and password_env apply",
        ),
        (
            "interface='python'",
            "connection_env='ABSENT_PLAYBACK_TEST_VARIABLE'",
            "missing target environment variable",
        ),
        (
            "interface='dpi'\ndriver_path='input.duckdb'\nrunner_path='input.duckdb'",
            "connection_env='PLAYBACK_TEST_TARGET'",
            "DPI requires",
        ),
        (
            "interface='jdbc'\ndriver_path='input.duckdb'",
            "connection_env='PLAYBACK_TEST_TARGET'\npassword_env='ABSENT_PLAYBACK_TEST_VARIABLE'",
            "missing target environment variable",
        ),
    ] {
        fs::write(&file,format!("[source]\ndatabase='input.duckdb'\ntable='events'\n[executor]\n{executor}\n[target]\n{target}")).unwrap();
        let out = replay(dir.path());
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{:?}",
            out.stderr
        );
    }
}
