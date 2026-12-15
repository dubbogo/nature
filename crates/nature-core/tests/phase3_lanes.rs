// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 3 runtime behavior (spec section 17.3).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use nature_core::contracts::errors::{AgentError, ToolError};
use nature_core::contracts::events::AgentEvent;
use nature_core::contracts::models::{EffortTier, SessionId, TaskId};
use nature_core::contracts::ports::{
    AgentEnginePort, AgentSession, SessionOptions, ToolCallRequest, ToolExecutor,
};
use nature_core::kernel::tool_registry::{
    InternalToolRegistry, InternalToolSpec, LaneScope, SideEffect,
};
use nature_core::runtime::chat_lane::ChatLane;
use nature_core::runtime::task_lane::{TaskClass, TaskLane, TaskRunner, TaskSpec};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct MockEngine {
    prompt_started: Arc<Notify>,
    release: Arc<Notify>,
}

#[async_trait]
impl AgentEnginePort for MockEngine {
    fn id(&self) -> &str {
        "mock:engine"
    }

    async fn create_session(
        &self,
        _options: SessionOptions,
    ) -> Result<Box<dyn AgentSession>, AgentError> {
        Ok(Box::new(MockSession {
            prompt_started: Arc::clone(&self.prompt_started),
            release: Arc::clone(&self.release),
        }))
    }

    async fn health_check(&self) -> Result<(), AgentError> {
        Ok(())
    }
}

struct MockSession {
    prompt_started: Arc<Notify>,
    release: Arc<Notify>,
}

#[async_trait]
impl AgentSession for MockSession {
    fn session_id(&self) -> &str {
        "session"
    }

