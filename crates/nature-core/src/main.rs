// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Executable entry point for nature.
//!
//! It only loads configuration and starts up (spec §3.2 item 7): it carries no business
//! logic and wires no adapters. Phase 0 has no runnable Engine, so startup only reports
//! the skeleton status.

#![forbid(unsafe_code)]

use anyhow::Context;

use nature_core::VERSION;
use nature_core::bootstrap::Config;

fn main() -> anyhow::Result<()> {
    let config = Config::from_env().context("failed to load runtime configuration")?;

    tracing::info!(
        version = VERSION,
        data_dir = %config.data_dir().display(),
        database = %config.database_path().display(),
        "nature starting (Phase 0: skeleton and contracts, no Engine)"
    );

    println!(
        "nature {VERSION} — Phase 0 skeleton; data_dir={}",
        config.data_dir().display()
    );

    Ok(())
}
