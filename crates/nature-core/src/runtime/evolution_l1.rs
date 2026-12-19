// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! L1 controlled evolution: one atomic Skill write bound to the evolution ledger
//! (RFC 0268 sections 2 and 5).
//!
//! The pipeline is `validate -> atomic write -> read back -> audit commit -> Applied`. Every
//! state change is one conditional `record_status` with its audit event; the tier is never
//! changed here. Cancellation is honoured only at checkpoints where nothing has been written,
//! so a cancelled request never leaves a half-applied Skill or a temporary file behind.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::contracts::errors::StorageError;
use crate::contracts::evolution::{
    EvolutionAuditEvent, EvolutionRepository, EvolutionStatus, EvolutionTarget, EvolutionTier,
    RequestId,
};
use crate::contracts::evolution_l1::{SkillFileError, SkillFilePort};

/// Gate name recorded on every L1 `ValidationStarted` / `ValidationFinished` event.
pub const L1_GATE: &str = "l1_write";

/// Injected wall clock in epoch milliseconds.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Failures of the L1 pipeline that are not request outcomes.
#[derive(Debug, thiserror::Error)]
pub enum EvolutionL1Error {
    /// The ledger refused a transition or is unavailable; the stored status is authoritative.
    #[error("evolution ledger: {0}")]
    Storage(#[from] StorageError),
    /// The request is not an L1 `Skill` request.
    #[error("request is not an L1 skill request")]
    NotL1SkillRequest,
    /// The Skill files or audit repository could not be used.
    #[error("skill files: {0}")]
    Files(#[from] SkillFileError),
    /// No `Applied` audit event names the commit to roll back.
    #[error("no applied commit recorded for rollback")]
    MissingAppliedCommit,
    /// Cancelled before the rollback changed anything.
    #[error("rollback cancelled")]
    Cancelled,
}

/// Terminal result of one L1 apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum L1Outcome {
    /// The Skill file is written, read back and recorded in the audit repository.
    Applied {
        /// SHA-256 of the written content.
        digest: String,
        /// Audit commit that records the write.
        commit: String,
    },
    /// Validation refused the request; nothing was written.
    Rejected {
        /// Sanitized reason.
        reason: String,
    },
    /// A step failed after validation.
    Failed {
        /// Sanitized reason.
        reason: String,
    },
    /// The written content does not match what was written; a human must inspect.
    NeedsHumanCheck {
        /// Sanitized reason.
        reason: String,
    },
    /// Cancelled at a checkpoint before anything was written.
    Cancelled,
}

/// Runs L1 Skill requests against the evolution ledger and the Skill file Port.
pub struct L1SkillPipeline {
    repository: Arc<dyn EvolutionRepository>,
    files: Arc<dyn SkillFilePort>,
    clock: Clock,
}

impl std::fmt::Debug for L1SkillPipeline {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("L1SkillPipeline")
            .finish_non_exhaustive()
    }
}

impl L1SkillPipeline {
    /// Uses the system clock for audit timestamps.
    pub fn new(repository: Arc<dyn EvolutionRepository>, files: Arc<dyn SkillFilePort>) -> Self {
        Self::with_clock(repository, files, Arc::new(system_epoch_millis))
    }

    /// Builds the pipeline with an injected clock.
    pub fn with_clock(
        repository: Arc<dyn EvolutionRepository>,
        files: Arc<dyn SkillFilePort>,
        clock: Clock,
    ) -> Self {
        Self {
            repository,
            files,
            clock,
        }
    }

    /// Applies the content of one `Requested` L1 request.
    pub async fn apply(
        &self,
        request_id: &RequestId,
        content: &[u8],
        cancellation: &CancellationToken,
    ) -> Result<L1Outcome, EvolutionL1Error> {
        let record = self.repository.get(request_id).await?;
        let (slug, relative_path, declared_digest) = match &record.request.target {
            EvolutionTarget::Skill {
                slug,
                relative_path,
                content_sha256,
            } if record.request.tier == EvolutionTier::L1 => {
                (slug.clone(), relative_path.clone(), content_sha256.clone())
            }
            _ => return Err(EvolutionL1Error::NotL1SkillRequest),
        };
        if cancellation.is_cancelled() {
            self.cancel_from(request_id, EvolutionStatus::Requested)
                .await?;
            return Ok(L1Outcome::Cancelled);
        }
        self.record(
            request_id,
            EvolutionStatus::Requested,
            EvolutionStatus::Validating,
            EvolutionAuditEvent::ValidationStarted {
                gate: Some(L1_GATE.to_string()),
            },
        )
        .await?;

        let expected = digest_bytes(content);
        let validation = self
            .files
            .validate(&slug, &relative_path)
            .map_err(|error| error.audit_reason().to_string())
            .and_then(|()| {
                if expected == declared_digest {
                    Ok(())
                } else {
                    Err("content digest mismatch".to_string())
                }
            });
        if let Err(reason) = validation {
            self.reject(request_id, &reason).await?;
            return Ok(L1Outcome::Rejected { reason });
        }
        if cancellation.is_cancelled() {
            self.cancel_from(request_id, EvolutionStatus::Validating)
                .await?;
            return Ok(L1Outcome::Cancelled);
        }
        let written = match self
            .files
            .write(&slug, &relative_path, content, request_id.as_str())
        {
            Ok(written) => written,
            Err(_) => {
                self.fail(request_id, "atomic write failed").await?;
                return Ok(L1Outcome::Failed {
                    reason: "atomic write failed".to_string(),
                });
            }
        };
        if written != expected {
            let reason = "tampered";
            self.record(
                request_id,
                EvolutionStatus::Validating,
                EvolutionStatus::NeedsHumanCheck,
                EvolutionAuditEvent::NeedsHumanCheck {
                    reason: reason.to_string(),
                },
            )
            .await?;
            return Ok(L1Outcome::NeedsHumanCheck {
                reason: reason.to_string(),
            });
        }
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Validating,
            EvolutionAuditEvent::ValidationFinished {
                gate: Some(L1_GATE.to_string()),
                passed: true,
                detail: None,
            },
        )
        .await?;