    async fn prompt(
        &self,
        input: String,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<String, AgentError> {
        self.prompt_started.notify_one();
        if input == "cancel" {
            return Err(AgentError::Cancelled);
        }
        self.release.notified().await;
        let _ = event_tx.send(AgentEvent::Completed).await;
        Ok(input)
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

#[derive(Clone)]
struct CountingTool {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl ToolExecutor for CountingTool {
    async fn execute(
        &self,
        request: &ToolCallRequest,
    ) -> Result<nature_core::contracts::ports::ToolCallOutcome, ToolError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(nature_core::contracts::ports::ToolCallOutcome {
            ok: true,
            output_json: request.arguments_json.clone(),
        })
    }
}

#[derive(Clone)]
struct CountingRunner {
    concurrent: Arc<AtomicUsize>,
    started: Arc<Mutex<Vec<TaskId>>>,
    gate: Arc<Notify>,
}

#[async_trait]
impl TaskRunner for CountingRunner {
    async fn run(&self, spec: TaskSpec, cancel: CancellationToken) -> Result<String, AgentError> {
        self.started
            .lock()
            .expect("runner state is not poisoned")
            .push(spec.task_id.clone());
        if cancel.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let active = self.concurrent.fetch_add(1, Ordering::SeqCst) + 1;
        if active == 1 {
            self.gate.notified().await;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
        self.concurrent.fetch_sub(1, Ordering::SeqCst);
        Ok(spec.input)
    }
}

fn tool_registry() -> InternalToolRegistry {
    let mut registry = InternalToolRegistry::new();
    registry
        .register(InternalToolSpec {
            name: "chat.read".to_string(),
            description: "Read from chat".to_string(),
            lane_scope: LaneScope::ChatOnly,
            permission_level: nature_core::contracts::permissions::PermissionLevel::AutoAllow,
            side_effect: SideEffect::None,
            required_scopes: BTreeSet::new(),
        })
        .expect("chat tool is valid");
    registry
        .register(InternalToolSpec {
            name: "task.write".to_string(),
            description: "Write from task".to_string(),
            lane_scope: LaneScope::TaskOnly,
            permission_level: nature_core::contracts::permissions::PermissionLevel::AutoAllow,
            side_effect: SideEffect::Potential,
            required_scopes: BTreeSet::new(),
        })
        .expect("task tool is valid");
    registry
}

#[tokio::test]
async fn chat_same_session_refuses_second_prompt_without_queueing() {
    let engine = MockEngine {
        prompt_started: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    };
    let chat = ChatLane::new(
        Arc::new(engine.clone()),
        ".".into(),
        tool_registry(),
        Arc::new(CountingTool {
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    let session = SessionId::new("session-1");
    let first = chat
        .prompt(session.clone(), "first".into())
        .await
        .expect("first prompt starts");
    engine.prompt_started.notified().await;

    let second = chat.prompt(session.clone(), "second".into()).await;
    assert!(matches!(second, Err(AgentError::SessionBusy { .. })));

    engine.release.notify_one();
    assert_eq!(
        first.result().await.expect("first prompt succeeds"),
        "first"
    );

    let second = chat
        .prompt(session, "second".into())
        .await
        .expect("second prompt starts after first");
    engine.release.notify_one();
    assert_eq!(
        second.result().await.expect("second prompt succeeds"),
        "second"
    );
}

#[tokio::test]
async fn chat_different_sessions_run_concurrently() {
    let engine = MockEngine {
        prompt_started: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    };
    let chat = ChatLane::new(
        Arc::new(engine.clone()),
        ".".into(),
        tool_registry(),
        Arc::new(CountingTool {
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    let first = chat
        .prompt(SessionId::new("a"), "a".into())
        .await
        .expect("first session starts");
    let second = chat
        .prompt(SessionId::new("b"), "b".into())
        .await
        .expect("second session starts");
    engine.prompt_started.notified().await;
    engine.prompt_started.notified().await;

    engine.release.notify_one();
    engine.release.notify_one();
    assert_eq!(first.result().await.expect("first session succeeds"), "a");
    assert_eq!(second.result().await.expect("second session succeeds"), "b");
}

#[tokio::test]
async fn chat_write_tool_is_rejected_at_execution_layer() {
    let calls = Arc::new(AtomicUsize::new(0));
    let chat = ChatLane::new(
        Arc::new(MockEngine {
            prompt_started: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
        }),
        ".".into(),
        tool_registry(),
        Arc::new(CountingTool {
            calls: Arc::clone(&calls),
        }),
    );
    let request = ToolCallRequest {
        call_id: "call-1".into(),
        normalized_name: "task.write".into(),
        arguments_json: "{}".into(),
    };
    let error = chat
        .execute_tool(&request)
        .await
        .expect_err("write tool is denied");
    assert!(matches!(error, AgentError::Permission(_)));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn chat_read_tool_reaches_executor() {
    let calls = Arc::new(AtomicUsize::new(0));
    let chat = ChatLane::new(
        Arc::new(MockEngine {
            prompt_started: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
        }),
        ".".into(),
        tool_registry(),
        Arc::new(CountingTool {
            calls: Arc::clone(&calls),
        }),
    );
    let request = ToolCallRequest {
        call_id: "call-1".into(),
        normalized_name: "chat.read".into(),
        arguments_json: "{}".into(),
    };
    chat.execute_tool(&request)
        .await
        .expect("chat tool executes");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

fn task(task_id: &str, class: TaskClass, resource: &str) -> TaskSpec {
    TaskSpec {
        task_id: TaskId::new(task_id),
        class,
        resource_keys: BTreeSet::from([resource.to_string()]),
        input: task_id.to_string(),
    }
}

#[tokio::test]
async fn task_lane_uses_class_limits_and_conflict_skipping() {
    let runner = CountingRunner {
        concurrent: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(Mutex::new(Vec::new())),
        gate: Arc::new(Notify::new()),
    };
    let lane = TaskLane::with_limits(Arc::new(runner.clone()), 1, 1, 1).expect("valid limits");
    let first = lane
        .submit(task("fast-1", TaskClass::Fast, "a"))
        .expect("first task queues");
    let conflicting = lane
        .submit(task("fast-2", TaskClass::Fast, "a"))
        .expect("conflicting task queues");
    let nonconflicting = lane
        .submit(task("fast-3", TaskClass::Fast, "b"))
        .expect("nonconflicting task queues");

    let lane_for_wait = lane.clone();
    let waiter = tokio::spawn(async move {
        lane_for_wait.run_until_idle(CancellationToken::new()).await;
    });
    tokio::time::sleep(Duration::from_millis(10)).await;
    runner.gate.notify_one();

    assert_eq!(
        first.result().await.expect("first task succeeds").as_str(),
        "fast-1"
    );
    assert_eq!(
        nonconflicting
            .result()
            .await
            .expect("third task succeeds")
            .as_str(),
        "fast-3"
    );
    assert_eq!(
        conflicting
            .result()
            .await
            .expect("conflicting task eventually runs")
            .as_str(),
        "fast-2"
    );
    waiter.await.expect("scheduler exits");
}

#[tokio::test]
async fn task_lane_dispatch_reaches_task_runner() {
    let runner = CountingRunner {
        concurrent: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(Mutex::new(Vec::new())),
        gate: Arc::new(Notify::new()),
    };
    let task_lane = TaskLane::new(Arc::new(runner.clone()));
    let chat = ChatLane::new(
        Arc::new(MockEngine {
            prompt_started: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
        }),
        ".".into(),
        tool_registry(),
        Arc::new(CountingTool {
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    )
    .with_task_lane(task_lane.clone());
    let handle = chat
        .dispatch_task(task("task-1", TaskClass::Workspace, "work"))
        .expect("task dispatches");

    let waiter = tokio::spawn(async move {
        task_lane.run_until_idle(CancellationToken::new()).await;
    });
    runner.gate.notify_one();
    assert_eq!(
        handle
            .result()
            .await
            .expect("dispatched task runs")
            .as_str(),
        "task-1"
    );
    waiter.await.expect("scheduler exits");
    assert_eq!(
        runner
            .started
            .lock()
            .expect("runner state is not poisoned")
            .len(),
        1
    );
}

#[tokio::test]
async fn chat_cancellation_returns_prompt_result() {
    let engine = MockEngine {
        prompt_started: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    };
    let chat = ChatLane::new(
        Arc::new(engine.clone()),
        ".".into(),
        tool_registry(),
        Arc::new(CountingTool {
            calls: Arc::new(AtomicUsize::new(0)),
        }),
    );
    let mut prompt = chat
        .prompt(SessionId::new("session"), "first".into())
        .await
        .expect("prompt starts");
    engine.prompt_started.notified().await;
    prompt.cancel();
    assert!(matches!(prompt.wait().await, Err(AgentError::Cancelled)));
    engine.release.notify_one();
    let _ = prompt.result().await;
}

#[tokio::test]
async fn task_lane_cancellation_removes_task_from_scheduler() {
    let runner = CountingRunner {
        concurrent: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(Mutex::new(Vec::new())),
        gate: Arc::new(Notify::new()),
    };
    let lane = TaskLane::new(Arc::new(runner.clone()));
    let first = lane
        .submit(task("task-1", TaskClass::Heavy, "resource"))
        .expect("task queues");
    first.cancel();

    let waiter = tokio::spawn(async move {
        lane.run_until_idle(CancellationToken::new()).await;
    });
    assert!(matches!(first.result().await, Err(AgentError::Cancelled)));
    waiter.await.expect("scheduler exits");
    assert!(
        runner
            .started
            .lock()
            .expect("runner state is not poisoned")
            .is_empty()
    );
}

#[tokio::test]
async fn task_lane_conflict_does_not_starve_later_work() {
    let runner = CountingRunner {
        concurrent: Arc::new(AtomicUsize::new(0)),
        started: Arc::new(Mutex::new(Vec::new())),
        gate: Arc::new(Notify::new()),
    };
    let lane = TaskLane::with_limits(Arc::new(runner.clone()), 1, 1, 1).expect("valid limits");
    let blocking = lane
        .submit(task("blocker", TaskClass::Fast, "resource"))
        .expect("blocking task queues");
    let skipped = lane
        .submit(task("conflict", TaskClass::Fast, "resource"))
        .expect("conflicting task queues");
    let next = lane
        .submit(task("next", TaskClass::Fast, "other"))
        .expect("nonconflicting task queues");

    tokio::time::sleep(Duration::from_millis(2)).await;
    runner.gate.notify_one();
    assert_eq!(
        next.result()
            .await
            .expect("later nonconflicting task runs")
            .as_str(),
        "next"
    );
    assert_eq!(
        blocking
            .result()
            .await
            .expect("blocking task runs")
            .as_str(),
        "blocker"
    );
    assert_eq!(
        skipped
            .result()
            .await
            .expect("skipped task eventually runs")
            .as_str(),
        "conflict"
    );

    let waiter = tokio::spawn(async move {
        lane.run_until_idle(CancellationToken::new()).await;
    });
    waiter.await.expect("scheduler exits");
}
