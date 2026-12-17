// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 18 approval suspension and fail-closed resume (spec §10, §17.18).
//!
//! Failure injection is deterministic: tests seed the exact persisted state each failure point
//! leaves behind, or drive concurrent callers against one ticket, and never sleep.

use async_trait::async_trait;
use nature_core::adapters::storage::sqlite::approvals::SqliteApprovalRepository;
use nature_core::adapters::storage::sqlite::ledger::{SqliteOperationLedger, SqliteTaskLedger};
use nature_core::adapters::storage::sqlite::open;
use nature_core::adapters::storage::sqlite::resource_locks::SqliteResourceLockRepository;
use nature_core::adapters::storage::sqlite::sandbox_tickets::SqliteSandboxTicketRepository;
use nature_core::contracts::errors::{ApprovalError, StorageError};
use nature_core::contracts::models::{ApprovalId, AttemptId, OperationId, TaskId, TaskStatus};
use nature_core::contracts::ports::{
    ApprovalRecord, ApprovalRepository, OperationExecutionRequest, OperationRecord,
    OperationRepository, ResourceLeaseRequest, ResourceLockRepository, SandboxTicket,
    SandboxTicketRepository, TaskRepository, TaskTransition, TicketBinding, WorktreeSnapshot,
    WorktreeStatePort,
};
use nature_core::kernel::scoped_token::ScopedTokenManager;
use nature_core::runtime::approval_gate::{
    ApprovalGate, ApprovalOutcome, ApprovalRequest, ApprovalResume, ResumeOutcome, ResumeRequest,
    SnapshotValidator,
};
use nature_core::runtime::resource_lock::{ResourceLockManager, ResourceLockPolicy};
use sqlx::{SqlitePool, migrate};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const NOW: u64 = 10_000;
fn snapshot() -> WorktreeSnapshot {
    WorktreeSnapshot {
        head: "head".to_string(),
        state_hash: "state-hash".to_string(),
    }
}

async fn pool() -> (SqlitePool, TempDir) {
    let temp = TempDir::new().expect("temporary directory");
    let pool = open(&temp.path().join("nature.db"))
        .await
        .expect("open SQLite");
    migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    (pool, temp)
}

async fn seed_task(pool: &SqlitePool, task: &str, status: TaskStatus) {
    sqlx::query("INSERT OR IGNORE INTO sessions (id, created_at) VALUES ('session', 1)")
        .execute(pool)
        .await
        .expect("seed session");
    sqlx::query("INSERT INTO tasks (id, status, updated_at) VALUES (?, ?, 1)")
        .bind(task)
        .bind(status.as_str())
        .execute(pool)
        .await
        .expect("seed task");
    // `task` owns the fixed id the canonical binding uses; other tasks get their own.
    let attempt_id = if task == "task" {
        "attempt".to_string()
    } else {
        format!("attempt-{task}")
    };
    sqlx::query(
        "INSERT INTO attempts (id, task_id, session_id, reason, started_at) \
         VALUES (?, ?, 'session', 'initial', 1)",
    )
    .bind(attempt_id)
    .bind(task)
    .execute(pool)
    .await
    .expect("seed attempt");
}

async fn seed_approval(pool: &SqlitePool, task: &str, status: &str) {
    sqlx::query(
        "INSERT INTO approvals
         (id, task_id, attempt_id, status, worktree_head, snapshot_hash, created_at)
         VALUES ('approval', ?, 'attempt', ?, 'head', 'snapshot-hash', 1)",
    )
    .bind(task)
    .bind(status)
    .execute(pool)
    .await
    .expect("seed approval");
}

fn lock_request(task: &str, keys: &[&str], expires_at: u64) -> ResourceLeaseRequest {
    ResourceLeaseRequest {
        task_id: TaskId::new(task),
        keys: keys.iter().map(|key| (*key).to_string()).collect(),
        expires_at_millis: expires_at,
    }
}

fn record() -> ApprovalRecord {
    ApprovalRecord {
        approval_id: ApprovalId::new("approval"),
        task_id: TaskId::new("task"),
        attempt_id: AttemptId::new("attempt"),
        status: "requested".to_string(),
        worktree_head: snapshot().head,
        snapshot_hash: "snapshot-hash".to_string(),
        created_at_millis: 1,
    }
}

