// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Executable entry point for nature.
//!
//! It only loads configuration and starts up (spec §3.2 item 7): it carries no business logic and
//! names no adapter. Assembly lives in `bootstrap/composition_root.rs`; this file just reports what
//! was assembled, so a wiring mistake shows up in the startup line rather than in a prompt.

#![forbid(unsafe_code)]

use anyhow::Context;
use tokio_util::sync::CancellationToken;

use nature_core::VERSION;
use nature_core::bootstrap::{Config, build_persistent};

fn main() -> anyhow::Result<()> {
    let config = Config::from_env().context("failed to load runtime configuration")?;
    let shutdown = CancellationToken::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to start async runtime")?;
    let (mut composition, _outbox_publisher) = runtime
        .block_on(build_persistent(&config))
        .context("startup reconciliation failed")?;

    let mut service = composition
        .service()
        .expect("persistent composition wires the service lifecycle");
    service = service
        .with_shutdown_timeout(config.service().shutdown_timeout())
        .expect("configuration validates a positive shutdown timeout");

    let signal_shutdown = shutdown.clone();
    runtime.spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal_shutdown.cancel();
        }
    });

    tracing::info!(
        version = VERSION,
        data_dir = %config.data_dir().display(),
        database = %config.database_path().display(),
        engines = ?composition.engine_ids(),
        chat = %composition.routing().chat(),
        task = %composition.routing().task(),
        bind = %config.service().bind(),
        "nature starting (Phase 7 service lifecycle)"
    );

    tracing::debug!(
        user_status = %format!(
            "nature {VERSION} — Phase 7 service; data_dir={}, engines={}, chat={}, task={}",
            config.data_dir().display(),
            composition.engine_ids().len(),
            composition.routing().chat(),
            composition.routing().task(),
        ),
        "startup status is available through the protocol and health boundary"
    );

    let result = runtime
        .block_on(service.serve(config.service().bind(), shutdown))
        .map_err(|error| anyhow::anyhow!(error));
    // Runtime drop can wait indefinitely for blocking filesystem calls; keep process exit bounded.
    runtime.shutdown_timeout(config.service().shutdown_timeout());
    result
}
