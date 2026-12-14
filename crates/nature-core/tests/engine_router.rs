// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Routing behaviour (spec §2.2, RFC 0012 §3): the Lane decides the Engine, the binding is fixed
//! at creation time, and a fallback happens only when it is configured and never hides the
//! original failure.

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::mpsc;

use nature_core::adapters::engines::registry::EngineRegistry;
use nature_core::adapters::engines::router::RouterEngine;
use nature_core::contracts::errors::{AgentError, EngineError};
use nature_core::contracts::events::{AgentEvent, DomainEvent};
use nature_core::contracts::models::{EffortTier, Lane};
use nature_core::contracts::ports::{AgentEnginePort, AgentSession, SessionOptions};
use nature_core::kernel::routing::{EngineRouting, FallbackPolicy};

#[derive(Debug)]
struct FakeSession {
    id: String,
}

#[async_trait]
impl AgentSession for FakeSession {
    fn session_id(&self) -> &str {
        &self.id
    }

    async fn prompt(
        &self,
        _input: String,
        _event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<String, AgentError> {
        Ok(String::new())
    }

    async fn set_effort(&self, _tier: EffortTier) -> Result<(), AgentError> {
        Ok(())
    }

    async fn cancel(&self) -> Result<(), AgentError> {
        Ok(())
    }

    async fn close(&self) -> Result<(), AgentError> {
        Ok(())
    }
}

struct FakeEngine {
    id: &'static str,
    healthy: bool,
    /// When set, `create_session` fails with this error instead of returning a Session.
    create_error: Option<AgentError>,
    /// Session ids handed out so far, so a test can tell which Engine created the Session.
    created: std::sync::Mutex<Vec<String>>,
}

impl FakeEngine {
    fn new(id: &'static str, healthy: bool) -> Arc<Self> {
        Arc::new(Self {
            id,
            healthy,
            create_error: None,
            created: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn failing(id: &'static str, error: AgentError) -> Arc<Self> {
        Arc::new(Self {
            id,
            healthy: true,
            create_error: Some(error),
            created: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn created_sessions(&self) -> Vec<String> {
        self.created.lock().expect("lock is not poisoned").clone()
    }
}

#[async_trait]
impl AgentEnginePort for FakeEngine {
    fn id(&self) -> &'static str {
        self.id
    }

    async fn create_session(
        &self,
        _options: SessionOptions,
    ) -> Result<Box<dyn AgentSession>, AgentError> {
        if let Some(error) = &self.create_error {
            return Err(match error {
                AgentError::Cancelled => AgentError::Cancelled,
                AgentError::Timeout { millis } => AgentError::Timeout { millis: *millis },
                AgentError::Engine(EngineError::NotFound { engine }) => {
                    AgentError::Engine(EngineError::NotFound {
                        engine: engine.clone(),
                    })
                }
                other => panic!("unsupported error kind in fake engine: {other}"),
            });
        }
        let id = format!("{}-session", self.id);
        self.created
            .lock()
            .expect("lock is not poisoned")
            .push(id.clone());
        Ok(Box::new(FakeSession { id }))
    }

    async fn health_check(&self) -> Result<(), AgentError> {
        if self.healthy {
            Ok(())
        } else {
            Err(AgentError::EngineUnavailable {
                reason: "probe failed".to_string(),
            })
        }
    }
}

fn registry(engines: &[Arc<FakeEngine>]) -> Arc<EngineRegistry> {
    let mut registry = EngineRegistry::new();
    for engine in engines {
        registry
            .register(engine.clone() as Arc<dyn AgentEnginePort>)
            .expect("registration succeeds");
    }
    Arc::new(registry)
}

fn options(lane: Lane) -> SessionOptions {
    SessionOptions {
        lane,
        ..SessionOptions::default()
    }
}

fn router(
    registry: Arc<EngineRegistry>,
    routing: EngineRouting,
    fallback: FallbackPolicy,
) -> RouterEngine {
    RouterEngine::new(registry, routing, fallback)
}

#[tokio::test]
async fn each_lane_uses_its_configured_engine() {
    let chat = FakeEngine::new("llm:openai", true);
    let task = FakeEngine::new("acp:codex", true);
    let routing = EngineRouting::new("llm:openai", "acp:codex");
    let router = router(
        registry(&[chat.clone(), task.clone()]),
        routing,
        FallbackPolicy::default(),
    );

    let chat_session = router
        .create_session(options(Lane::Chat))
        .await
        .expect("chat session is created");
    assert_eq!(chat_session.engine_id(), "llm:openai");
    assert!(!chat_session.binding.is_fallback());
    assert_eq!(chat_session.binding.requested_engine_id, "llm:openai");

    let task_session = router
        .create_session(options(Lane::Task))
        .await
        .expect("task session is created");
    assert_eq!(task_session.engine_id(), "acp:codex");

    assert_eq!(chat.created_sessions(), vec!["llm:openai-session"]);
    assert_eq!(task.created_sessions(), vec!["acp:codex-session"]);
}

#[tokio::test]
async fn unregistered_engine_fails_without_a_fallback() {
    let chat = FakeEngine::new("llm:openai", true);
    let routing = EngineRouting::new("llm:openai", "acp:claude-code");
    let router = router(registry(&[chat]), routing, FallbackPolicy::default());

    let error = router
        .create_session(options(Lane::Task))
        .await
        .expect_err("no engine is registered for the task lane");

    assert_eq!(
        error,
        AgentError::Engine(EngineError::NotFound {
            engine: "acp:claude-code".to_string()
        })
    );
}

#[tokio::test]
async fn unhealthy_engine_falls_back_and_reports_the_event() {
    let broken = FakeEngine::new("acp:claude-code", false);
    let substitute = FakeEngine::new("acp:codex", true);
    let routing = EngineRouting::new("acp:codex", "acp:claude-code");
    let fallback = FallbackPolicy::new(None, Some("acp:codex".to_string()));
    let (events_tx, mut events_rx) = mpsc::channel(4);
    let router = router(
        registry(&[broken.clone(), substitute.clone()]),
        routing,
        fallback,
    )
    .with_event_sink(events_tx);

    let routed = router
        .create_session(options(Lane::Task))
        .await
        .expect("the fallback engine is healthy");

    assert_eq!(routed.engine_id(), "acp:codex");
    assert_eq!(routed.binding.requested_engine_id, "acp:claude-code");
    assert!(routed.binding.is_fallback());
    assert_eq!(substitute.created_sessions(), vec!["acp:codex-session"]);
    assert!(
        broken.created_sessions().is_empty(),
        "an unhealthy engine must not be asked for a session"
    );

    let event = events_rx
        .try_recv()
        .expect("the fallback must be observable as a domain event");
    match event {
        DomainEvent::EngineFallback {
            session_id,
            lane,
            requested,
            used,
            reason,
        } => {
            assert_eq!(session_id.as_str(), "acp:codex-session");
            assert_eq!(lane, Lane::Task);
            assert_eq!(requested, "acp:claude-code");
            assert_eq!(used, "acp:codex");
            assert!(
                reason.contains("probe failed"),
                "reason must carry the original failure: {reason}"
            );
        }
        other => panic!("expected an engine fallback event, got {other:?}"),
    }
}

#[tokio::test]
async fn fallback_failure_reports_the_original_error() {
    let broken = FakeEngine::new("acp:claude-code", false);
    let also_broken = FakeEngine::new("acp:codex", false);
    let routing = EngineRouting::new("llm:openai", "acp:claude-code");
    let fallback = FallbackPolicy::new(None, Some("acp:codex".to_string()));
    let router = router(registry(&[broken, also_broken]), routing, fallback);

    let error = router
        .create_session(options(Lane::Task))
        .await
        .expect_err("both engines are unhealthy");

    assert_eq!(
        error,
        AgentError::EngineUnavailable {
            reason: "probe failed".to_string()
        },
        "the caller must see why the configured engine failed, not why the substitute did"
    );
}

#[tokio::test]
async fn fallback_is_per_lane() {
    let chat = FakeEngine::new("llm:openai", false);
    let task = FakeEngine::new("acp:codex", true);
    let routing = EngineRouting::new("llm:openai", "acp:codex");
    // Only the chat lane may fall back; the task lane must not inherit that permission.
    let fallback = FallbackPolicy::new(None, Some("acp:codex".to_string()));
    assert_eq!(fallback.target(Lane::Chat), None);
    assert_eq!(fallback.target(Lane::Task), Some("acp:codex"));
    let router = router(registry(&[chat, task]), routing, fallback);

    let error = router
        .create_session(options(Lane::Chat))
        .await
        .expect_err("chat engine is unhealthy and has no fallback");

    assert!(matches!(error, AgentError::EngineUnavailable { .. }));
}

#[tokio::test]
async fn a_closed_event_sink_does_not_block_session_creation() {
    let broken = FakeEngine::new("acp:claude-code", false);
    let substitute = FakeEngine::new("acp:codex", true);
    let routing = EngineRouting::new("acp:codex", "acp:claude-code");
    let fallback = FallbackPolicy::new(None, Some("acp:codex".to_string()));
    let (events_tx, events_rx) = mpsc::channel(1);
    drop(events_rx);
    let router =
        router(registry(&[broken, substitute]), routing, fallback).with_event_sink(events_tx);

    let routed = router
        .create_session(options(Lane::Task))
        .await
        .expect("a missing listener must not fail the session");

    assert_eq!(routed.engine_id(), "acp:codex");
}

#[tokio::test]
async fn a_cancelled_create_session_is_not_fallback_eligible() {
    let cancelled = FakeEngine::failing("acp:claude-code", AgentError::Cancelled);
    let substitute = FakeEngine::new("acp:codex", true);
    let routing = EngineRouting::new("acp:claude-code", "acp:claude-code");
    let fallback = FallbackPolicy::new(Some("acp:codex".to_string()), None);
    let router = router(registry(&[cancelled, substitute]), routing, fallback);

    let error = router
        .create_session(options(Lane::Chat))
        .await
        .expect_err("a cancelled request must surface as cancellation");

    assert!(matches!(error, AgentError::Cancelled));
}

#[tokio::test]
async fn a_permission_denial_is_not_fallback_eligible() {
    let denied = FakeEngine::failing(
        "acp:claude-code",
        AgentError::Engine(EngineError::NotFound {
            engine: "acp:claude-code".to_string(),
        }),
    );
    let substitute = FakeEngine::new("acp:codex", true);
    let routing = EngineRouting::new("acp:claude-code", "acp:claude-code");
    let fallback = FallbackPolicy::new(Some("acp:codex".to_string()), None);
    let router = router(registry(&[denied, substitute]), routing, fallback);

    let error = router
        .create_session(options(Lane::Chat))
        .await
        .expect_err("an engine error must surface as that engine's error");

    assert!(matches!(
        error,
        AgentError::Engine(EngineError::NotFound { .. })
    ));
}

#[tokio::test]
async fn a_session_creation_failure_does_not_reach_the_fallback_engine() {
    let cancelled = FakeEngine::failing("acp:claude-code", AgentError::Cancelled);
    let substitute = FakeEngine::new("acp:codex", true);
    let routing = EngineRouting::new("acp:claude-code", "acp:claude-code");
    let fallback = FallbackPolicy::new(Some("acp:codex".to_string()), None);
    let router = router(
        registry(&[cancelled, substitute.clone()]),
        routing,
        fallback,
    );

    let _ = router.create_session(options(Lane::Chat)).await;

    assert!(
        substitute.created_sessions().is_empty(),
        "the substitute engine must not receive a session request"
    );
}
