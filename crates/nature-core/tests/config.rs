// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runtime configuration tests (spec §3.3, §18.2 item 13).
//!
//! The tests use `tempfile::TempDir` for every path they need; they never read or write the
//! user's default data directory, and the home-variable tests inject the environment instead of
//! mutating the process environment.

use std::ffi::OsStr;
use std::path::Path;

use tempfile::TempDir;

use nature_core::bootstrap::{Config, ConfigError, default_data_dir, default_data_dir_from};

#[test]
fn database_path_lives_under_data_dir() {
    let dir = TempDir::new().expect("create temporary directory");
    let config = Config::new(dir.path());

    assert_eq!(config.data_dir(), dir.path());
    assert_eq!(config.database_path(), dir.path().join("nature.db"));
    assert!(
        !config.database_path().exists(),
        "loading configuration must not create any file"
    );
}

#[test]
fn explicit_data_dir_is_not_rewritten() {
    let dir = TempDir::new().expect("create temporary directory");
    let nested = dir.path().join("custom").join("workspace");

    let config = Config::new(&nested);
    assert_eq!(config.data_dir(), nested.as_path());
    assert_eq!(config.database_path(), nested.join("nature.db"));
}

#[test]
fn absolute_home_produces_an_absolute_data_dir() {
    let home = TempDir::new().expect("create temporary directory");
    let data_dir =
        default_data_dir_from(Some(home.path().as_os_str()), None).expect("home resolves");

    assert_eq!(data_dir, home.path().join(".nature").join("workspace"));
    assert!(
        data_dir.is_absolute(),
        "data directory must be absolute, got {}",
        data_dir.display()
    );
}

/// The Git Bash case: `HOME=/c/Users/alex` is not absolute on Windows, and joins onto the current
/// drive there. A relative home must therefore never be used as the base directory.
#[test]
fn relative_home_is_skipped_when_userprofile_is_absolute() {
    let profile = TempDir::new().expect("create temporary directory");
    let data_dir = default_data_dir_from(
        Some(OsStr::new("c/Users/alex")),
        Some(profile.path().as_os_str()),
    )
    .expect("USERPROFILE resolves");

    assert_eq!(data_dir, profile.path().join(".nature").join("workspace"));
    assert!(data_dir.is_absolute());
}

/// A relative home with no fallback is an error, not a path relative to the working directory.
#[test]
fn relative_home_alone_is_rejected() {
    let error = default_data_dir_from(Some(OsStr::new("c/Users/alex")), None)
        .expect_err("relative home must not be accepted");

    match error {
        ConfigError::RelativeHome { env, path } => {
            assert_eq!(env, "HOME");
            assert_eq!(path, "c/Users/alex");
        }
        other => panic!("expected RelativeHome, got {other:?}"),
    }
}

/// Windows picks `USERPROFILE` first because Git Bash exports `HOME` in a form that is not a
/// valid absolute Windows path. POSIX keeps `HOME` authoritative.
#[test]
fn platform_decides_which_home_wins() {
    let profile = TempDir::new().expect("create temporary directory");
    let git_bash_home = OsStr::new("/c/Users/alex");

    let data_dir = default_data_dir_from(Some(git_bash_home), Some(profile.path().as_os_str()))
        .expect("a home is available");

    if cfg!(windows) {
        assert_eq!(data_dir, profile.path().join(".nature").join("workspace"));
    } else {
        assert_eq!(
            data_dir,
            Path::new(git_bash_home).join(".nature").join("workspace")
        );
    }
    assert!(data_dir.is_absolute());
}

#[test]
fn empty_home_value_is_ignored() {
    let profile = TempDir::new().expect("create temporary directory");
    let data_dir = default_data_dir_from(Some(OsStr::new("")), Some(profile.path().as_os_str()))
        .expect("USERPROFILE resolves");

    assert_eq!(data_dir, profile.path().join(".nature").join("workspace"));
}

#[test]
fn missing_home_variables_is_an_error() {
    assert_eq!(default_data_dir_from(None, None), Err(ConfigError::NoHome));
}

#[test]
fn default_data_dir_ends_with_nature_workspace() {
    match default_data_dir() {
        Ok(path) => {
            assert!(
                path.ends_with(".nature/workspace"),
                "default data directory should be ~/.nature/workspace, got {}",
                path.display()
            );
            assert!(
                path.is_absolute(),
                "default data directory should be an absolute path"
            );
        }
        Err(_) => {
            // Without HOME / USERPROFILE (rare) no default is built; that degradation is
            // expected and nothing is asserted.
        }
    }
}
