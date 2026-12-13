// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Composition tests: what the runtime can actually reach after wiring (spec §3.2 item 6).
//!
//! These assertions are deliberately about **ids**, not about whether the agent binaries happen to
//! be installed: registration must not depend on the host, or the same build would report different
//! capabilities on different machines. Whether `npx` exists is `health_check`'s question.

use tempfile::TempDir;

use nature_core::bootstrap::{Composition, Config, build};
use nature_core::contracts::models::{EngineKind, Lane};
use nature_core::contracts::ports::SessionOptions;

fn composition() -> (TempDir, Composition) {
    let dir = TempDir::new().expect("temporary directory");
    let config = Config::new(dir.path());
    let composition = build(&config);
    (dir, composition)
}

#[test]
fn the_acp_presets_are_registered() {
    let (_dir, composition) = composition();

    assert_eq!(
        composition.engine_ids(),
        ["acp:claude-code", "acp:codex"],
        "the two ACP agents this phase supports must be reachable by id"
    );
}

#[test]
fn every_registered_id_parses_as_an_engine_id() {
    let (_dir, composition) = composition();

    for id in composition.engine_ids() {
        let (kind, name) = EngineKind::from_id(id)
            .unwrap_or_else(|| panic!("registered engine `{id}` is malformed"));
        assert_eq!(kind, EngineKind::Acp, "`{id}` must be an ACP engine");
        assert!(
            !name.is_empty(),
            "the `<name>` half of `{id}` must not be empty"
        );
    }
}

#[test]
fn routing_and_fallback_come_from_configuration_not_from_the_wiring() {
    let dir = TempDir::new().expect("temporary directory");
    let config = Config::new(dir.path());
    let composition = build(&config);

    // The registry never rewrites the routing table: what the config said is what the router uses.
    assert_eq!(composition.routing(), config.routing());
    assert_eq!(composition.fallback(), config.fallback());
    assert_eq!(
        composition.routing().for_lane(Lane::Chat),
        "llm:openai",
        "the chat lane default is the model-provider engine"
    );
    assert_eq!(
        composition.routing().for_lane(Lane::Task),
        "acp:claude-code",
        "the task lane default is an ACP agent"
    );
}

/// The chat lane defaults to an engine that is not registered in this phase. Asking for it must
/// produce a diagnosed error, not a panic and not a silent substitution.
#[tokio::test]
async fn an_unregistered_engine_fails_with_its_id() {
    let (dir, composition) = composition();
    let options = SessionOptions {
        lane: Lane::Chat,
        workdir: dir.path().display().to_string(),
        ..SessionOptions::default()
    };

    let error = match composition.router().create_session(options).await {
        Ok(_) => panic!("llm:openai is not registered in this phase"),
        Err(error) => error,
    };

    assert!(
        error.to_string().contains("llm:openai"),
        "the failure must name the engine that is missing: {error}"
    );
}
