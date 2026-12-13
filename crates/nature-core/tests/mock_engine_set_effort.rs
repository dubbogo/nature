// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! `set_effort` 降级语义测试（规格 §2.3、§17.1）。
//!
//! 用一个最小 Mock Engine 验证契约本身可被实现，并且：
//!
//! - Engine 不支持动态档位时，`set_effort` 返回 `Ok(())` 且不生效；
//! - 这种「接受但不生效」不会破坏 Session —— 后续 `prompt` 仍然可用；
//! - Engine 声明支持时，档位真正被记录下来。

use std::sync::Mutex;

use async_trait::async_trait;
use nature_core::contracts::errors::AgentError;
use nature_core::contracts::events::AgentEvent;
use nature_core::contracts::models::{EffortTier, Lane};
use nature_core::contracts::ports::{AgentEnginePort, AgentSession, SessionOptions};
use tokio::sync::mpsc;

/// 记录「最近一次真正生效的档位」。`None` 表示设置被忽略。
type AppliedTier = std::sync::Arc<Mutex<Option<EffortTier>>>;

struct MockSession {
    id: String,
    supports_dynamic_effort: bool,
    applied: AppliedTier,
    closed: Mutex<bool>,
}

#[async_trait]
impl AgentSession for MockSession {
    fn session_id(&self) -> &str {
        &self.id
    }

    async fn prompt(
        &self,
        input: String,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<String, AgentError> {
        if *self.closed.lock().expect("closed lock poisoned") {
            return Err(AgentError::SessionClosed {
                session_id: self.id.clone(),
            });
        }

        let _ = event_tx
            .send(AgentEvent::TextDelta {
                text: input.clone(),
            })
            .await;

        let _ = event_tx.send(AgentEvent::Completed).await;

        Ok(input)
    }

    async fn set_effort(&self, tier: EffortTier) -> Result<(), AgentError> {
        if self.supports_dynamic_effort {
            *self.applied.lock().expect("applied lock poisoned") = Some(tier);
        } else {
            // 规格 §2.3：不支持时忽略本次设置，仍然返回 Ok(())，不中断会话。
            tracing::debug!(
                engine_session = %self.id,
                effort = %tier,
                "engine does not support dynamic effort; request ignored"
            );
        }

        Ok(())
    }

    async fn cancel(&self) -> Result<(), AgentError> {
        Ok(())
    }

    async fn close(&self) -> Result<(), AgentError> {
        *self.closed.lock().expect("closed lock poisoned") = true;
        Ok(())
    }
}

struct MockEngine {
    supports_dynamic_effort: bool,
    applied: AppliedTier,
}

#[async_trait]
impl AgentEnginePort for MockEngine {
    fn id(&self) -> &'static str {
        "mock:engine"
    }

    async fn create_session(
        &self,
        options: SessionOptions,
    ) -> Result<Box<dyn AgentSession>, AgentError> {
        Ok(Box::new(MockSession {
            id: format!("mock-session-{}", options.lane.as_str()),
            supports_dynamic_effort: self.supports_dynamic_effort,
            applied: self.applied.clone(),
            closed: Mutex::new(false),
        }))
    }

    async fn health_check(&self) -> Result<(), AgentError> {
        Ok(())
    }

    fn supports_dynamic_effort(&self) -> bool {
        self.supports_dynamic_effort
    }
}

fn engine(supports_dynamic_effort: bool) -> (MockEngine, AppliedTier) {
    let applied = AppliedTier::default();
    (
        MockEngine {
            supports_dynamic_effort,
            applied: applied.clone(),
        },
        applied,
    )
}

#[tokio::test]
async fn unsupported_engine_accepts_effort_without_applying_it() {
    let (engine, applied) = engine(false);
    assert!(!engine.supports_dynamic_effort());

    let session = engine
        .create_session(SessionOptions::default())
        .await
        .expect("create_session 应成功");

    session
        .set_effort(EffortTier::High)
        .await
        .expect("不支持动态档位时也必须返回 Ok(())");

    assert_eq!(*applied.lock().unwrap(), None, "档位不应生效");
    assert_eq!(session.session_id(), "mock-session-chat");
}

#[tokio::test]
async fn unsupported_effort_does_not_break_the_session() {
    let (engine, applied) = engine(false);
    let session = engine
        .create_session(SessionOptions::default())
        .await
        .expect("create_session 应成功");

    session.set_effort(EffortTier::High).await.unwrap();

    let (tx, mut rx) = mpsc::channel(4);
    let reply = session
        .prompt("hello".to_string(), tx)
        .await
        .expect("降级不应影响后续 Prompt");

    assert_eq!(reply, "hello");
    assert_eq!(*applied.lock().unwrap(), None);

    let first = rx.recv().await.expect("应收到事件");
    assert_eq!(first.kind(), "text_delta");
    let second = rx.recv().await.expect("应收到结束事件");
    assert!(second.is_terminal());
}

#[tokio::test]
async fn supported_engine_records_the_requested_tier() {
    let (engine, applied) = engine(true);
    assert!(engine.supports_dynamic_effort());

    let session = engine
        .create_session(SessionOptions {
            lane: Lane::Task,
            effort: EffortTier::Low,
            ..SessionOptions::default()
        })
        .await
        .expect("create_session 应成功");

    session.set_effort(EffortTier::High).await.unwrap();
    assert_eq!(*applied.lock().unwrap(), Some(EffortTier::High));
}

#[tokio::test]
async fn closed_session_rejects_prompt() {
    let (engine, _applied) = engine(true);
    let session = engine
        .create_session(SessionOptions::default())
        .await
        .expect("create_session 应成功");

    session.close().await.unwrap();

    let (tx, _rx) = mpsc::channel(1);
    let err = session
        .prompt("hello".to_string(), tx)
        .await
        .expect_err("关闭后不应再接受 Prompt");

    assert!(matches!(err, AgentError::SessionClosed { .. }));
}
