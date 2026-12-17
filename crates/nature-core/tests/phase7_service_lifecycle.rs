// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 7 service lifecycle acceptance tests.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use nature_core::adapters::http::health_router;
use nature_core::adapters::storage::sqlite::ledger::SqliteTaskLedger;
use nature_core::adapters::storage::sqlite::{migration_delta_after_second_run, open};
use nature_core::bootstrap::service_config_from_values;
use nature_core::contracts::errors::StorageError;
use nature_core::contracts::ports::ServiceHealth;
use nature_core::runtime::service_lifecycle::{
    ServiceLifecycle, ServiceShutdownHook, StorageReadiness,
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

struct AlwaysReady;

#[async_trait::async_trait]
impl ServiceHealth for AlwaysReady {
    async fn ready(&self) -> Result<(), StorageError> {
        Ok(())
    }
}

struct NeverReady;

#[async_trait::async_trait]
impl ServiceHealth for NeverReady {
    async fn ready(&self) -> Result<(), StorageError> {
        Err(StorageError::Unavailable {
            reason: "storage unavailable".to_string(),
        })
    }
}

#[derive(Default)]
struct RecordingHook {
    steps: Arc<std::sync::Mutex<Vec<&'static str>>>,
    delay: Option<Duration>,
}

#[async_trait::async_trait]
impl ServiceShutdownHook for RecordingHook {
    async fn shutdown(&self) {
        if let Some(delay) = self.delay {
            tokio::time::sleep(delay).await;
        }
        self.steps
            .lock()
            .expect("record shutdown step")
            .push("hook");
    }
}

async fn readiness() -> Arc<StorageReadiness> {
    let temp = tempfile::TempDir::new().expect("temporary directory");
    let pool = open(&temp.path().join("nature.db"))
        .await
        .expect("open SQLite");
    migration_delta_after_second_run(&pool)
        .await
        .expect("run migrations");
    Arc::new(StorageReadiness::new(Arc::new(
        nature_core::runtime::task_manager::TaskManager::new(Arc::new(SqliteTaskLedger::new(pool))),
    )))
}

#[tokio::test]
async fn a01_liveness_and_readiness_are_distinguished() {
    let ready = health_router(Arc::new(AlwaysReady))
        .oneshot(Request::get("/readyz").body(Body::empty()).unwrap())
        .await
        .expect("readiness request");
    assert_eq!(ready.status(), StatusCode::OK);

    let not_ready = health_router(Arc::new(NeverReady))
        .oneshot(Request::get("/readyz").body(Body::empty()).unwrap())
        .await
        .expect("readiness request");
    assert_eq!(not_ready.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a01_storage_backed_readiness_uses_the_task_boundary() {
    let readiness = readiness().await;
    readiness.ready().await.expect("valid storage is ready");
}

#[tokio::test]
async fn a02_startup_and_graceful_shutdown_run_in_order() {
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let steps = Arc::new(std::sync::Mutex::new(Vec::new()));
    let background_steps = steps.clone();
    let hook_steps = steps.clone();
    let hook = Arc::new(RecordingHook {
        steps: hook_steps,
        delay: None,
    });
    let shutdown = CancellationToken::new();
    let service = ServiceLifecycle::new(axum::Router::new(), Arc::new(AlwaysReady))
        .with_shutdown_timeout(Duration::from_secs(1))
        .unwrap()
        .with_task(move |token| {
            let background_steps = background_steps.clone();
            Box::pin(async move {
                token.cancelled().await;
                background_steps
                    .lock()
                    .expect("record background step")
                    .push("background");
            })
        })
        .with_hook(hook);

    let run = tokio::spawn(service.serve(bind, shutdown.clone()));
    tokio::time::sleep(Duration::from_millis(20)).await;
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(1), run)
        .await
        .expect("service stops")
        .expect("service task")
        .expect("clean shutdown");
    assert_eq!(*steps.lock().unwrap(), ["background", "hook"]);
}

#[tokio::test]
async fn a04_shutdown_timeout_is_bounded_and_classified() {
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let hook = Arc::new(RecordingHook {
        steps: Arc::new(std::sync::Mutex::new(Vec::new())),
        delay: Some(Duration::from_secs(2)),
    });
    let shutdown = CancellationToken::new();
    let service = ServiceLifecycle::new(axum::Router::new(), Arc::new(AlwaysReady))
        .with_shutdown_timeout(Duration::from_millis(30))
        .unwrap()
        .with_hook(hook);

    let run = tokio::spawn(service.serve(bind, shutdown.clone()));
    shutdown.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), run)
        .await
        .expect("shutdown is bounded")
        .expect("service task");
    assert!(matches!(
        result,
        Err(nature_core::runtime::service_lifecycle::ServiceLifecycleError::ShutdownTimeout)
    ));
}

#[tokio::test]
async fn a06_background_task_ignoring_cancellation_is_aborted_at_the_deadline() {
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let shutdown = CancellationToken::new();
    let service = ServiceLifecycle::new(axum::Router::new(), Arc::new(AlwaysReady))
        .with_shutdown_timeout(Duration::from_millis(200))
        .unwrap()
        // Simulates a task that never observes its token, e.g. blocked in a foreign call.
        .with_task(|_token| Box::pin(std::future::pending()));

    let run = tokio::spawn(service.serve(bind, shutdown.clone()));
    shutdown.cancel();
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("shutdown stays bounded")
        .expect("service task");
    assert!(matches!(
        result,
        Err(nature_core::runtime::service_lifecycle::ServiceLifecycleError::ShutdownTimeout)
    ));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the deadline, not the stuck task, must end shutdown"
    );
}