fn binding() -> TicketBinding {
    TicketBinding {
        task_id: TaskId::new("task"),
        attempt_id: AttemptId::new("attempt"),
        approval_id: ApprovalId::new("approval"),
        operation_id: OperationId::new("operation"),
        session_id: "session".to_string(),
        tool_name: "write_file".to_string(),
        args_hash: "args-hash".to_string(),
        workdir: ".".to_string(),
        snapshot_hash: "snapshot-hash".to_string(),
        allow_network: false,
    }
}

fn execution_request(ticket_id: &str, now: u64) -> OperationExecutionRequest {
    let binding = binding();
    OperationExecutionRequest {
        operation: OperationRecord {
            operation_id: binding.operation_id,
            task_id: binding.task_id,
            attempt_id: binding.attempt_id,
            tool_name: binding.tool_name,
            args_hash: binding.args_hash,
            status: "Pending".to_string(),
            result_json: None,
            created_at_millis: now,
            claimed_at_millis: None,
            completed_at_millis: None,
        },
        idempotency_key: None,
        ticket_id: ticket_id.to_string(),
        approval_id: binding.approval_id,
        session_id: binding.session_id,
        workdir: binding.workdir,
        snapshot_hash: binding.snapshot_hash,
        allow_network: binding.allow_network,
        event_kind: "OperationExecuting".to_string(),
        event_payload: "{}".to_string(),
        outbox_event_id: Some("operation-outbox".to_string()),
        outbox_topic: Some("operations".to_string()),
        timestamp_millis: now,
    }
}

async fn issue(pool: &SqlitePool, id: &str, expires_at: u64) {
    SqliteSandboxTicketRepository::new(pool.clone())
        .issue(SandboxTicket {
            id: id.to_string(),
            binding: binding(),
            expires_at_millis: expires_at,
        })
        .await
        .expect("issue ticket");
}

async fn count(pool: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar::<_, i64>(sql)
        .fetch_one(pool)
        .await
        .expect("count rows")
}

/// `[approvals, task_events, outbox, engine_configs, resource_locks]`.
async fn side_write_counts(pool: &SqlitePool) -> [i64; 5] {
    [
        count(pool, "SELECT COUNT(*) FROM approvals").await,
        count(pool, "SELECT COUNT(*) FROM task_events").await,
        count(pool, "SELECT COUNT(*) FROM outbox").await,
        count(pool, "SELECT COUNT(*) FROM engine_configs").await,
        count(pool, "SELECT COUNT(*) FROM resource_locks").await,
    ]
}

async fn task_status(pool: &SqlitePool, task: &str) -> String {
    sqlx::query_scalar::<_, String>("SELECT status FROM tasks WHERE id = ?")
        .bind(task)
        .fetch_one(pool)
        .await
        .expect("task status")
}

async fn ticket_consumed(pool: &SqlitePool, id: &str) -> Option<i64> {
    sqlx::query_scalar::<_, Option<i64>>("SELECT consumed_at FROM sandbox_tickets WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("ticket")
}

async fn task_locks(pool: &SqlitePool, task: &str) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM resource_locks WHERE owner_task_id = ?")
        .bind(task)
        .fetch_one(pool)
        .await
        .expect("lock count")
}

fn tokens() -> Arc<Mutex<ScopedTokenManager>> {
    Arc::new(Mutex::new(ScopedTokenManager::new()))
}

/// Worktree Port whose observation is fixed by the test, or fails like an unavailable host.
#[derive(Clone)]
struct FixedWorktree {
    snapshot: Option<WorktreeSnapshot>,
}

#[async_trait]
impl WorktreeStatePort for FixedWorktree {
    async fn snapshot(&self, _workdir: String) -> Result<WorktreeSnapshot, StorageError> {
        self.snapshot.clone().ok_or(StorageError::Unavailable {
            reason: "git unavailable".to_string(),
        })
    }
}

type Stack = ApprovalResume<
    SqliteApprovalRepository,
    SqliteTaskLedger,
    SqliteResourceLockRepository,
    SnapshotValidator<FixedWorktree>,
    SqliteOperationLedger,
>;

fn stack(pool: &SqlitePool, snapshot: Option<WorktreeSnapshot>) -> Stack {
    ApprovalResume::new(
        SqliteApprovalRepository::new(pool.clone()),
        SqliteTaskLedger::new(pool.clone()),
        ResourceLockManager::new(
            SqliteResourceLockRepository::new(pool.clone()),
            ResourceLockPolicy::default(),
        ),
        SnapshotValidator::new(FixedWorktree { snapshot }),
        SqliteOperationLedger::new(pool.clone()),
        tokens(),
    )
}

