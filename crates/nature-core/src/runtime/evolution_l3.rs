// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! L3 controlled evolution: a core change applied, gated and committed inside a Runtime-owned
//! Worktree, then handed to a human (RFC 0268 sections 4 and 5).
//!
//! Pipeline: `worktree -> HEAD == stable_commit -> patch -> path policy -> gates -> one
//! commit -> approval`. Every status change is one conditional `record_status` with its
//! audit event; the tier is never changed by a pipeline outcome. `Applied` means "approved
//! and gated": the commit lives on `evolution/<request_id>` and nothing here can merge, push
//! or write the source checkout.
//!
//! Approval reuses the existing Task approval runtime. The request is bound to the Task and
//! Attempt that proposed the change ([`L3ApprovalBinding`]): `enter_waiting` suspends that
//! Task and releases its locks, and the grant path re-acquires the locks, validates the
//! Worktree snapshot and consumes a one-shot ticket before `Applied` is recorded. The
//! pipeline plays the scheduler for that one Task (`Queued -> Running`) because an evolution
//! request has no scheduler of its own.
//!
//! A rejected request leaves a clean Worktree at the stable commit so that the retention
//! cleanup can run; the patch itself is still in the request. A request found `Validating`
//! at startup has no running pipeline and needs a human, as in L1.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::contracts::errors::{ApprovalError, LockError, StorageError};
use crate::contracts::evolution::{
    EvolutionAuditEvent, EvolutionRepository, EvolutionStatus, EvolutionTarget, EvolutionTier,
    RequestId,
};
use crate::contracts::evolution_l3::{
    GateError, GateResult, GateRunner, L3_OPERATION_TOOL, L3Gate, L3WorktreeError, L3WorktreePort,
    PathPolicyVerdict, check_path_policy,
};
use crate::contracts::models::{ApprovalId, AttemptId, OperationId, TaskId, TaskStatus};
use crate::contracts::ports::{
    ApprovalRepository, OperationCompletion, OperationExecutionRequest, OperationOutcome,
    OperationRecord, OperationRepository, ResourceLockRepository, TaskRepository, TaskTransition,
    WorktreeStatePort,
};
use crate::kernel::scoped_token::ScopedTokenManager;
use crate::runtime::approval_gate::{
    ApprovalGate, ApprovalRequest, ApprovalResume, ResumeOutcome, ResumeRequest, SnapshotValidator,
};
use crate::runtime::evolution_l1::Clock;
use crate::runtime::resource_lock::{ResourceLockManager, ResourceLockPolicy};

/// Gate name of Worktree creation and the stable-commit check.
pub const L3_WORKTREE_GATE: &str = "l3_worktree";
/// Gate name of patch application and the path policy.
pub const L3_PATCH_GATE: &str = "l3_patch";
/// Gate name of the single patch commit.
pub const L3_COMMIT_GATE: &str = "l3_commit";

/// Whether `status` is a final state after which the Worktree may be cleaned up.
fn is_final(status: EvolutionStatus) -> bool {
    matches!(
        status,
        EvolutionStatus::Applied
            | EvolutionStatus::Rejected
            | EvolutionStatus::RolledBack
            | EvolutionStatus::NeedsHumanCheck
            | EvolutionStatus::Failed
    )
}

/// Validated `[evolution.l3]` policy of one pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L3Policy {
    allowed_paths: Vec<String>,
    gate_timeout_millis: u64,
    worktree_retention_millis: u64,
}

/// Why an [`L3Policy`] is invalid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum L3PolicyError {
    /// `allowed_paths` must contain at least one prefix.
    #[error("allowed_paths must not be empty")]
    EmptyAllowedPaths,
    /// The indexed entry is blank, absolute or contains `..`.
    #[error("allowed_paths entry {0} is malformed")]
    MalformedPrefix(usize),
    /// The indexed entry covers a Supervisor path (RFC 0268 section 4).
    #[error("allowed_paths entry {0} covers a forbidden Supervisor path")]
    ForbiddenPrefix(usize),
}

