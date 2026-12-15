// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Executable entry point for nature.
//!
//! It only loads configuration and starts up (spec §3.2 item 7): it carries no business logic and
//! names no adapter. Assembly lives in `bootstrap/composition_root.rs`; this file just reports what
//! was assembled, so a wiring mistake shows up in the startup line rather than in a prompt.

#![forbid(unsafe_code)]

use anyhow::Context;

use nature_core::VERSION;
use nature_core::bootstrap::{Config, build_persistent};

fn main() -> anyhow::Result<()> {
    let config = Config::from_env().context("failed to load runtime configuration")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to start async runtime")?;
    let (composition, _outbox_publisher) = runtime
        .block_on(build_persistent(&config))
        .context("startup reconciliation failed")?;

    tracing::info!(
        version = VERSION,
        data_dir = %config.data_dir().display(),
        database = %config.database_path().display(),
        engines = ?composition.engine_ids(),
        chat = %composition.routing().chat(),
        task = %composition.routing().task(),
        "nature starting (Phase 1: registry, router and the engine adapters; no interactive lane yet)"
    );

    println!(
        "nature {VERSION} — Phase 1 engines; data_dir={}, engines={}, chat={}, task={}",
        config.data_dir().display(),
        composition.engine_ids().len(),
        composition.routing().chat(),
        composition.routing().task(),
    );

    Ok(())
}
