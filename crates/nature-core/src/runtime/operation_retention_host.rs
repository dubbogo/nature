// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Deterministic Operation Review retention planning (spec Phase 10).

use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;

use crate::contracts::errors::OperationRetentionError;
use crate::contracts::models::{OperationRetentionAction, OperationRetentionWindowOrigin};
use crate::contracts::ports::OperationRetentionPolicyInput;

/// Sanitized category targeted by a retention erasure plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum OperationRetentionTargetCategory {
    /// Payload references belonging to reviewed Operations.
    ReviewedOperationReferencedPayloads,
}

impl OperationRetentionTargetCategory {
    /// Stable sanitized string used by host inspection.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReviewedOperationReferencedPayloads => "ReviewedOperationReferencedPayloads",
        }
    }
}

/// Sanitized target shape for host-owned erasure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum OperationRetentionTargetShape {
    /// Host-held references; authoritative ledger records are not targets.
    HostHeldPayloadReferences,
}

/// Sanitized source category of a plan's retention-window origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum OperationRetentionWindowOriginKind {
    /// The origin timestamp came from the Runtime's injected clock.
    InjectedClock,
    /// The origin timestamp came from an immutable persisted review time.
    PersistedReviewTime,
}

impl OperationRetentionWindowOriginKind {
    /// Stable sanitized string used by host inspection.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InjectedClock => "InjectedClock",
            Self::PersistedReviewTime => "PersistedReviewTime",
        }
    }
}

impl OperationRetentionTargetShape {
    /// Stable sanitized string used by host inspection.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HostHeldPayloadReferences => "HostHeldPayloadReferences",
        }
    }
}

/// Deterministic, sanitized instruction describing host-owned erasure work.
///
/// The plan deliberately contains no target identifiers, credentials, authorization context,
/// evidence bodies, prompts, model output, session records, paths, reviewer identities, or
/// execution results. It never carries permission to mutate ledger facts or Task state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OperationRetentionErasurePlan {
    /// Controlled payload-reference category selected by the only supported action.
    pub target_category: OperationRetentionTargetCategory,
    /// Validated retention-window origin.
    pub window_origin_kind: OperationRetentionWindowOriginKind,
    /// Epoch-millisecond origin timestamp copied without transformation.
    pub window_origin_millis: u64,
    /// Representable epoch-millisecond endpoint computed during policy validation.
    pub window_endpoint_millis: u64,
    /// Shape the host must use when selecting and erasing its own targets.
    pub target_shape: OperationRetentionTargetShape,
}

/// Failure returned when a host executor cannot prove that erasure succeeded.
///
/// Failure evidence is owned and retained by the host; the Runtime intentionally exposes no
/// reason that could become a sensitive log field or a success/failure inference signal.
#[derive(Debug, thiserror::Error)]
#[error("operation retention erasure failed")]
pub struct OperationRetentionErasureError;

/// Host-owned execution boundary for one validated plan.
///
/// The Runtime never calls this Port itself, schedules it, records it in an Outbox, or retries
/// it. The trusted host invokes it exactly once after authorization and its own pre-execution
/// audit record; any `Err` means the payload state is failed or uncertain.
#[async_trait]
pub trait OperationRetentionErasureExecutor: Send + Sync {
    /// Executes the host-selected targets represented by the plan.
    async fn erase(
        &self,
        plan: Arc<OperationRetentionErasurePlan>,
    ) -> Result<(), OperationRetentionErasureError>;
}

/// Fail-closed trusted-host boundary for planning Operation payload retention.
pub struct OperationRetentionHostService;

impl OperationRetentionHostService {
    /// Creates the pure planning and one-shot delegation boundary.
    pub const fn new() -> Self {
        Self
    }

    /// Maps a validated policy to its deterministic plan and invokes the host executor once.
    ///
    /// Invalid input returns before an executor reference or plan exists. Successful planning
    /// itself performs no storage, event, Task-state or external operation. An executor failure
    /// is returned unchanged in certainty semantics and is never retried.
    pub async fn erase(
        self,
        policy_input: OperationRetentionPolicyInput,
        executor: Arc<dyn OperationRetentionErasureExecutor>,
    ) -> Result<OperationRetentionErasurePlan, OperationRetentionHostError> {
        let plan = Self::plan(policy_input)?;
        executor
            .erase(Arc::new(plan))
            .await
            .map_err(|OperationRetentionErasureError| OperationRetentionHostError::ErasureFailed)?;
        Ok(plan)
    }

