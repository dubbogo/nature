// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! L3 controlled evolution: a core change applied, gated and committed inside a Runtime-owned
//! Worktree, then handed to a human (RFC 0268 sections 4 and 5).
//!
//! Pipeline: `worktree -> HEAD == stable_commit -> patch -> path policy -> gates -> path
//! policy again -> one commit -> approval`. Every status change is one conditional
//! `record_status` with its audit event; a pipeline outcome never changes the tier. `Applied`
//! means "approved and gated": the commit lives on `evolution/<request_id>` and nothing here
//! can merge, push or write the source checkout.
//!
//! # Approval is the resumed Turn
//!
//! The request is bound to the Task and Attempt that proposed it ([`L3ApprovalBinding`]).
//! `run` suspends that Task through the existing `ApprovalGate` (`Running ->
//! WaitingApproval`, locks released) and the human decision goes through the same gate
//! (`WaitingApproval -> Queued` on a grant, `-> NeedsHumanCheck` on a rejection). The
//! scheduler then re-queues the Task exactly as for any approval (`Queued -> Running`,
//! re-acquiring the locks), and the resumed Turn calls [`L3CorePipeline::decide`] a second
//! time. `decide` never moves the Task onto `Running`: the resumed call requires the Task
//! to be `Running` and to hold the configured resources, and ends in `Running -> Completed`
//! after `Applied` or
//! `Running -> NeedsHumanCheck` on drift (legal edges of spec §8.2).
//!
//! # Order of a grant
//!
//! Locks are confirmed, the Worktree snapshot and the commit's first parent are validated,
//! then `Validating -> Applied` is recorded, and only then is the one-shot ticket consumed.
//! Nothing executes after the approval, so no external side effect follows the ticket; the
//! ticket is still consumed because the existing API couples it with an Operation row, which
//! is completed `Succeeded` right away.
//!
//! # Crash recovery
//!
//! | Restart finds | Meaning | Human action |
//! |---|---|---|
//! | `Validating` without a running pipeline | a gate, the commit or `Applied` may not have completed; the Worktree may hold an applied patch | inspect the Worktree; nothing was approved |
//! | `AwaitingApproval` | the commit exists, no decision recorded | decide through the approval path |
//! | `Validating` after `HumanDecided { granted: true }` | the resumed Turn was interrupted before `Applied` | re-run the Task; `decide` resumes from the validation |
//! | `Applied`, approval not `consumed` | the ticket step did not complete | re-run `decide`: it only finishes the ticket step (no-op when the approval was already pruned) |
//! | `Applied`, Operation `Executing` | completion did not commit | recovery marks it `Unknown`; confirm nothing executed and close it |
//!
//! # Discarding the patch
//!
//! A request refused by the path policy or a gate leaves a clean Worktree at the stable
//! commit so the retention cleanup can run; the audit detail names the gate or the path that
//! refused it. The patch is the caller's input (`run` takes it by argument), never stored
//! state. Human rejection and drift keep the Worktree as it is for inspection.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::contracts::errors::{ApprovalError, StorageError};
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
    WorktreeStatePort, WorktreeStateValidator, WorktreeValidation,
};
use crate::kernel::scoped_token::ScopedTokenManager;
use crate::runtime::approval_gate::{ApprovalGate, ApprovalRequest, SnapshotValidator};
use crate::runtime::evolution_l1::Clock;
use crate::runtime::resource_lock::{ResourceLockManager, ResourceLockPolicy};

