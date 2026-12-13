// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Runtime configuration tests (spec §3.3, §18.2 item 13).
//!
//! The tests use `tempfile::TempDir` only; they never read or write the user's default data
//! directory.

use tempfile::TempDir;

use nature_core::bootstrap::{Config, default_data_dir};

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