fn resume_request(
    execution: OperationExecutionRequest,
    cancellation: CancellationToken,
) -> ResumeRequest {
    ResumeRequest {
        approval_id: ApprovalId::new("approval"),
        resource_keys: vec!["worktree".to_string()],
        expected_snapshot: snapshot(),
        workdir: ".".to_string(),
        lock_wait_timeout_millis: 0,
        execution,
        cancellation,
    }
}

/// Seeds the scheduler-side state a granted Task has when the resume entry is invoked.
async fn seed_resumable(pool: &SqlitePool) {
    seed_task(pool, "task", TaskStatus::Running).await;
    sqlx::query(
        "INSERT INTO attempts (id, task_id, session_id, reason, started_at) \
         VALUES ('attempt-other', 'task', 'session', 'retry', 2)",
    )
    .execute(pool)
    .await
    .expect("seed second attempt");
    seed_approval(pool, "task", "approved").await;
    sqlx::query(
        "INSERT INTO approvals
         (id, task_id, attempt_id, status, worktree_head, snapshot_hash, created_at)
         VALUES ('approval-other', 'task', 'attempt', 'approved', 'head', 'snapshot-hash', 1)",
    )
    .execute(pool)
    .await
    .expect("seed second approval");
    issue(pool, "ticket", NOW + 30_000).await;
}

#[tokio::test]
async fn a01_running_task_enters_waiting_with_approval_revocation_locks_event_and_outbox() {
    let (pool, _temp) = pool().await;
    seed_task(&pool, "task", TaskStatus::Running).await;
    SqliteResourceLockRepository::new(pool.clone())
        .acquire_all(lock_request("task", &["a", "b"], 120_000))
        .await
        .expect("acquire locks");
    let gate = ApprovalGate::new(
        SqliteApprovalRepository::new(pool.clone()),
        SqliteTaskLedger::new(pool.clone()),
        tokens(),
    );
    gate.request(ApprovalRequest {
        task_id: TaskId::new("task"),
        attempt_id: AttemptId::new("attempt"),
        approval_id: ApprovalId::new("approval"),
        worktree_head: snapshot().head,
        snapshot_hash: "snapshot-hash".to_string(),
        now_millis: 2,
        revoked_tokens: vec!["nature_scoped_revoked".to_string()],
    })
    .await
    .expect("enter waiting");
    assert_eq!(task_status(&pool, "task").await, "waiting_approval");
    assert_eq!(side_write_counts(&pool).await, [1, 1, 1, 1, 0]);
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM task_events WHERE kind = 'approval_requested'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM outbox WHERE event_id = 'approval-requested-approval'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn a02_non_running_task_rejects_enter_waiting_and_rolls_back_every_side_write() {
    let (pool, _temp) = pool().await;
    seed_task(&pool, "task", TaskStatus::Queued).await;
    SqliteResourceLockRepository::new(pool.clone())
        .acquire_all(lock_request("task", &["a"], 120_000))
        .await
        .expect("acquire lock");
    let before = [0, 0, 0, 0, 1];
    assert_eq!(side_write_counts(&pool).await, before);

    let result = SqliteApprovalRepository::new(pool.clone())
        .enter_waiting(record(), vec!["nature_scoped_revoked".to_string()], 3)
        .await;
    assert!(
        matches!(
            result,
            Err(StorageError::Conflict { ref resource }) if resource.contains("transition from running")
        ),
        "a non-Running Task must reject enter_waiting, got {result:?}"
    );
    assert_eq!(task_status(&pool, "task").await, "queued");
    assert_eq!(side_write_counts(&pool).await, before);
}

#[tokio::test]
async fn a02_missing_task_rejects_enter_waiting_without_side_writes() {
    let (pool, _temp) = pool().await;
    let result = SqliteApprovalRepository::new(pool.clone())
        .enter_waiting(record(), Vec::new(), 3)
        .await;
    assert!(
        matches!(result, Err(StorageError::NotFound { ref entity, .. }) if entity == "task"),
        "a missing Task must be reported as such, got {result:?}"
    );
    assert_eq!(side_write_counts(&pool).await, [0, 0, 0, 0, 0]);
}

#[tokio::test]
async fn a03_grant_then_resume_relocks_validates_worktree_and_consumes_the_ticket() {
    let (pool, _temp) = pool().await;
    seed_task(&pool, "task", TaskStatus::Running).await;
    let gate = ApprovalGate::new(
        SqliteApprovalRepository::new(pool.clone()),
        SqliteTaskLedger::new(pool.clone()),
        tokens(),
    );
    gate.request(ApprovalRequest {
        task_id: TaskId::new("task"),
        attempt_id: AttemptId::new("attempt"),
        approval_id: ApprovalId::new("approval"),
        worktree_head: snapshot().head,
        snapshot_hash: "snapshot-hash".to_string(),
        now_millis: 2,
        revoked_tokens: Vec::new(),
    })
    .await
    .expect("enter waiting");
    assert_eq!(
        gate.decide(&TaskId::new("task"), &ApprovalId::new("approval"), true, 3)
            .await
            .expect("grant"),
        ApprovalOutcome::Granted
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM approvals WHERE id = 'approval'")
            .fetch_one(&pool)
            .await
            .expect("approval status"),
        "approved"
    );
    assert_eq!(task_status(&pool, "task").await, "queued");

    // Only the scheduler may move Queued -> Running; the resume entry then runs on the Task.
    SqliteTaskLedger::new(pool.clone())
        .commit_transition(TaskTransition {
            task_id: TaskId::new("task"),
            from: TaskStatus::Queued,
            to: TaskStatus::Running,
            event_kind: "scheduled".to_string(),
            event_payload: "{}".to_string(),
            outbox_event_id: "scheduled-task".to_string(),
            outbox_topic: "task.lifecycle".to_string(),
            timestamp_millis: 4,
        })
        .await
        .expect("schedule");
    issue(&pool, "ticket", NOW + 30_000).await;
    let outcome = stack(&pool, Some(snapshot()))
        .resume(resume_request(
            execution_request("ticket", NOW),
            CancellationToken::new(),
        ))
        .await
        .expect("resume");
    assert_eq!(outcome, ResumeOutcome::Executing);
    assert_eq!(task_locks(&pool, "task").await, 1);
    assert_eq!(task_status(&pool, "task").await, "running");
    assert_eq!(ticket_consumed(&pool, "ticket").await, Some(NOW as i64));
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM operations WHERE id = 'operation'")
            .fetch_one(&pool)
            .await
            .expect("operation status"),
        "Executing"
    );
}

