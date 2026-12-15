// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Approval gate and Worktree-state validation (spec section 10).

use crate::contracts::errors::{ApprovalError, StorageError};
use crate::contracts::models::{ApprovalId, AttemptId, TaskId, TaskStatus};
use crate::contracts::ports::{
    ApprovalRecord, ApprovalRepository, SandboxTicket, SandboxTicketRepository, TaskRepository,
    TaskTransition, TicketBinding, WorktreeSnapshot, WorktreeStatePort, WorktreeStateValidator,
    WorktreeValidation,
};
use crate::kernel::scoped_token::RevocationState;
use crate::kernel::scoped_token::ScopedTokenManager;
use crate::kernel::scoped_token::ScopedTokenValue;
use std::sync::{Arc, Mutex};

/// State produced by an approval decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    /// Approval recorded; the Task returns to the scheduler queue.
    Granted,
    /// Approval declined; the Task moves to human review.
    Denied,
    /// Worktree validation failed; the Task moves to human review.
    NeedsHumanCheck,
}

/// Parameters for atomically entering the approval-waiting state.
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    /// Task to suspend.
    pub task_id: TaskId,
    /// Attempt whose approval context is recorded.
    pub attempt_id: AttemptId,
    /// Approval identifier.
    pub approval_id: ApprovalId,
    /// Worktree HEAD expected by the approval.
    pub worktree_head: String,
    /// Canonical snapshot hash expected by the approval.
    pub snapshot_hash: String,
    /// Epoch-millisecond request timestamp.
    pub now_millis: u64,
    /// Tokens that must be revoked after the durable commit.
    pub revoked_tokens: Vec<String>,
}

/// Atomic approval entry and scheduler-safe resumption.
#[derive(Debug)]
pub struct ApprovalGate<A, T> {
    approvals: A,
    tasks: T,
    tokens: Arc<Mutex<ScopedTokenManager>>,
}

/// Durable revocation state backed by an external adapter.
pub struct ExternalRevocationState<S> {
    revoked: S,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn external_revocation_queries_the_durable_adapter() {
        let queried = Arc::new(AtomicBool::new(false));
        let queried_for_state = queried.clone();
        let state = ExternalRevocationState::new(move |_token| {
            queried_for_state.store(true, Ordering::SeqCst);
            true
        });
        let token = ScopedTokenValue::parse(
            "nature_scoped_0000000000000000000000000000000000000000000000000000000000000000",
        )
        .expect("valid token shape");
        assert!(state.is_revoked(&token));
        assert!(queried.load(Ordering::SeqCst));
    }
}

impl<S> std::fmt::Debug for ExternalRevocationState<S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ExternalRevocationState").finish()
    }
}

impl<S> ExternalRevocationState<S>
where
    S: Fn(&ScopedTokenValue) -> bool + Send + Sync,
{
    /// Creates revocation state from a caller-supplied query.
    pub fn new(revoked: S) -> Self {
        Self { revoked }
    }
}

impl<S> RevocationState for ExternalRevocationState<S>
where
    S: Fn(&ScopedTokenValue) -> bool + Send + Sync,
{
    fn is_revoked(&self, token: &ScopedTokenValue) -> bool {
        (self.revoked)(token)
    }
}

impl<A: ApprovalRepository + Send + Sync, T: TaskRepository + Send + Sync> ApprovalGate<A, T> {
    /// Creates the gate with durable repositories and the in-process token manager.
    pub fn new(approvals: A, tasks: T, tokens: Arc<Mutex<ScopedTokenManager>>) -> Self {
        Self {
            approvals,
            tasks,
            tokens,
        }
    }