/// Gate name of Worktree creation and the stable-commit check.
pub const L3_WORKTREE_GATE: &str = "l3_worktree";
/// Gate name of patch application and the path policy.
pub const L3_PATCH_GATE: &str = "l3_patch";
/// Gate name of the single patch commit, including the path policy recheck before it.
pub const L3_COMMIT_GATE: &str = "l3_commit";
/// Gate name of the audited restart that follows a tier escalation.
pub const L3_ESCALATION_GATE: &str = "l3_escalation";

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
    /// Supervisor path.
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
            if prefix.trim() != prefix {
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
/// The Task must be `Running` when the approval is requested and again when the scheduler
/// resumes it into [`L3CorePipeline::decide`].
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
    /// The resume did not complete; the request stays resumable through `decide`.
    ResumePending {
        /// Sanitized reason, for example a cancellation.
        reason: String,
    },
    /// Approved and gated; `commit` is on `evolution/<request_id>`, never merged.
    Applied {
        /// The approved patch commit.
        commit: String,
    },
    /// Refused by validation, the path policy, a gate or a human.
    Rejected {
        /// Sanitized reason naming the gate or path that refused.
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
    /// A Worktree step failed.
    #[error("l3 worktree: {0}")]
    Worktree(#[from] L3WorktreeError),
    /// The request is not an L3 `CorePatch` request.
    #[error("request is not an L3 core patch request")]
    NotL3Request,
    /// No `AwaitingApproval` audit event names an approval.
    #[error("no approval recorded for the request")]
    MissingApproval,
    /// The supplied binding does not match the recorded approval.
    #[error("approval binding does not match the recorded approval")]
    BindingMismatch,
    /// The bound Task is not `Running` under the scheduler.
    #[error("the bound task is {status}, not running under the scheduler")]
    TaskNotRunning {
        /// Status found in the ledger.
        status: TaskStatus,
    },
    /// The bound Task does not hold one of the configured resources.
    #[error("the bound task does not hold resource {key}")]
    LockNotHeld {
        /// Resource key that is missing or expired.
        key: String,
    },
    /// This pipeline only escalates; the request already is L3.
    #[error("request is already {current:?}; this pipeline exposes no de-escalation")]
    TierChangeRefused {
        /// Current tier of the request.
        current: EvolutionTier,
    },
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

/// One path the policy refused.
struct PolicyViolation {
    kind: &'static str,
    path: String,
}

impl PolicyViolation {
    fn reason(&self) -> String {
        if self.path.is_empty() {
            self.kind.to_string()
        } else {
            format!("{}: {}", self.kind, self.path)
        }
    }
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
    L: ResourceLockRepository + Send + Sync + 'static,
    W: WorktreeStatePort + Clone + Send + Sync + 'static,
    O: OperationRepository + Send + Sync + 'static,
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
        Self {
            repository,
            worktree,
            gates,
            policy,
            resource_keys,
            gate: ApprovalGate::new(approvals.clone(), tasks.clone(), tokens.clone()),
            locks: ResourceLockManager::new(locks, ResourceLockPolicy::default()),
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
        if let Some(violation) = policy_violation(&declared, &touched, self.policy.allowed_paths())
        {
            let _ = self.worktree.discard_changes(&worktree);
            return self
                .reject(request_id, L3_PATCH_GATE, &violation.reason())
                .await;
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

        // The gates ran the patch's own code with the Worktree writable and the commit
        // stages everything: the policy is rechecked on the paths as they are now, and any
        // violation refuses the request before a commit exists.
        if cancellation.is_cancelled() {
            let _ = self.worktree.discard_changes(&worktree);
            return self.cancel(request_id, EvolutionStatus::Validating).await;
        }
        self.started(request_id, L3_COMMIT_GATE).await?;
        let touched = match self.worktree.changed_paths(&worktree) {
            Ok(paths) => paths,
            Err(error) => return self.fail(request_id, error.audit_reason()).await,
        };
        if let Some(violation) = policy_violation(&declared, &touched, self.policy.allowed_paths())
        {
            let _ = self.worktree.discard_changes(&worktree);
            return self
                .reject(
                    request_id,
                    L3_COMMIT_GATE,
                    &format!("path policy violated after gates: {}", violation.path),
                )
                .await;
        }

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

    /// Applies a human decision, or resumes a granted request from the resumed Turn.
    ///
    /// Two calls are expected for a grant. The first records the decision through the
    /// approval gate, which queues the Task, and returns [`L3Outcome::ResumePending`]; the
    /// scheduler then resumes the Task. The second is the resumed Turn and requires the
    /// bound Task to be `Running` and to hold every configured resource (`TaskNotRunning` /
    /// `LockNotHeld` otherwise). A rejection is decided in one call.
    ///
    /// Enforcement points: the decision goes through the existing approval gate; the resume
    /// validates that the bound Task is `Running` and holds every configured resource; the
    /// Worktree snapshot and the commit's first parent must still match; `Applied` is
    /// recorded before the one-shot ticket is consumed. Drift leaves `NeedsHumanCheck` with
    /// the Worktree kept. Idempotent: an `Applied` request only finishes its ticket step.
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
        let approval = match self.approvals.get(&approval_id).await {
            Ok(approval) => Some(approval),
            Err(ApprovalError::Storage(StorageError::NotFound { .. }))
                if record.status == EvolutionStatus::Applied =>
            {
                // Recovery prunes approvals of Tasks that are no longer waiting; the
                // `Applied` record is complete and nothing is left to consume.
                None
            }
            Err(error) => return Err(error.into()),
        };
        let approved_commit = approval
            .as_ref()
            .filter(|approval| {
                approval.task_id == binding.task_id && approval.attempt_id == binding.attempt_id
            })
            .map(|approval| approval.worktree_head.clone());
        if approval.is_some() && approved_commit.is_none() {
            return Err(EvolutionL3Error::BindingMismatch);
        }
        let decided = EvolutionAuditEvent::HumanDecided {
            granted,
            approver: sanitize_approver(approver),
        };
        let mut decided_now = false;
        match record.status {
            EvolutionStatus::Applied => {
                if let Some(approval) = approval.filter(|approval| approval.status == "approved") {
                    return self
                        .finish_apply(
                            request_id,
                            binding,
                            &approval_id,
                            &approval.snapshot_hash,
                            approval.worktree_head,
                        )
                        .await;
                }
                return Ok(L3Outcome::Applied {
                    commit: approved_commit.unwrap_or_default(),
                });
            }
            EvolutionStatus::AwaitingApproval => {
                let Some(approval) = approval.as_ref() else {
                    return Err(EvolutionL3Error::MissingApproval);
                };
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
                    decided_now = true;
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
                    "approved" if granted => {}
                    _ => return Err(status_conflict(request_id, record.status)),
                }
                if decided_now {
                    // The gate queued the Task (`WaitingApproval -> Queued`); only the
                    // scheduler may move it onto `Running`. The resumed Turn calls back.
                    return Ok(L3Outcome::ResumePending {
                        reason: "approved; waiting for the scheduler to resume the task"
                            .to_string(),
                    });
                }
            }
            EvolutionStatus::Validating if granted && approved_commit.is_some() => {}
            _ => return Err(status_conflict(request_id, record.status)),
        }

        // The resumed Turn: the scheduler moved the Task `Queued -> Running` and holds the
        // locks. Nothing below starts the Task.
        let task = self.tasks.get(&binding.task_id).await?;
        if task.status != TaskStatus::Running {
            return Err(EvolutionL3Error::TaskNotRunning {
                status: task.status,
            });
        }
        let now = self.now_millis();
        let held = self.locks.held_keys(&binding.task_id, now).await?;
        if let Some(key) = self.resource_keys.iter().find(|key| !held.contains(key)) {
            return Err(EvolutionL3Error::LockNotHeld { key: key.clone() });
        }
        self.record(
            request_id,
            EvolutionStatus::AwaitingApproval,
            EvolutionStatus::Validating,
            decided,
        )
        .await?;
        if cancellation.is_cancelled() {
            return Ok(L3Outcome::ResumePending {
                reason: "cancelled".to_string(),
            });
        }

        let commit = approved_commit.ok_or(EvolutionL3Error::MissingApproval)?;
        let approval = self.approvals.get(&approval_id).await?;
        let worktree = match self.worktree.resolve(request_id.as_str()) {
            Ok(path) => path,
            Err(L3WorktreeError::Missing) => {
                return self
                    .halt_task(request_id, binding, &approval_id, "worktree not found", now)
                    .await;
            }
            Err(error) => return Err(error.into()),
        };
        let workdir = worktree.to_string_lossy().to_string();
        let snapshot = match self.state.snapshot(workdir.clone()).await {
            Ok(snapshot) => snapshot,
            Err(_) => {
                return self
                    .halt_task(
                        request_id,
                        binding,
                        &approval_id,
                        "worktree state unreadable",
                        now,
                    )
                    .await;
            }
        };
        let validation = SnapshotValidator::new(self.state.clone())
            .validate(&snapshot, workdir)
            .await?;
        let parent = self.worktree.first_parent(&worktree, &commit)?;
        if snapshot.head != approval.worktree_head
            || snapshot.state_hash != approval.snapshot_hash
            || validation != WorktreeValidation::Match
        {
            return self
                .halt_task(
                    request_id,
                    binding,
                    &approval_id,
                    "worktree drifted since approval",
                    now,
                )
                .await;
        }
        if parent.as_deref() != record.request.stable_commit.as_deref() {
            return self
                .halt_task(
                    request_id,
                    binding,
                    &approval_id,
                    "approved commit is not on the stable commit",
                    now,
                )
                .await;
        }

        // `Applied` first: it is the record of "approved and gated". The ticket step below
        // never executes anything, so a crash between the two leaves nothing half-done.
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Applied,
            EvolutionAuditEvent::Applied {
                digest_or_commit: commit.clone(),
            },
        )
        .await?;
        self.finish_apply(
            request_id,
            binding,
            &approval_id,
            &approval.snapshot_hash,
            commit,
        )
        .await
    }

    /// Escalates an L1/L2 request to L3 on a new human authorization and runs the L3 pipeline.
    ///
    /// Enforcement points: an empty patch is refused with `PreconditionFailed` before any
    /// ledger write; the audited ledger `change_tier` requires a new `authorization_ref`, a
    /// 40-hex `stable_commit` and a non-terminal request; the request is then restarted
    /// (`AwaitingApproval -> Requested`) so the approval it ends up with is bound to a gated
    /// commit. De-escalation is not exposed here.
    pub async fn escalate_to_l3(
        &self,
        request_id: &RequestId,
        stable_commit: String,
        authorization_ref: String,
        patch: &[u8],
        binding: &L3ApprovalBinding,
        cancellation: &CancellationToken,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        if patch.is_empty() {
            return Err(StorageError::PreconditionFailed {
                reason: "escalation to L3 requires a patch".to_string(),
            }
            .into());
        }
        let record = self.repository.get(request_id).await?;
        if record.request.tier == EvolutionTier::L3 {
            return Err(EvolutionL3Error::TierChangeRefused {
                current: EvolutionTier::L3,
            });
        }
        self.repository
            .change_tier(
                request_id,
                EvolutionTier::L3,
                EvolutionTarget::CorePatch { paths: Vec::new() },
                Some(stable_commit),
                authorization_ref,
                (self.clock)(),
            )
            .await?;
        self.record(
            request_id,
            EvolutionStatus::AwaitingApproval,
            EvolutionStatus::Requested,
            EvolutionAuditEvent::ValidationStarted {
                gate: Some(L3_ESCALATION_GATE.to_string()),
            },
        )
        .await?;
        self.run(request_id, patch, binding, cancellation).await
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

    /// Consumes the one-shot ticket for an `Applied` request and completes the bound Task.
    ///
    /// The existing ticket API is fused with an Operation row (`begin_execution` issues and
    /// consumes the ticket in one transaction); nothing executes afterwards, so the Operation
    /// is completed `Succeeded` immediately. A failure between the two leaves `Executing`,
    /// which recovery turns into `Unknown` and a human closes. The Task ends on the legal
    /// `Running -> Completed` edge and its locks are released.
    async fn finish_apply(
        &self,
        request_id: &RequestId,
        binding: &L3ApprovalBinding,
        approval_id: &ApprovalId,
        snapshot_hash: &str,
        commit: String,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        let now = self.now_millis();
        let operation_id = OperationId::new(format!("evolution-{}", request_id.as_str()));
        let event_payload = format!(
            r#"{{"request_id":"{}","commit":"{}"}}"#,
            request_id.as_str(),
            commit
        );
        self.operations
            .begin_execution(OperationExecutionRequest {
                operation: OperationRecord {
                    operation_id: operation_id.clone(),
                    task_id: binding.task_id.clone(),
                    attempt_id: binding.attempt_id.clone(),
                    tool_name: L3_OPERATION_TOOL.to_string(),
                    args_hash: digest(&commit),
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
                workdir: self
                    .worktree
                    .resolve(request_id.as_str())
                    .map(|path| path.to_string_lossy().to_string())
                    .unwrap_or_default(),
                snapshot_hash: snapshot_hash.to_string(),
                allow_network: false,
                event_kind: "OperationExecuting".to_string(),
                event_payload: event_payload.clone(),
                outbox_event_id: None,
                outbox_topic: None,
                timestamp_millis: now,
            })
            .await?;
        if let Err(error) = self
            .operations
            .complete_execution(OperationCompletion {
                operation_id,
                outcome: OperationOutcome::Succeeded,
                result_json: Some(event_payload.clone()),
                event_kind: "OperationSucceeded".to_string(),
                event_payload: format!(r#"{{"request_id":"{}"}}"#, request_id.as_str()),
                outbox_event_id: None,
                outbox_topic: None,
                timestamp_millis: self.now_millis(),
            })
            .await
        {
            // `Applied` is already recorded; recovery closes the Operation as `Unknown`.
            tracing::error!(
                request_id = %request_id.as_str(),
                error = %error,
                "evolution applied but its operation could not be completed"
            );
            return Err(error.into());
        }
        self.tasks
            .commit_transition(TaskTransition {
                task_id: binding.task_id.clone(),
                from: TaskStatus::Running,
                to: TaskStatus::Completed,
                event_kind: "evolution_applied".to_string(),
                event_payload,
                outbox_event_id: format!("evolution-applied-{}", approval_id.as_str()),
                outbox_topic: "task.approval".to_string(),
                timestamp_millis: self.now_millis(),
            })
            .await?;
        self.tokens
            .lock()
            .expect("token manager lock")
            .apply_task_status(&binding.task_id, TaskStatus::Completed);
        self.release_quietly(&binding.task_id).await;
        Ok(L3Outcome::Applied { commit })
    }

    /// Records `Validating -> NeedsHumanCheck` and moves the bound Task off `Running`.
    async fn halt_task(
        &self,
        request_id: &RequestId,
        binding: &L3ApprovalBinding,
        approval_id: &ApprovalId,
        reason: &str,
        now: u64,
    ) -> Result<L3Outcome, EvolutionL3Error> {
        self.needs_human_check(request_id, reason).await?;
        self.tasks
            .commit_transition(TaskTransition {
                task_id: binding.task_id.clone(),
                from: TaskStatus::Running,
                to: TaskStatus::NeedsHumanCheck,
                event_kind: "evolution_needs_human_check".to_string(),
                event_payload: format!(
                    r#"{{"request_id":"{}","approval_id":"{}","reason":"{reason}"}}"#,
                    request_id.as_str(),
                    approval_id.as_str()
                ),
                outbox_event_id: format!("evolution-needs-human-check-{}", approval_id.as_str()),
                outbox_topic: "task.approval".to_string(),
                timestamp_millis: now,
            })
            .await?;
        self.tokens
            .lock()
            .expect("token manager lock")
            .apply_task_status(&binding.task_id, TaskStatus::NeedsHumanCheck);
        self.release_quietly(&binding.task_id).await;
        Ok(L3Outcome::NeedsHumanCheck {
            reason: reason.to_string(),
        })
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
                "failed to release resource locks after an evolution decision"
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
) -> Option<PolicyViolation> {
    for path in declared.iter().chain(touched) {
        let kind = match check_path_policy(path, allowed_paths) {
            PathPolicyVerdict::Allowed => continue,
            PathPolicyVerdict::Malformed => "malformed path",
            PathPolicyVerdict::Forbidden => "supervisor path",
            PathPolicyVerdict::NotAllowed => "path not allowed",
        };
        return Some(PolicyViolation {
            kind,
            path: path.clone(),
        });
    }
    if touched.is_empty() {
        Some(PolicyViolation {
            kind: "patch changed nothing",
            path: String::new(),
        })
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