    /// Maps an already-validated policy to its deterministic plan without any side effect.
    ///
    /// A missing or unsupported action is a validation-time failure; it never becomes an empty
    /// plan or a no-op. The only currently controlled action selects reviewed Operation payload
    /// references while requiring the host to retain minimum audit fields.
    pub fn plan(
        policy_input: OperationRetentionPolicyInput,
    ) -> Result<OperationRetentionErasurePlan, OperationRetentionHostError> {
        let policy = policy_input.validate()?;
        match policy.action() {
            OperationRetentionAction::EraseReferencedPayloads => {}
        }

        let (window_origin_kind, window_origin_millis) = match policy.window_origin() {
            OperationRetentionWindowOrigin::InjectedClock { timestamp_millis } => (
                OperationRetentionWindowOriginKind::InjectedClock,
                timestamp_millis,
            ),
            OperationRetentionWindowOrigin::PersistedReviewTime { timestamp_millis } => (
                OperationRetentionWindowOriginKind::PersistedReviewTime,
                timestamp_millis,
            ),
        };

        Ok(OperationRetentionErasurePlan {
            target_category: OperationRetentionTargetCategory::ReviewedOperationReferencedPayloads,
            window_origin_kind,
            window_origin_millis,
            window_endpoint_millis: policy.window_endpoint_millis(),
            target_shape: OperationRetentionTargetShape::HostHeldPayloadReferences,
        })
    }
}

impl Default for OperationRetentionHostService {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for OperationRetentionHostService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("OperationRetentionHostService")
    }
}

/// Failures of the trusted-host retention boundary.
#[derive(Debug, thiserror::Error)]
pub enum OperationRetentionHostError {
    /// Policy validation failed before planning or any boundary call.
    #[error(transparent)]
    InvalidPolicy(#[from] OperationRetentionError),
    /// The host executor failed or reported an uncertain result.
    #[error("operation retention erasure failed")]
    ErasureFailed,
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use serde_json::json;

    fn policy_input() -> OperationRetentionPolicyInput {
        OperationRetentionPolicyInput {
            retention_duration_millis: 1_000,
            window_origin: OperationRetentionWindowOrigin::PersistedReviewTime {
                timestamp_millis: 42,
            },
            action: Some(OperationRetentionAction::EraseReferencedPayloads),
        }
    }

    #[derive(Default)]
    struct TestExecutor {
        plans: Mutex<Vec<OperationRetentionErasurePlan>>,
        failure: bool,
    }

    #[async_trait]
    impl OperationRetentionErasureExecutor for TestExecutor {
        async fn erase(
            &self,
            plan: Arc<OperationRetentionErasurePlan>,
        ) -> Result<(), OperationRetentionErasureError> {
            self.plans.lock().expect("executor test lock").push(*plan);
            if self.failure {
                Err(OperationRetentionErasureError)
            } else {
                Ok(())
            }
        }
    }

    #[tokio::test]
    async fn identical_policies_have_identical_plans_and_selections() {
        let first = OperationRetentionHostService::plan(policy_input()).unwrap();
        let second = OperationRetentionHostService::plan(policy_input()).unwrap();

        assert_eq!(first, second);
        assert_eq!(
            first.target_category,
            OperationRetentionTargetCategory::ReviewedOperationReferencedPayloads
        );
        assert_eq!(
            first.target_shape,
            OperationRetentionTargetShape::HostHeldPayloadReferences
        );
    }

    #[test]
    fn plan_inspection_contains_only_sanitized_shape_fields() {
        let plan = OperationRetentionHostService::plan(policy_input()).unwrap();
        let inspection = serde_json::to_value(plan).unwrap();

        assert_eq!(
            inspection,
            json!({
                "target_category": "ReviewedOperationReferencedPayloads",
                "window_origin_kind": "PersistedReviewTime",
                "window_origin_millis": 42,
                "window_endpoint_millis": 1_042,
                "target_shape": "HostHeldPayloadReferences"
            })
        );
    }

    #[tokio::test]
    async fn invalid_policy_produces_no_plan_or_executor_call() {
        let executor = Arc::new(TestExecutor::default());
        let mut invalid = policy_input();
        invalid.action = None;

        let error = OperationRetentionHostService::new()
            .erase(invalid, executor.clone())
            .await
            .expect_err("invalid policy must fail");

        assert!(matches!(
            error,
            OperationRetentionHostError::InvalidPolicy(OperationRetentionError::MissingAction)
        ));
        assert!(executor.plans.lock().expect("test lock").is_empty());
    }

    #[tokio::test]
    async fn executor_failure_is_returned_once_without_retry() {
        let executor = Arc::new(TestExecutor {
            plans: Mutex::new(Vec::new()),
            failure: true,
        });

        let error = OperationRetentionHostService::new()
            .erase(policy_input(), executor.clone())
            .await
            .expect_err("injected failure must propagate");

        assert!(matches!(error, OperationRetentionHostError::ErasureFailed));
        assert_eq!(executor.plans.lock().expect("test lock").len(), 1);
    }
}