        let commit = match self.files.audit_commit(
            &slug,
            &relative_path,
            content,
            request_id.as_str(),
            &written,
        ) {
            Ok(commit) => commit,
            Err(_) => {
                self.fail(request_id, "skill written but audit commit failed")
                    .await?;
                return Ok(L1Outcome::Failed {
                    reason: "skill written but audit commit failed".to_string(),
                });
            }
        };
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Applied,
            EvolutionAuditEvent::Applied {
                digest_or_commit: commit.clone(),
            },
        )
        .await?;
        Ok(L1Outcome::Applied {
            digest: written,
            commit,
        })
    }

    /// Rolls back an `Applied` L1 request and returns the revert commit.
    ///
    /// The audit commit is reverted first; the Skill file is then restored from the parent
    /// commit (removed when it did not exist there). Enforcement point: a failure while
    /// restoring moves the request to `NeedsHumanCheck` instead of `RolledBack`.
    pub async fn rollback(
        &self,
        request_id: &RequestId,
        cancellation: &CancellationToken,
    ) -> Result<String, EvolutionL1Error> {
        let record = self.repository.get(request_id).await?;
        let (slug, relative_path) = match &record.request.target {
            EvolutionTarget::Skill {
                slug,
                relative_path,
                ..
            } => (slug.clone(), relative_path.clone()),
            _ => return Err(EvolutionL1Error::NotL1SkillRequest),
        };
        if record.status != EvolutionStatus::Applied {
            return Err(StorageError::Conflict {
                resource: format!("evolution request {} status", request_id.as_str()),
            }
            .into());
        }
        if cancellation.is_cancelled() {
            return Err(EvolutionL1Error::Cancelled);
        }
        let applied_commit = self
            .repository
            .list_audit(request_id)
            .await?
            .into_iter()
            .rev()
            .find_map(|event| match event {
                EvolutionAuditEvent::Applied { digest_or_commit } => Some(digest_or_commit),
                _ => None,
            })
            .ok_or(EvolutionL1Error::MissingAppliedCommit)?;
        let previous = self
            .files
            .previous_content(&applied_commit, &slug, &relative_path)?;
        let revert_commit = self.files.audit_revert(&applied_commit)?;
        if self
            .files
            .restore(
                &slug,
                &relative_path,
                previous.as_deref(),
                request_id.as_str(),
            )
            .is_err()
        {
            self.record(
                request_id,
                EvolutionStatus::Applied,
                EvolutionStatus::NeedsHumanCheck,
                EvolutionAuditEvent::NeedsHumanCheck {
                    reason: "rollback restore failed".to_string(),
                },
            )
            .await?;
            return Err(EvolutionL1Error::Files(SkillFileError::Io(
                "rollback restore failed".to_string(),
            )));
        }
        self.record(
            request_id,
            EvolutionStatus::Applied,
            EvolutionStatus::RolledBack,
            EvolutionAuditEvent::RolledBack {
                commit: revert_commit.clone(),
            },
        )
        .await?;
        Ok(revert_commit)
    }

    async fn reject(&self, request_id: &RequestId, reason: &str) -> Result<(), EvolutionL1Error> {
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Rejected,
            EvolutionAuditEvent::ValidationFinished {
                gate: Some(L1_GATE.to_string()),
                passed: false,
                detail: Some(reason.to_string()),
            },
        )
        .await
    }

    async fn fail(&self, request_id: &RequestId, reason: &str) -> Result<(), EvolutionL1Error> {
        self.record(
            request_id,
            EvolutionStatus::Validating,
            EvolutionStatus::Failed,
            EvolutionAuditEvent::Failed {
                reason: reason.to_string(),
            },
        )
        .await
    }

    async fn cancel_from(
        &self,
        request_id: &RequestId,
        from: EvolutionStatus,
    ) -> Result<(), EvolutionL1Error> {
        self.record(
            request_id,
            from,
            EvolutionStatus::Failed,
            EvolutionAuditEvent::Failed {
                reason: "cancelled".to_string(),
            },
        )
        .await
    }

    async fn record(
        &self,
        request_id: &RequestId,
        expected: EvolutionStatus,
        next: EvolutionStatus,
        event: EvolutionAuditEvent,
    ) -> Result<(), EvolutionL1Error> {
        self.repository
            .record_status(request_id, expected, next, event, (self.clock)())
            .await?;
        Ok(())
    }
}

fn digest_bytes(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn system_epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}