impl L3Policy {
    /// Validates the policy: prefixes are repository-relative, non-empty and never cover a
    /// Supervisor path; both durations are bounded only by `u64`.
    pub fn new(
        allowed_paths: Vec<String>,
        gate_timeout_millis: u64,
        worktree_retention_millis: u64,
    ) -> Result<Self, L3PolicyError> {
        if allowed_paths.is_empty() {
            return Err(L3PolicyError::EmptyAllowedPaths);
        }
        for (index, prefix) in allowed_paths.iter().enumerate() {
            match check_path_policy(prefix, &[]) {
                PathPolicyVerdict::Malformed => return Err(L3PolicyError::MalformedPrefix(index)),
                PathPolicyVerdict::Forbidden => {
                    return Err(L3PolicyError::ForbiddenPrefix(index));
                }
                PathPolicyVerdict::NotAllowed | PathPolicyVerdict::Allowed => {}
            }
            if prefix.trim() != prefix || prefix.is_empty() {
                return Err(L3PolicyError::MalformedPrefix(index));
            }
        }
        Ok(Self {
            allowed_paths,
            gate_timeout_millis,
            worktree_retention_millis,
        })
    }

    /// Repository-relative prefixes a patch may touch.
    pub fn allowed_paths(&self) -> &[String] {
        &self.allowed_paths
    }

    /// Budget of each gate.
    pub const fn gate_timeout_millis(&self) -> u64 {
        self.gate_timeout_millis
    }

    /// How long a final Worktree is kept before cleanup.
    pub const fn worktree_retention_millis(&self) -> u64 {
        self.worktree_retention_millis
    }
}

/// The Task, Attempt and Session an L3 approval is bound to.
///
/// The Task must be `Running` when the approval is requested; `enter_waiting` suspends it
/// and releases its locks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L3ApprovalBinding {
    /// Task that proposed the change.
    pub task_id: TaskId,
    /// Attempt the approval is recorded for.
    pub attempt_id: AttemptId,
    /// Session of the attempt; the ticket is bound to it.
    pub session_id: String,
}

/// Terminal or suspending result of one L3 step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L3Outcome {
    /// The patch is committed on `evolution/<request_id>` and waits for a human.
    AwaitingApproval {
        /// Approval record id.
        approval_id: String,
        /// The patch commit the approval is bound to.
        commit: String,
        /// Real path of the Worktree.
        worktree: PathBuf,
    },
    /// The approval was granted but the resume did not complete; retry [`L3CorePipeline::decide`].
    ResumePending {
        /// Sanitized reason, for example a lock conflict.
        reason: String,
    },
    /// Approved and gated; `commit` is on `evolution/<request_id>`, never merged.
    Applied {
        /// The approved patch commit.
        commit: String,
    },
    /// Refused by validation, the path policy, a gate or a human.
    Rejected {
        /// Sanitized reason.
        reason: String,
    },
    /// A human must inspect the Worktree, which is preserved.
    NeedsHumanCheck {
        /// Sanitized reason.
        reason: String,
    },
    /// A step failed.
    Failed {
        /// Sanitized reason.
        reason: String,
    },
    /// Cancelled at a checkpoint; recorded as `Failed` with reason `cancelled`.
    Cancelled,
}