#[tokio::test]
async fn a04_every_persisted_binding_field_drift_rejects_and_leaves_the_ticket_unusable() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    // Each entry drifts one persisted column, then restores it so every field is tested alone.
    let drifts: [(&str, &str, &str); 10] = [
        (
            "task_id",
            "UPDATE sandbox_tickets SET task_id = 'other-task' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET task_id = 'task' WHERE id = 'ticket'",
        ),
        (
            "attempt_id",
            "UPDATE sandbox_tickets SET attempt_id = 'attempt-other' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET attempt_id = 'attempt' WHERE id = 'ticket'",
        ),
        (
            "approval_id",
            "UPDATE sandbox_tickets SET approval_id = 'approval-other' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET approval_id = 'approval' WHERE id = 'ticket'",
        ),
        (
            "operation_id",
            "UPDATE sandbox_tickets SET operation_id = 'other-operation' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET operation_id = 'operation' WHERE id = 'ticket'",
        ),
        (
            "session_id",
            "UPDATE sandbox_tickets SET session_id = 'other-session' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET session_id = 'session' WHERE id = 'ticket'",
        ),
        (
            "tool_name",
            "UPDATE sandbox_tickets SET tool_name = 'rm_rf' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET tool_name = 'write_file' WHERE id = 'ticket'",
        ),
        (
            "args_hash",
            "UPDATE sandbox_tickets SET args_hash = 'other-args' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET args_hash = 'args-hash' WHERE id = 'ticket'",
        ),
        (
            "workdir",
            "UPDATE sandbox_tickets SET workdir = '/elsewhere' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET workdir = '.' WHERE id = 'ticket'",
        ),
        (
            "snapshot_hash",
            "UPDATE sandbox_tickets SET snapshot_hash = 'other-snapshot' WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET snapshot_hash = 'snapshot-hash' WHERE id = 'ticket'",
        ),
        (
            "allow_network",
            "UPDATE sandbox_tickets SET allow_network = 1 WHERE id = 'ticket'",
            "UPDATE sandbox_tickets SET allow_network = 0 WHERE id = 'ticket'",
        ),
    ];
    for (column, drift, restore) in drifts {
        sqlx::query(drift)
            .execute(&pool)
            .await
            .unwrap_or_else(|error| panic!("drift {column}: {error}"));
        let result = stack(&pool, Some(snapshot()))
            .resume(resume_request(
                execution_request("ticket", NOW),
                CancellationToken::new(),
            ))
            .await;
        sqlx::query(restore)
            .execute(&pool)
            .await
            .expect("restore drifted column");
        assert!(
            matches!(
                result,
                Err(ApprovalError::Storage(
                    StorageError::TicketInvalidOrConsumed
                ))
            ),
            "drifting {column} must reject the resume, got {result:?}"
        );
        assert_eq!(
            ticket_consumed(&pool, "ticket").await,
            None,
            "ticket must stay unconsumed after {column} drift"
        );
        assert_eq!(
            task_locks(&pool, "task").await,
            0,
            "locks released after {column} drift"
        );
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM operations").await, 0);
    }

    // The restored ticket is still exactly the issued binding and resumes normally.
    assert_eq!(
        stack(&pool, Some(snapshot()))
            .resume(resume_request(
                execution_request("ticket", NOW),
                CancellationToken::new(),
            ))
            .await
            .expect("restored ticket resumes"),
        ResumeOutcome::Executing
    );
}

