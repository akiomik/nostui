//! What a fresh install says when there is no configuration to start from
//! ([#113](https://github.com/akiomik/nostui/issues/113)).
//!
//! Driven through the built binary rather than by calling `Config::new`: the directory
//! comes from `NOSTUI_CONFIG` through a `LazyLock` read once per process, so a unit test
//! setting that variable would race every other test in its binary for the first read.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use assert_cmd::Command;
use nostr_sdk::prelude::Keys;
use nostui::Result;
use predicates::str::contains;

/// Matches `tests/cli.rs`: nothing here should take a measurable amount of time, and a
/// regression that hangs is worth a failure rather than a silent `cargo test`.
const RUN_TIMEOUT: Duration = Duration::from_secs(30);

/// Never created: `Config::new` asks whether each name exists, and a path that is not
/// there answers no for all of them. Named apart from `tests/cli.rs`'s, which `cargo
/// nextest` runs at the same time as this one.
fn config_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("first-run-config-that-is-not-there")
}

/// Somewhere for `initialize_logging` to open its file before the configuration is read,
/// so these runs do not write into the data directory of whoever runs the tests. One per
/// case, because the cases in this file run as threads of one binary and the log is
/// truncated at every start.
fn data_dir(case: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("first-run-data-{case}"))
}

#[test]
fn a_missing_configuration_says_where_to_put_one_and_what_to_write_in_it() -> Result<()> {
    let config_dir = config_dir();

    // The log assertions at the end need the file this run writes, and two things stand
    // between them and it. `CARGO_TARGET_TMPDIR` outlives a run, so a previous green
    // run's log would be read in place of a missing one — which is the case most worth
    // catching, since a `NOSTUI_DATA` that stopped being honoured would send the binary
    // at the real data directory while every stderr assertion carried on passing. And
    // `initialize_logging` reads `RUST_LOG` ahead of `NOSTUI_LOGLEVEL` and its own
    // default, so what the runner exported decides whether anything is written at all.
    match fs::remove_dir_all(data_dir("missing")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }

    Command::cargo_bin("nostui")?
        .timeout(RUN_TIMEOUT)
        .env("NOSTUI_CONFIG", &config_dir)
        .env("NOSTUI_DATA", data_dir("missing"))
        .env("RUST_LOG", "nostui=error")
        .assert()
        .failure()
        // No `NO_COLOR`: this report is `color_eyre`'s, which colours it either way, and
        // every substring below sits away from the escapes.
        .stderr(contains(config_dir.display().to_string()))
        // The whole phrase: `contains("config.json")` matches `config.json5` too.
        .stderr(contains("Write config.json in that directory"))
        .stderr(contains("{\"key\": \"nsec1...\"}"))
        .stderr(contains("An npub instead of an nsec"));

    // The snippet rather than a line count, which would also fail for an unrelated event
    // logged before this one. It is a copy of prose in another file, but one the stderr
    // assertion above spells too — reworded, that fails first rather than this quietly
    // stopping.
    let log = fs::read_to_string(data_dir("missing").join("nostui.log"))?;

    assert!(
        log.contains(&config_dir.display().to_string()),
        "the log should name the directory, got: {log}"
    );
    assert!(
        !log.contains(r#"{"key": "nsec1..."}"#),
        "the instructions belong on the terminal, not in the log: {log}"
    );

    Ok(())
}

/// `NOSTUI_CONFIG` set to nothing is set as far as `env::var` is concerned, and was once
/// taken for a path, which sent nostui at the working directory
/// ([#580](https://github.com/akiomik/nostui/issues/580)).
///
/// Linux only, where `HOME` alone decides the platform directory once the variable that
/// can override it is gone. The reading of the variable itself has a test on every
/// platform, in `src/utils/paths.rs`.
#[cfg(target_os = "linux")]
#[test]
fn a_blank_directory_variable_means_the_platform_directory() -> Result<()> {
    let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("first-run-blank-home");
    fs::create_dir_all(&home)?;

    Command::cargo_bin("nostui")?
        .timeout(RUN_TIMEOUT)
        .current_dir(&home)
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env("NOSTUI_CONFIG", "")
        .env("NOSTUI_DATA", "")
        .arg("--version")
        .assert()
        .success()
        .stdout(contains(format!(
            "Config directory: {}\n",
            home.join(".config/nostui").display()
        )))
        .stdout(contains(format!(
            "Data directory: {}",
            home.join(".local/share/nostui").display()
        )));

    Ok(())
}

/// A file where the data directory should be, rather than one without permissions: that
/// stops everybody, and permissions do not stop root.
#[test]
fn a_data_directory_that_cannot_be_written_is_named_after_any_missing_configuration() -> Result<()>
{
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("first-run-unwritable");
    fs::create_dir_all(&directory)?;
    let data_dir = directory.join("a-file");
    fs::write(&data_dir, "")?;
    // Any valid key: nostui stops before it signs in with it.
    fs::write(
        directory.join("config.json"),
        format!(
            r#"{{"key": "{}"}}"#,
            Keys::generate().secret_key().to_secret_hex()
        ),
    )?;
    let nostui = |config_dir: &Path| -> Result<Command> {
        let mut command = Command::cargo_bin("nostui")?;
        command
            .timeout(RUN_TIMEOUT)
            .env("NOSTUI_CONFIG", config_dir)
            .env("NOSTUI_DATA", &data_dir);
        Ok(command)
    };

    nostui(&directory)?
        .assert()
        .failure()
        .stderr(contains(data_dir.join("nostui.log").display().to_string()))
        .stderr(contains("set NOSTUI_DATA"));
    nostui(&config_dir())?
        .assert()
        .failure()
        .stderr(contains("No configuration file found"));

    Ok(())
}