/// Failures of the L3 pipeline that are not request outcomes.
#[derive(Debug, thiserror::Error)]
pub enum EvolutionL3Error {
    /// A ledger, Task or Operation write failed; the stored status is authoritative.
    #[error("storage: {0}")]
    Storage(#[from] StorageError),
    /// The approval runtime refused a step.
    #[error("approval: {0}")]
    Approval(#[from] ApprovalError),
    /// A lock could not be released.
    #[error("lock: {0}")]
    Lock(#[from] LockError),
    /// The request is not an L3 `CorePatch` request.
    #[error("request is not an L3 core patch request")]
    NotL3Request,
    /// A Worktree step failed.
    #[error("l3 worktree: {0}")]
    Worktree(#[from] L3WorktreeError),
    /// No `AwaitingApproval` audit event names an approval.
    #[error("no approval recorded for the request")]
    MissingApproval,
    /// The supplied binding does not match the recorded approval.
    #[error("approval binding does not match the recorded approval")]
    BindingMismatch,
}

/// Result of the retention cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupOutcome {
    /// Worktree and branch were removed.
    Removed,
    /// No Worktree or branch exists for the request.
    Absent,
    /// Nothing was removed; the request is unchanged or now `NeedsHumanCheck`.
    Retained {
        /// Sanitized reason.
        reason: String,
    },
}

/// Runs L3 core patch requests.
pub struct L3CorePipeline<A, T, L, W, O> {
    repository: Arc<dyn EvolutionRepository>,
    worktree: Arc<dyn L3WorktreePort>,
    gates: Arc<dyn GateRunner>,
    policy: L3Policy,
    resource_keys: Vec<String>,
    approvals: A,
    tasks: T,
    state: W,
    operations: O,
    tokens: Arc<Mutex<ScopedTokenManager>>,
    gate: ApprovalGate<A, T>,
    resume: ApprovalResume<A, T, L, SnapshotValidator<W>, O>,
    locks: ResourceLockManager<L>,
    clock: Clock,
}

impl<A, T, L, W, O> std::fmt::Debug for L3CorePipeline<A, T, L, W, O> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("L3CorePipeline")
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl<A, T, L, W, O> L3CorePipeline<A, T, L, W, O>
where
    A: ApprovalRepository + Clone + Send + Sync + 'static,
    T: TaskRepository + Clone + Send + Sync + 'static,
    L: ResourceLockRepository + Clone + Send + Sync + 'static,
    W: WorktreeStatePort + Clone + Send + Sync + 'static,
    O: OperationRepository + Clone + Send + Sync + 'static,
{
    /// Builds the pipeline over the evolution ledger, the Worktree and gate Ports, the
    /// approval stack and the shared token manager.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: Arc<dyn EvolutionRepository>,
        worktree: Arc<dyn L3WorktreePort>,
        gates: Arc<dyn GateRunner>,
        policy: L3Policy,
        resource_keys: Vec<String>,
        approvals: A,
        tasks: T,
        locks: L,
        state: W,
        operations: O,
        tokens: Arc<Mutex<ScopedTokenManager>>,
        clock: Clock,
    ) -> Self {
        let lock_policy = ResourceLockPolicy::default();
        Self {
            repository,
            worktree,
            gates,
            policy,
            resource_keys,
            gate: ApprovalGate::new(approvals.clone(), tasks.clone(), tokens.clone()),
            resume: ApprovalResume::new(
                approvals.clone(),
                tasks.clone(),
                ResourceLockManager::new(locks.clone(), lock_policy),
                SnapshotValidator::new(state.clone()),
                operations.clone(),
                tokens.clone(),
            ),
            locks: ResourceLockManager::new(locks, lock_policy),
            approvals,
            tasks,
            state,
            operations,
            tokens,
            clock,
        }
    }

    /// Runs one `Requested` L3 request up to `AwaitingApproval`.
    pub async fn run(
        &self,
        request_id: &RequestId,
        patch: &[u8],
        binding: &L3ApprovalBinding,
        cancellation: &CancellationToken,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        let record = self.repository.get(request_id).await?;
        let (declared, stable_commit) =
            match (&record.request.target, &record.request.stable_commit) {
                (EvolutionTarget::CorePatch { paths }, Some(commit))
                    if record.request.tier == EvolutionTier::L3 =>
                {
                    (paths.clone(), commit.clone())
                }
                _ => return Err(EvolutionL3Error::NotL3Request),
            };
        if cancellation.is_cancelled() {
            return self.cancel(request_id, EvolutionStatus::Requested).await;
        }
        self.record(
            request_id,
            EvolutionStatus::Requested,
            EvolutionStatus::Validating,
            EvolutionAuditEvent::ValidationStarted {
                gate: Some(L3_WORKTREE_GATE.to_string()),
            },
        )
        .await?;

        let worktree = match self.worktree.create(request_id.as_str(), &stable_commit) {
            Ok(path) => path,
            Err(L3WorktreeError::AlreadyExists) => {
                return self
                    .reject(
                        request_id,
                        L3_WORKTREE_GATE,
                        L3WorktreeError::AlreadyExists.audit_reason(),
                    )
                    .await;
            }
            Err(error) => return self.fail(request_id, error.audit_reason()).await,
        };
        match self.worktree.head(&worktree) {
            Ok(head) if head == stable_commit => {}
            Ok(_) => {
                return self
                    .needs_human_check(request_id, "worktree head is not the stable commit")
                    .await;
            }
            Err(error) => return self.fail(request_id, error.audit_reason()).await,
        }
        self.finished(request_id, L3_WORKTREE_GATE, true, None)
            .await?;

        if cancellation.is_cancelled() {
            return self.cancel(request_id, EvolutionStatus::Validating).await;
        }
        self.started(request_id, L3_PATCH_GATE).await?;
        if let Err(error) = self.worktree.apply_patch(&worktree, patch) {
            return self.fail(request_id, error.audit_reason()).await;
        }
        let touched = match self.worktree.changed_paths(&worktree) {
            Ok(paths) => paths,
            Err(error) => return self.fail(request_id, error.audit_reason()).await,
        };
        if let Some(reason) = policy_violation(&declared, &touched, self.policy.allowed_paths()) {
            let _ = self.worktree.discard_changes(&worktree);
            return self.reject(request_id, L3_PATCH_GATE, reason).await;
        }
        self.finished(request_id, L3_PATCH_GATE, true, None).await?;

        for gate in L3Gate::ALL {
            if cancellation.is_cancelled() {
                let _ = self.worktree.discard_changes(&worktree);
                return self.cancel(request_id, EvolutionStatus::Validating).await;
            }
            self.started(request_id, gate.name()).await?;
            match self
                .gates
                .run(
                    gate,
                    &worktree,
                    self.policy.gate_timeout_millis,
                    cancellation.clone(),
                )
                .await
            {
                Ok(GateResult::Passed) => {
                    self.finished(request_id, gate.name(), true, None).await?;
                }
                Ok(GateResult::Failed) => {
                    let _ = self.worktree.discard_changes(&worktree);
                    return self.reject(request_id, gate.name(), "gate failed").await;
                }
                Err(GateError::Timeout { .. }) => {
                    let _ = self.worktree.discard_changes(&worktree);
                    return self.reject(request_id, gate.name(), "gate timed out").await;
                }
                Err(GateError::Cancelled { .. }) => {
                    let _ = self.worktree.discard_changes(&worktree);
                    return self.cancel(request_id, EvolutionStatus::Validating).await;
                }
                Err(GateError::Spawn { .. }) => {
                    let _ = self.worktree.discard_changes(&worktree);
                    return self.fail(request_id, "gate could not run").await;
                }
            }
        }

        if cancellation.is_cancelled() {
            let _ = self.worktree.discard_changes(&worktree);
            return self.cancel(request_id, EvolutionStatus::Validating).await;
        }
        self.started(request_id, L3_COMMIT_GATE).await?;
        let commit = match self.worktree.commit_all(&worktree, request_id.as_str()) {
            Ok(commit) => commit,
            Err(_) => {
                // RFC 0268 section 4: a commit failure is `Failed` with `commit_failed`.
                return self
                    .record(
                        request_id,
                        EvolutionStatus::Validating,
                        EvolutionStatus::Failed,
                        EvolutionAuditEvent::ValidationFinished {
                            gate: Some(L3_COMMIT_GATE.to_string()),
                            passed: false,
                            detail: Some("commit_failed".to_string()),
                        },
                    )
                    .await
                    .map(|()| L3Outcome::Failed {
                        reason: "commit_failed".to_string(),
                    });
            }
        };
        match self.worktree.first_parent(&worktree, &commit) {
            Ok(Some(parent)) if parent == stable_commit => {}
            Ok(_) => {
                return self
                    .needs_human_check(request_id, "patch commit is not on the stable commit")
                    .await;
            }
            Err(error) => return self.fail(request_id, error.audit_reason()).await,
        }
        self.finished(request_id, L3_COMMIT_GATE, true, None)
            .await?;
        if cancellation.is_cancelled() {
            return self.cancel(request_id, EvolutionStatus::Validating).await;
        }

        let workdir = worktree.to_string_lossy().to_string();
        let snapshot = match self.state.snapshot(workdir.clone()).await {
            Ok(snapshot) => snapshot,
            Err(_) => return self.fail(request_id, "worktree state unreadable").await,
        };
        if snapshot.head != commit {
            return self
                .needs_human_check(request_id, "worktree head drifted before approval")
                .await;
        }
        let approval_id = ApprovalId::new(format!("evolution-{}", request_id.as_str()));
        if self
            .gate
            .request(ApprovalRequest {
                task_id: binding.task_id.clone(),
                attempt_id: binding.attempt_id.clone(),
                approval_id: approval_id.clone(),
                worktree_head: commit.clone(),
                snapshot_hash: snapshot.state_hash.clone(),
                now_millis: self.now_millis(),
                revoked_tokens: Vec::new(),
            })
            .await
            .is_err()
        {
            return self.fail(request_id, "approval request failed").await;
        }
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::AwaitingApproval,
            EvolutionAuditEvent::AwaitingApproval {
                approval_id: approval_id.to_string(),
            },
        )
        .await?;
        Ok(L3Outcome::AwaitingApproval {
            approval_id: approval_id.to_string(),
            commit,
            worktree,
        })
    }

    /// Applies a human decision to an `AwaitingApproval` request, or resumes a granted one.
    ///
    /// Enforcement point: the decision goes through the existing approval runtime; a grant
    /// re-acquires the locks, validates the Worktree snapshot and consumes a one-shot ticket
    /// before `Applied` is recorded. Drift leaves `NeedsHumanCheck` with the Worktree kept.
    pub async fn decide(
        &self,
        request_id: &RequestId,
        binding: &L3ApprovalBinding,
        granted: bool,
        approver: &str,
        cancellation: &CancellationToken,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        let record = self.repository.get(request_id).await?;
        if record.request.tier != EvolutionTier::L3 {
            return Err(EvolutionL3Error::NotL3Request);
        }
        let approval_id = self.approval_id(request_id).await?;
        let approval = self.approvals.get(&approval_id).await?;
        if approval.task_id != binding.task_id || approval.attempt_id != binding.attempt_id {
            return Err(EvolutionL3Error::BindingMismatch);
        }
        let decided = EvolutionAuditEvent::HumanDecided {
            granted,
            approver: sanitize_approver(approver),
        };
        match record.status {
            EvolutionStatus::AwaitingApproval => {
                if approval.status == "requested" {
                    self.gate
                        .decide(
                            &binding.task_id,
                            &approval_id,
                            granted,
                            self.now_millis(),
                            cancellation.clone(),
                        )
                        .await?;
                }
                match self.approvals.get(&approval_id).await?.status.as_str() {
                    "denied" if !granted => {
                        self.record(
                            request_id,
                            EvolutionStatus::AwaitingApproval,
                            EvolutionStatus::Rejected,
                            decided,
                        )
                        .await?;
                        return Ok(L3Outcome::Rejected {
                            reason: "rejected by human".to_string(),
                        });
                    }
                    "approved" if granted => {
                        self.record(
                            request_id,
                            EvolutionStatus::AwaitingApproval,
                            EvolutionStatus::Validating,
                            decided,
                        )
                        .await?;
                    }
                    _ => return Err(status_conflict(request_id, record.status)),
                }
            }
            EvolutionStatus::Validating if granted && approval.status == "approved" => {}
            _ => return Err(status_conflict(request_id, record.status)),
        }

        self.ensure_running(&binding.task_id, &approval_id, request_id, cancellation)
            .await?;
        if cancellation.is_cancelled() {
            return Ok(L3Outcome::ResumePending {
                reason: "cancelled".to_string(),
            });
        }
        let worktree = match self.worktree.resolve(request_id.as_str()) {
            Ok(path) => path,
            Err(L3WorktreeError::Missing) => {
                return self
                    .needs_human_check(request_id, "worktree not found")
                    .await;
            }
            Err(error) => return Err(error.into()),
        };
        let workdir = worktree.to_string_lossy().to_string();
        let snapshot = match self.state.snapshot(workdir.clone()).await {
            Ok(snapshot) => snapshot,
            Err(_) => {
                return self
                    .needs_human_check(request_id, "worktree state unreadable")
                    .await;
            }
        };
        if snapshot.head != approval.worktree_head || snapshot.state_hash != approval.snapshot_hash
        {
            return self
                .needs_human_check(request_id, "worktree drifted since approval")
                .await;
        }
        let now = self.now_millis();
        let event_payload = format!(
            r#"{{"request_id":"{}","commit":"{}"}}"#,
            request_id.as_str(),
            approval.worktree_head
        );
        let outcome = self
            .resume
            .resume(ResumeRequest {
                approval_id: approval_id.clone(),
                resource_keys: self.resource_keys.clone(),
                expected_snapshot: snapshot,
                workdir: workdir.clone(),
                lock_wait_timeout_millis: 0,
                execution: OperationExecutionRequest {
                    operation: OperationRecord {
                        operation_id: OperationId::new(format!(
                            "evolution-{}",
                            request_id.as_str()
                        )),
                        task_id: binding.task_id.clone(),
                        attempt_id: binding.attempt_id.clone(),
                        tool_name: L3_OPERATION_TOOL.to_string(),
                        args_hash: digest(&approval.worktree_head),
                        status: "Pending".to_string(),
                        result_json: None,
                        created_at_millis: now,
                        claimed_at_millis: None,
                        completed_at_millis: None,
                    },
                    idempotency_key: None,
                    ticket_id: format!("evolution-{}", request_id.as_str()),
                    approval_id: approval_id.clone(),
                    session_id: binding.session_id.clone(),
                    workdir,
                    snapshot_hash: approval.snapshot_hash.clone(),
                    allow_network: false,
                    event_kind: "OperationExecuting".to_string(),
                    event_payload: event_payload.clone(),
                    outbox_event_id: None,
                    outbox_topic: None,
                    timestamp_millis: now,
                },
                cancellation: cancellation.clone(),
            })
            .await?;
        match outcome {
            ResumeOutcome::Executing => {
                let commit = approval.worktree_head.clone();
                self.record(
                    request_id,
                    EvolutionStatus::Validating,
                    EvolutionStatus::Applied,
                    EvolutionAuditEvent::Applied {
                        digest_or_commit: commit.clone(),
                    },
                )
                .await?;
                let operation_id = OperationId::new(format!("evolution-{}", request_id.as_str()));
                if let Err(error) = self
                    .operations
                    .complete_execution(OperationCompletion {
                        operation_id,
                        outcome: OperationOutcome::Succeeded,
                        result_json: Some(event_payload),
                        event_kind: "OperationSucceeded".to_string(),
                        event_payload: format!(r#"{{"request_id":"{}"}}"#, request_id.as_str()),
                        outbox_event_id: None,
                        outbox_topic: None,
                        timestamp_millis: self.now_millis(),
                    })
                    .await
                {
                    // The ledger is the record of `Applied`; the Operation stays `Executing`
                    // and recovery marks it `Unknown`, which is the fail-closed outcome.
                    tracing::error!(
                        request_id = %request_id.as_str(),
                        error = %error,
                        "evolution applied but its operation could not be completed"
                    );
                }
                self.release_quietly(&binding.task_id).await;
                Ok(L3Outcome::Applied { commit })
            }
            ResumeOutcome::NeedsHumanCheck { reason } => {
                self.needs_human_check(request_id, &reason).await
            }
            ResumeOutcome::LockConflict { key, .. } => Ok(L3Outcome::ResumePending {
                reason: format!("resource {key} is held by another task"),
            }),
            ResumeOutcome::LockTimeout { .. } => Ok(L3Outcome::ResumePending {
                reason: "resource locks timed out".to_string(),
            }),
            ResumeOutcome::TaskHoldsResources { .. } => Ok(L3Outcome::ResumePending {
                reason: "approval task holds other resources".to_string(),
            }),
            ResumeOutcome::Cancelled => Ok(L3Outcome::ResumePending {
                reason: "cancelled".to_string(),
            }),
            ResumeOutcome::TaskNotRunning { .. } => {
                self.needs_human_check(request_id, "approval task is not running")
                    .await
            }
            ResumeOutcome::ApprovalNotGranted { .. } => {
                Err(status_conflict(request_id, record.status))
            }
        }
    }

    /// Changes the tier on human authority; the ledger audits and re-enters `AwaitingApproval`.
    ///
    /// Enforcement point: [`EvolutionRepository::change_tier`] refuses a terminal request, the
    /// same tier, a blank or reused authorization and an L3 target without a 40-hex
    /// `stable_commit`; nothing is written on refusal.
    pub async fn change_tier(
        &self,
        request_id: &RequestId,
        next: EvolutionTier,
        stable_commit: Option<String>,
        authorization_ref: String,
    ) -> Result<(), EvolutionL3Error> {
        self.repository
            .change_tier(
                request_id,
                next,
                stable_commit,
                authorization_ref,
                (self.clock)(),
            )
            .await?;
        Ok(())
    }

    /// Removes the Worktree and branch of a final request once the retention window elapsed.
    ///
    /// Enforcement point: a Worktree with uncommitted content is kept and the request
    /// becomes `NeedsHumanCheck`; nothing is ever force-removed.
    pub async fn cleanup(
        &self,
        request_id: &RequestId,
    ) -> Result<CleanupOutcome, EvolutionL3Error> {
        let record = self.repository.get(request_id).await?;
        if !is_final(record.status) {
            return Err(status_conflict(request_id, record.status));
        }
        let now = (self.clock)();
        if now
            < record.updated_at_millis.saturating_add(
                i64::try_from(self.policy.worktree_retention_millis).unwrap_or(i64::MAX),
            )
        {
            return Ok(CleanupOutcome::Retained {
                reason: "retention window not elapsed".to_string(),
            });
        }
        let worktree = match self.worktree.resolve(request_id.as_str()) {
            Ok(path) => path,
            Err(L3WorktreeError::Missing) => return Ok(CleanupOutcome::Absent),
            Err(error) => return Err(error.into()),
        };
        if self.worktree.has_uncommitted_changes(&worktree)? {
            let reason = L3WorktreeError::NotClean.audit_reason().to_string();
            self.record(
                request_id,
                record.status,
                EvolutionStatus::NeedsHumanCheck,
                EvolutionAuditEvent::NeedsHumanCheck {
                    reason: reason.clone(),
                },
            )
            .await?;
            return Ok(CleanupOutcome::Retained { reason });
        }
        self.worktree.remove(&worktree, request_id.as_str())?;
        Ok(CleanupOutcome::Removed)
    }

    async fn ensure_running(
        &self,
        task_id: &TaskId,
        approval_id: &ApprovalId,
        request_id: &RequestId,
        cancellation: &CancellationToken,
    ) -> Result<(), EvolutionL3Error> {
        let task = self.tasks.get(task_id).await?;
        match task.status {
            TaskStatus::Running => Ok(()),
            TaskStatus::Queued if !cancellation.is_cancelled() => {
                // The scheduler step for the one Task the approval belongs to.
                self.tasks
                    .commit_transition(TaskTransition {
                        task_id: task_id.clone(),
                        from: TaskStatus::Queued,
                        to: TaskStatus::Running,
                        event_kind: "evolution_resume".to_string(),
                        event_payload: format!(
                            r#"{{"request_id":"{}","approval_id":"{}"}}"#,
                            request_id.as_str(),
                            approval_id.as_str()
                        ),
                        outbox_event_id: format!("evolution-resume-{}", approval_id.as_str()),
                        outbox_topic: "task.approval".to_string(),
                        timestamp_millis: self.now_millis(),
                    })
                    .await?;
                self.tokens
                    .lock()
                    .expect("token manager lock")
                    .apply_task_status(task_id, TaskStatus::Running);
                Ok(())
            }
            _ => Err(status_conflict(request_id, EvolutionStatus::Validating)),
        }
    }

    async fn approval_id(&self, request_id: &RequestId) -> Result<ApprovalId, EvolutionL3Error> {
        self.repository
            .list_audit(request_id)
            .await?
            .into_iter()
            .rev()
            .find_map(|event| match event {
                EvolutionAuditEvent::AwaitingApproval { approval_id } => {
                    Some(ApprovalId::new(approval_id))
                }
                _ => None,
            })
            .ok_or(EvolutionL3Error::MissingApproval)
    }

    async fn release_quietly(&self, task_id: &TaskId) {
        if let Err(error) = self.locks.release_all(task_id).await {
            tracing::error!(
                task_id = %task_id,
                error = %error,
                "failed to release resource locks after an evolution apply"
            );
        }
    }

    async fn started(&self, request_id: &RequestId, gate: &str) -> Result<(), EvolutionL3Error> {
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Validating,
            EvolutionAuditEvent::ValidationStarted {
                gate: Some(gate.to_string()),
            },
        )
        .await
    }

    async fn finished(
        &self,
        request_id: &RequestId,
        gate: &str,
        passed: bool,
        detail: Option<&str>,
    ) -> Result<(), EvolutionL3Error> {
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Validating,
            EvolutionAuditEvent::ValidationFinished {
                gate: Some(gate.to_string()),
                passed,
                detail: detail.map(str::to_string),
            },
        )
        .await
    }