    /// Records a request and returns the Task to the scheduler.
    ///
    /// The repository adapter is responsible for the single `BEGIN IMMEDIATE` transaction that
    /// moves the Task, inserts the approval and appends its ledger/outbox records. This runtime
    /// method revokes in-process tokens only after the durable commit succeeds.
    pub async fn request(&self, request: ApprovalRequest) -> Result<(), ApprovalError> {
        let approval = ApprovalRecord {
            approval_id: request.approval_id.clone(),
            task_id: request.task_id.clone(),
            attempt_id: request.attempt_id,
            status: "requested".to_string(),
            worktree_head: request.worktree_head,
            snapshot_hash: request.snapshot_hash,
            created_at_millis: request.now_millis,
        };
        self.approvals
            .enter_waiting(approval, request.revoked_tokens, request.now_millis)
            .await
            .map_err(|_| ApprovalError::NotFound {
                approval_id: request.approval_id.to_string(),
            })?;
        self.tokens
            .lock()
            .expect("token manager lock")
            .apply_task_status(&request.task_id, TaskStatus::WaitingApproval);
        Ok(())
    }

    /// Applies a human decision and moves an approved Task back to the queue.
    pub async fn decide(
        &self,
        task_id: &TaskId,
        approval_id: &ApprovalId,
        granted: bool,
        now_millis: u64,
    ) -> Result<ApprovalOutcome, ApprovalError> {
        let approval = self.approvals.get(approval_id).await?;
        if approval.task_id != *task_id {
            return Err(ApprovalError::HashMismatch {
                approval_id: approval_id.to_string(),
            });
        }
        self.tokens
            .lock()
            .expect("token manager lock")
            .apply_task_status(task_id, TaskStatus::WaitingApproval);
        self.tasks
            .commit_transition(TaskTransition {
                task_id: task_id.clone(),
                from: TaskStatus::WaitingApproval,
                to: if granted {
                    TaskStatus::Queued
                } else {
                    TaskStatus::NeedsHumanCheck
                },
                event_kind: "approval_resolved".to_string(),
                event_payload: format!(
                    r#"{{"approval_id":"{}","granted":{granted}}}"#,
                    approval_id.as_str()
                ),
                outbox_event_id: format!("approval-resolved-{}", approval_id.as_str()),
                outbox_topic: "task.approval".to_string(),
                timestamp_millis: now_millis,
            })
            .await
            .map_err(|_| ApprovalError::IllegalTransition {
                approval_id: approval_id.to_string(),
                from: "waiting_approval",
                to: if granted {
                    "queued"
                } else {
                    "needs_human_check"
                },
            })?;
        self.tokens
            .lock()
            .expect("token manager lock")
            .apply_task_status(
                task_id,
                if granted {
                    TaskStatus::Queued
                } else {
                    TaskStatus::NeedsHumanCheck
                },
            );
        Ok(if granted {
            ApprovalOutcome::Granted
        } else {
            ApprovalOutcome::Denied
        })
    }
}

/// Snapshot validator driven by the Worktree-state Port.
#[derive(Debug)]
pub struct SnapshotValidator<P> {
    worktree: P,
}

impl<P: WorktreeStatePort + Send + Sync> SnapshotValidator<P> {
    /// Creates a validator over the supplied Port.
    pub fn new(worktree: P) -> Self {
        Self { worktree }
    }
}

#[async_trait::async_trait]
impl<P: WorktreeStatePort + Send + Sync> WorktreeStateValidator for SnapshotValidator<P> {
    async fn validate(
        &self,
        expected: &WorktreeSnapshot,
        workdir: String,
    ) -> Result<WorktreeValidation, StorageError> {
        let current = self.worktree.snapshot(workdir).await?;
        Ok(if *expected == current {
            WorktreeValidation::Match
        } else {
            WorktreeValidation::Mismatch
        })
    }
}

/// Issues a ticket only after all approval checks and pre-call preparation have succeeded.
pub async fn issue_ticket<R: SandboxTicketRepository + Send + Sync>(
    tickets: &R,
    ticket: SandboxTicket,
) -> Result<(), ApprovalError> {
    tickets.issue(ticket).await
}

/// Consumes a ticket immediately before the external call; a second consume always fails.
pub async fn consume_ticket<R>(
    tickets: &R,
    binding: &TicketBinding,
) -> Result<ApprovalId, ApprovalError>
where
    R: SandboxTicketRepository + Send + Sync,
{
    tickets.consume(binding).await
}