#[tokio::test]
async fn a05_head_state_or_unknown_worktree_drift_moves_the_task_to_needs_human_check() {
    let cases: [(Option<WorktreeSnapshot>, &str); 3] = [
        (
            Some(WorktreeSnapshot {
                head: "other-head".to_string(),
                state_hash: "state-hash".to_string(),
            }),
            "head",
        ),
        (
            Some(WorktreeSnapshot {
                head: "head".to_string(),
                state_hash: "dirty-state".to_string(),
            }),
            "state",
        ),
        (None, "unknown"),
    ];
    for (observed, label) in cases {
        let (pool, _temp) = pool().await;
        seed_resumable(&pool).await;
        let outcome = stack(&pool, observed)
            .resume(resume_request(
                execution_request("ticket", NOW),
                CancellationToken::new(),
            ))
            .await
            .unwrap_or_else(|error| panic!("{label} drift: {error}"));
        assert!(
            matches!(outcome, ResumeOutcome::NeedsHumanCheck { .. }),
            "{label} drift must require human check, got {outcome:?}"
        );
        assert_eq!(
            task_status(&pool, "task").await,
            "needs_human_check",
            "{label}"
        );
        assert_eq!(
            task_locks(&pool, "task").await,
            0,
            "{label}: locks released"
        );
        assert_eq!(
            ticket_consumed(&pool, "ticket").await,
            None,
            "{label}: ticket untouched"
        );
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM operations").await,
            0,
            "{label}"
        );
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM task_events WHERE kind = 'approval_resume_rejected'"
            )
            .await,
            1,
            "{label}: rejection event"
        );
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM outbox WHERE event_id = 'approval-resume-rejected-approval'"
            )
            .await,
            1,
            "{label}: rejection outbox"
        );
    }
}

#[tokio::test]
async fn a06_lock_conflict_does_not_resume_or_consume() {
    let (pool, _temp) = pool().await;
    seed_task(&pool, "task", TaskStatus::Running).await;
    seed_task(&pool, "other", TaskStatus::Running).await;
    seed_approval(&pool, "task", "approved").await;
    issue(&pool, "ticket", NOW + 30_000).await;
    SqliteResourceLockRepository::new(pool.clone())
        .acquire_all(lock_request("other", &["worktree"], 120_000))
        .await
        .expect("other task holds the worktree");
    let outcome = stack(&pool, Some(snapshot()))
        .resume(resume_request(
            execution_request("ticket", NOW),
            CancellationToken::new(),
        ))
        .await
        .expect("lock conflict is a documented outcome");
    assert_eq!(
        outcome,
        ResumeOutcome::LockConflict {
            key: "worktree".to_string(),
            owner: "other".to_string(),
        }
    );
    assert_eq!(task_locks(&pool, "task").await, 0);
    assert_eq!(task_status(&pool, "task").await, "running");
    assert_eq!(ticket_consumed(&pool, "ticket").await, None);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM operations").await, 0);
}