    async fn reject(
        &self,
        request_id: &RequestId,
        gate: &str,
        reason: &str,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Rejected,
            EvolutionAuditEvent::ValidationFinished {
                gate: Some(gate.to_string()),
                passed: false,
                detail: Some(reason.to_string()),
            },
        )
        .await?;
        Ok(L3Outcome::Rejected {
            reason: reason.to_string(),
        })
    }

    async fn fail(
        &self,
        request_id: &RequestId,
        reason: &str,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Failed,
            EvolutionAuditEvent::Failed {
                reason: reason.to_string(),
            },
        )
        .await?;
        Ok(L3Outcome::Failed {
            reason: reason.to_string(),
        })
    }

    async fn needs_human_check(
        &self,
        request_id: &RequestId,
        reason: &str,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::NeedsHumanCheck,
            EvolutionAuditEvent::NeedsHumanCheck {
                reason: reason.to_string(),
            },
        )
        .await?;
        Ok(L3Outcome::NeedsHumanCheck {
            reason: reason.to_string(),
        })
    }

    async fn cancel(
        &self,
        request_id: &RequestId,
        from: EvolutionStatus,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        self.record(
            request_id,
            from,
            EvolutionStatus::Failed,
            EvolutionAuditEvent::Failed {
                reason: "cancelled".to_string(),
            },
        )
        .await?;
        Ok(L3Outcome::Cancelled)
    }

    async fn record(
        &self,
        request_id: &RequestId,
        expected: EvolutionStatus,
        next: EvolutionStatus,
        event: EvolutionAuditEvent,
    ) -> Result<(), EvolutionL3Error> {
        self.repository
            .record_status(request_id, expected, next, event, (self.clock)())
            .await?;
        Ok(())
    }

    fn now_millis(&self) -> u64 {
        (self.clock)().max(0) as u64
    }
}

fn policy_violation(
    declared: &[String],
    touched: &[String],
    allowed_paths: &[String],
) -> Option<&'static str> {
    for path in declared.iter().chain(touched) {
        match check_path_policy(path, allowed_paths) {
            PathPolicyVerdict::Allowed => {}
            PathPolicyVerdict::Malformed => return Some("malformed path"),
            PathPolicyVerdict::Forbidden => return Some("supervisor path"),
            PathPolicyVerdict::NotAllowed => return Some("path not allowed"),
        }
    }
    if touched.is_empty() {
        Some("patch changed nothing")
    } else {
        None
    }
}

fn digest(value: &str) -> String {
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sanitize_approver(approver: &str) -> String {
    let approver = approver.trim();
    if approver.is_empty() {
        "unknown".to_string()
    } else {
        approver.chars().take(128).collect()
    }
}

fn status_conflict(request_id: &RequestId, status: EvolutionStatus) -> EvolutionL3Error {
    StorageError::Conflict {
        resource: format!(
            "evolution request {} in status {}",
            request_id.as_str(),
            status.as_str()
        ),
    }
    .into()
}