#[tokio::test]
async fn a07_forced_stop_still_aborts_everything_and_runs_hooks() {
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let steps = Arc::new(std::sync::Mutex::new(Vec::new()));
    let hook = Arc::new(RecordingHook {
        steps: steps.clone(),
        delay: None,
    });
    let shutdown = CancellationToken::new();
    let service = ServiceLifecycle::new(axum::Router::new(), Arc::new(AlwaysReady))
        .with_shutdown_timeout(Duration::from_millis(200))
        .unwrap()
        .with_task(|_token| Box::pin(std::future::pending()))
        .with_task(|_token| Box::pin(std::future::pending()))
        .with_hook(hook);

    let run = tokio::spawn(service.serve(bind, shutdown.clone()));
    shutdown.cancel();
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("shutdown stays bounded")
        .expect("service task");
    assert!(matches!(
        result,
        Err(nature_core::runtime::service_lifecycle::ServiceLifecycleError::ShutdownTimeout)
    ));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "stuck tasks must not extend shutdown past the bound"
    );
    assert_eq!(
        *steps.lock().expect("record shutdown step"),
        vec!["hook"],
        "resource-release hooks still run after a forced stop"
    );
}

#[tokio::test]
async fn a05_service_configuration_is_validated() {
    assert!(service_config_from_values(Some("127.0.0.1:8080"), Some("10")).is_ok());
    assert!(service_config_from_values(Some("not-an-address"), None).is_err());
    assert!(service_config_from_values(None, Some("not-a-number")).is_err());
    assert!(service_config_from_values(None, Some("0")).is_err());
}

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

struct ObservingHook {
    dropped: Arc<AtomicBool>,
    steps: Arc<std::sync::Mutex<Vec<&'static str>>>,
}

#[async_trait::async_trait]
impl ServiceShutdownHook for ObservingHook {
    async fn shutdown(&self) {
        let observed = self.dropped.load(Ordering::SeqCst);
        self.steps
            .lock()
            .expect("record shutdown step")
            .push(if observed {
                "hook:task_dropped"
            } else {
                "hook:task_alive"
            });
    }
}

#[tokio::test]
async fn a08_hooks_run_only_after_aborted_tasks_are_dropped() {
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let dropped = Arc::new(AtomicBool::new(false));
    let steps = Arc::new(std::sync::Mutex::new(Vec::new()));
    let shutdown = CancellationToken::new();
    let task_flag = dropped.clone();
    let service = ServiceLifecycle::new(axum::Router::new(), Arc::new(AlwaysReady))
        .with_shutdown_timeout(Duration::from_millis(200))
        .unwrap()
        .with_task(move |_token| {
            Box::pin(async move {
                let _guard = DropFlag(task_flag);
                std::future::pending().await
            })
        })
        .with_hook(Arc::new(ObservingHook {
            dropped: dropped.clone(),
            steps: steps.clone(),
        }));

    let run = tokio::spawn(service.serve(bind, shutdown.clone()));
    shutdown.cancel();
    let result = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("shutdown stays bounded")
        .expect("service task");
    assert!(matches!(
        result,
        Err(nature_core::runtime::service_lifecycle::ServiceLifecycleError::ShutdownTimeout)
    ));
    assert!(
        dropped.load(Ordering::SeqCst),
        "the aborted task finished its cancellation"
    );
    assert_eq!(
        *steps.lock().expect("record shutdown step"),
        vec!["hook:task_dropped"],
        "resource-release hooks must not race the destructor of an aborted task"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a09_hooks_still_run_when_an_aborted_task_never_yields() {
    let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let steps = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (blocking_started, blocking_started_rx) = tokio::sync::oneshot::channel();
    let shutdown = CancellationToken::new();
    let service = ServiceLifecycle::new(axum::Router::new(), Arc::new(AlwaysReady))
        .with_shutdown_timeout(Duration::from_millis(200))
        .unwrap()
        // Blocks a worker thread in user code: abort() cannot stop it before it returns.
        .with_task(|_token| {
            Box::pin(async move {
                let _ = blocking_started.send(());
                std::thread::sleep(Duration::from_millis(1500));
            })
        })
        // A realistic hook awaits its own I/O; it must get a budget after the drain.
        .with_hook(Arc::new(RecordingHook {
            steps: steps.clone(),
            delay: Some(Duration::from_millis(50)),
        }));

    let run = tokio::spawn(service.serve(bind, shutdown.clone()));
    // The drain can only be exhausted if the task is already blocked when shutdown starts.
    blocking_started_rx
        .await
        .expect("the blocking task reports that it is about to block");
    shutdown.cancel();
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .expect("shutdown stays bounded")
        .expect("service task");
    assert!(matches!(
        result,
        Err(nature_core::runtime::service_lifecycle::ServiceLifecycleError::ShutdownTimeout)
    ));
    assert_eq!(
        *steps.lock().expect("record shutdown step"),
        vec!["hook"],
        "hooks must still get their own budget after the cancellation drain is exhausted"
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "a task blocked in user code must not extend shutdown past the bound"
    );
}