#[tokio::test]
async fn a06_cancellation_before_resume_has_no_side_effect() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let outcome = stack(&pool, Some(snapshot()))
        .resume(resume_request(
            execution_request("ticket", NOW),
            cancellation,
        ))
        .await
        .expect("cancellation is a documented outcome");
    assert_eq!(outcome, ResumeOutcome::Cancelled);
    assert_eq!(task_locks(&pool, "task").await, 0);
    assert_eq!(ticket_consumed(&pool, "ticket").await, None);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM operations").await, 0);
    assert_eq!(task_status(&pool, "task").await, "running");
}

#[tokio::test]
async fn a06_non_running_task_is_reported_by_status_and_never_resumed() {
    let statuses = [
        TaskStatus::Cancelled,
        TaskStatus::Failed,
        TaskStatus::Completed,
        TaskStatus::Queued,
    ];
    for status in statuses {
        let (pool, _temp) = pool().await;
        seed_task(&pool, "task", status).await;
        seed_approval(&pool, "task", "approved").await;
        issue(&pool, "ticket", NOW + 30_000).await;
        let outcome = stack(&pool, Some(snapshot()))
            .resume(resume_request(
                execution_request("ticket", NOW),
                CancellationToken::new(),
            ))
            .await
            .expect("terminal task is a documented outcome");
        assert_eq!(outcome, ResumeOutcome::TaskNotRunning { status });
        assert_eq!(task_locks(&pool, "task").await, 0);
        assert_eq!(ticket_consumed(&pool, "ticket").await, None);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM operations").await, 0);
        assert_eq!(task_status(&pool, "task").await, status.as_str());
    }
}

#[tokio::test]
async fn a07_concurrent_consumption_of_one_ticket_succeeds_exactly_once() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    let operations = Arc::new(SqliteOperationLedger::new(pool.clone()));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let operations = operations.clone();
        handles.push(tokio::spawn(async move {
            operations
                .begin_execution(execution_request("ticket", NOW))
                .await
                .is_ok()
        }));
    }
    let mut successes = 0;
    for handle in handles {
        if handle.await.expect("join contender") {
            successes += 1;
        }
    }
    assert_eq!(successes, 1, "exactly one contender may consume the ticket");
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM operations").await, 1);
    assert_eq!(ticket_consumed(&pool, "ticket").await, Some(NOW as i64));
}

#[tokio::test]
async fn a08_failure_after_ticket_consumption_rolls_back_the_whole_transaction() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    // A pre-existing operation id makes the Pending insert fail after the ticket UPDATE.
    sqlx::query(
        "INSERT INTO operations
         (id, task_id, attempt_id, status, args_hash, tool_name, created_at)
         VALUES ('operation', 'task', 'attempt', 'Succeeded', 'old', 'old', 1)",
    )
    .execute(&pool)
    .await
    .expect("seed conflicting operation");
    let result = SqliteOperationLedger::new(pool.clone())
        .begin_execution(execution_request("ticket", NOW))
        .await;
    assert!(
        matches!(result, Err(StorageError::Conflict { ref resource }) if resource.contains("unique")),
        "the operation insert must fail, got {result:?}"
    );
    assert_eq!(
        ticket_consumed(&pool, "ticket").await,
        None,
        "ticket rolled back"
    );
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM task_events").await, 0);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM outbox").await, 0);
}

