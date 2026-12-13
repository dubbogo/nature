// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Differential tests against the recorded Python oracle.
//!
//! Every directory under `tests/fixtures/` pairs an input tree (`tree/`) with the outputs the
//! original Python gate produced for it (`expected/`), recorded from
//! `scripts/check_architecture.py` at commit `a94a097`. See `FIXTURES.md` for provenance and for
//! the single documented normalisation applied to the oracle text.
//!
//! These tests need no Python interpreter: the expectations are recorded artefacts.

use std::path::{Path, PathBuf};
use std::process::Command;

use nature_archcheck::{Outcome, run};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn cases() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .expect("fixtures directory is readable")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("tree").is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| {
        panic!("cannot read {}: {error}", path.display());
    })
}

/// The only normalisation between oracle text and this port.
///
/// The Python gate told the reader to edit `check_architecture.py`; the Rust port names no file,
/// so the trailing file reference is dropped before comparing. Nothing else is relaxed: line
/// numbers, wording, ordering and counts are compared exactly.
fn normalize_oracle_text(text: &str) -> String {
    text.replace(" in check_architecture.py", "")
}

/// Compares one run against recorded expectations.
fn compare(
    outcome: &Outcome,
    expected_code: u8,
    expected_stdout: &str,
    expected_stderr: &str,
) -> Result<(), String> {
    if outcome.exit_code != expected_code {
        return Err(format!(
            "exit code: expected {expected_code}, got {}",
            outcome.exit_code
        ));
    }
    if outcome.stdout != expected_stdout {
        return Err(format!(
            "stdout differs:\n--- expected ---\n{expected_stdout}\n--- actual ---\n{}",
            outcome.stdout
        ));
    }
    if outcome.stderr != normalize_oracle_text(expected_stderr) {
        return Err(format!(
            "stderr differs:\n--- expected ---\n{}\n--- actual ---\n{}",
            normalize_oracle_text(expected_stderr),
            outcome.stderr
        ));
    }
    Ok(())
}

#[test]
fn every_fixture_matches_the_recorded_oracle() {
    let cases = cases();
    assert!(cases.len() >= 12, "fixture corpus shrank: {}", cases.len());

    let mut compared = 0;
    for case in cases {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        let expected_dir = case.join("expected");
        let expected_code: u8 = read(&expected_dir.join("exit_code"))
            .trim()
            .parse()
            .unwrap_or_else(|error| panic!("{name}: invalid exit code in expectation: {error}"));

        let outcome = run(&case.join("tree"));
        compare(
            &outcome,
            expected_code,
            &read(&expected_dir.join("stdout")),
            &read(&expected_dir.join("stderr")),
        )
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        compared += 1;
    }

    assert_eq!(compared, 12, "expected 12 fixtures to be compared");
}

/// Negative control for the comparator: a wrong exit code, stdout or stderr must be rejected.
#[test]
fn comparator_rejects_any_single_field_difference() {
    let expected = Outcome {
        exit_code: 0,
        stdout: "passed\n".to_string(),
        stderr: String::new(),
    };

    assert!(compare(&expected, 0, "passed\n", "").is_ok());
    assert!(compare(&expected, 1, "passed\n", "").is_err());
    assert!(compare(&expected, 0, "failed\n", "").is_err());
    assert!(compare(&expected, 0, "passed\n", "boom\n").is_err());
}

/// The real entry point: the binary, not just the library, must reproduce the oracle and turn a
/// violation into a non-zero exit code.
#[test]
fn binary_entry_point_reports_violations_and_exit_codes() {
    let fixtures = fixtures_dir();
    let binary = env!("CARGO_BIN_EXE_nature-archcheck");

    for (case, expected_code) in [
        ("c0_pass", "0"),
        ("v2_contracts_sqlx", "1"),
        ("v6_missing_src", "1"),
    ] {
        let tree = fixtures.join(case).join("tree");
        let output = Command::new(binary)
            .arg("--root")
            .arg(&tree)
            .output()
            .expect("binary runs");

        let code = output
            .status
            .code()
            .expect("process exited normally")
            .to_string();
        assert_eq!(code, expected_code, "{case}: unexpected exit code");

        let expected = read(&fixtures.join(case).join("expected").join("stderr"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stderr,
            normalize_oracle_text(&expected),
            "{case}: binary stderr differs from the oracle"
        );
    }
}
