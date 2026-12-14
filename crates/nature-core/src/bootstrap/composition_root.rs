// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! The single place where concrete adapters are wired to the core (spec §3.2 item 6).
//!
//! `main.rs` may only name `contracts` and `bootstrap`; every construction order decision lives
//! here so there is exactly one file to read when asking "which Engine runs what?".
//!
//! Phase 1 statement: the registry starts **empty** until the engine adapters land, and filling
//! it is this file's job. An empty registry is not a silent success: a Session request fails with
//! `engine <id> is not registered`, which is exactly what should happen before an adapter exists.

use std::sync::Arc;

use tokio::sync::mpsc;

use crate::adapters::engines::registry::EngineRegistry;
use crate::adapters::engines::router::RouterEngine;
use crate::contracts::events::DomainEvent;
use crate::contracts::ports::AgentEnginePort;
use crate::kernel::routing::{EngineRouting, FallbackPolicy};

use super::Config;

/// Assembled runtime: the router plus the ids it can reach.
#[derive(Debug)]
pub struct Composition {
    router: RouterEngine,
    engine_ids: Vec<&'static str>,
    routing: EngineRouting,
    fallback: FallbackPolicy,
    /// Receiver of the fallback event stream. Phase 3 replaces this with the real bus, but
    /// the wiring stays here: a consumer that drops the receiver only loses events, it never
    /// blocks Session creation (the sink is best-effort by design).
    events: mpsc::Receiver<DomainEvent>,
}

impl Composition {
    /// Router for creating Sessions.
    pub fn router(&self) -> &RouterEngine {
        &self.router
    }

    /// Ids of the registered Engines, sorted.
    pub fn engine_ids(&self) -> &[&'static str] {
        &self.engine_ids
    }

    /// Routing table the runtime was assembled with.
    pub fn routing(&self) -> &EngineRouting {
        &self.routing
    }

    /// Fallback policy the runtime was assembled with.
    pub fn fallback(&self) -> &FallbackPolicy {
        &self.fallback
    }

    /// Receiver of the fallback event stream.
    pub fn events(&mut self) -> &mut mpsc::Receiver<DomainEvent> {
        &mut self.events
    }
}

/// Builds the runtime from configuration.
pub fn build(config: &Config) -> Composition {
    let registry = build_registry();
    let routing = config.routing().clone();
    let fallback = config.fallback().clone();
    let engine_ids = registry.ids();
    let (event_tx, event_rx) = mpsc::channel::<DomainEvent>(64);
    let router = RouterEngine::new(Arc::new(registry), routing.clone(), fallback.clone())
        .with_event_sink(event_tx);
    Composition {
        router,
        engine_ids,
        routing,
        fallback,
        events: event_rx,
    }
}

/// Engines this phase can offer.
///
/// Deliberately empty: the ACP and model-provider adapters are separate changes, and registering
/// a placeholder engine here would make `health_check` lie about what the binary can do.
fn build_registry() -> EngineRegistry {
    let mut registry = EngineRegistry::new();
    for engine in registered_engines() {
        // A duplicate or malformed id can only come from this file, so failing loudly is correct.
        registry
            .register(engine)
            .expect("engines registered by the composition root must have unique valid ids");
    }
    registry
}

/// Concrete Engines available in this phase.
fn registered_engines() -> Vec<Arc<dyn AgentEnginePort>> {
    Vec::new()
}