#[tokio::test]
async fn a09_legacy_ticket_with_default_binding_never_authorizes_execution() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    // Row exactly as a pre-Phase-18 database holds it after migration 0009.
    sqlx::query(
        "INSERT INTO sandbox_tickets (id, approval_id, attempt_id, expires_at) \
         VALUES ('legacy', 'approval', 'attempt', 40000)",
    )
    .execute(&pool)
    .await
    .expect("seed legacy ticket");
    let legacy = sqlx::query_as::<_, (String, Option<String>, i64, i64)>(
        "SELECT task_id, operation_id, allow_network, binding_version \
         FROM sandbox_tickets WHERE id = 'legacy'",
    )
    .fetch_one(&pool)
    .await
    .expect("legacy row");
    assert_eq!(
        legacy,
        (String::new(), None, -1, 0),
        "migration must not grant a binding"
    );

    let operations = SqliteOperationLedger::new(pool.clone());
    let result = operations
        .begin_execution(execution_request("legacy", NOW))
        .await;
    assert!(
        matches!(result, Err(StorageError::TicketInvalidOrConsumed)),
        "legacy ticket must fail closed, got {result:?}"
    );
    let mut legacy_shaped = execution_request("legacy", NOW);
    legacy_shaped.operation.task_id = TaskId::new("");
    legacy_shaped.operation.attempt_id = AttemptId::new("");
    legacy_shaped.operation.operation_id = OperationId::new("");
    legacy_shaped.session_id = String::new();
    legacy_shaped.operation.tool_name = String::new();
    legacy_shaped.operation.args_hash = String::new();
    legacy_shaped.workdir = String::new();
    legacy_shaped.snapshot_hash = String::new();
    assert!(
        matches!(
            operations.begin_execution(legacy_shaped).await,
            Err(StorageError::PreconditionFailed { .. })
        ),
        "an empty binding can never match a legacy row"
    );
    assert_eq!(ticket_consumed(&pool, "legacy").await, None);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM operations").await, 0);
}

#[tokio::test]
async fn a10_ticket_issue_persists_the_full_binding_and_rejects_incomplete_input() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    let bound = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM sandbox_tickets WHERE id = 'ticket' AND task_id = 'task' \
         AND attempt_id = 'attempt' AND operation_id = 'operation' AND session_id = 'session' \
         AND tool_name = 'write_file' AND args_hash = 'args-hash' AND workdir = '.' \
         AND snapshot_hash = 'snapshot-hash' AND allow_network = 0 AND binding_version = 1",
    )
    .fetch_one(&pool)
    .await
    .expect("count bound tickets");
    assert_eq!(bound, 1, "an issued ticket must carry its complete binding");

    let mut incomplete = binding();
    incomplete.session_id = String::new();
    let result = SqliteSandboxTicketRepository::new(pool.clone())
        .issue(SandboxTicket {
            id: "incomplete".to_string(),
            binding: incomplete,
            expires_at_millis: NOW + 30_000,
        })
        .await;
    assert!(matches!(
        result,
        Err(ApprovalError::IncompleteBinding { .. })
    ));
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM sandbox_tickets WHERE id = 'incomplete'"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn a11_ticket_failures_keep_their_distinct_classes() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    let operations = SqliteOperationLedger::new(pool.clone());
    assert!(matches!(
        operations.begin_execution(execution_request("missing", NOW)).await,
        Err(StorageError::NotFound { ref entity, .. }) if entity == "sandbox_ticket"
    ));
    sqlx::query("UPDATE sandbox_tickets SET expires_at = 10000 WHERE id = 'ticket'")
        .execute(&pool)
        .await
        .expect("expire ticket");
    assert!(matches!(
        operations.begin_execution(execution_request("ticket", NOW)).await,
        Err(StorageError::PreconditionFailed { ref reason }) if reason.contains("expired")
    ));
    sqlx::query("UPDATE sandbox_tickets SET expires_at = 40000 WHERE id = 'ticket'")
        .execute(&pool)
        .await
        .expect("unexpire ticket");
    operations
        .begin_execution(execution_request("ticket", NOW))
        .await
        .expect("consume");
    assert!(matches!(
        operations
            .begin_execution(execution_request("ticket", NOW + 1))
            .await,
        Err(StorageError::Conflict { .. })
    ));

    // A closed database is unavailable, never "not found".
    pool.close().await;
    assert!(matches!(
        operations
            .begin_execution(execution_request("ticket", NOW))
            .await,
        Err(StorageError::Unavailable { .. })
    ));
}

#[tokio::test]
async fn a11_corrupt_task_status_is_not_reported_as_not_found() {
    let (pool, _temp) = pool().await;
    seed_resumable(&pool).await;
    sqlx::query("UPDATE tasks SET status = 'bogus' WHERE id = 'task'")
        .execute(&pool)
        .await
        .expect("corrupt task status");
    let result = stack(&pool, Some(snapshot()))
        .resume(resume_request(
            execution_request("ticket", NOW),
            CancellationToken::new(),
        ))
        .await;
    assert!(
        matches!(
            result,
            Err(ApprovalError::Storage(StorageError::Corrupt { .. }))
        ),
        "corruption must stay corruption, got {result:?}"
    );
    assert_eq!(ticket_consumed(&pool, "ticket").await, None);
}
