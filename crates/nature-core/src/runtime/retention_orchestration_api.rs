// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Trusted-host API boundary for retention orchestration (spec Phase 14).

use crate::contracts::models::RetentionExecutionAttemptId;
use crate::contracts::ports::{
    RetentionExecutionResultInput, RetentionOrchestrationStatus,
    RetentionOrchestrationSubmissionDecision,
};
use crate::runtime::retention_orchestration_host::{
    RetentionOrchestrationHostError, RetentionOrchestrationHostService,
};

/// Authorization context supplied by the trusted host after authentication.
///
/// The context carries no credentials. The host is responsible for producing it only after
/// authenticating the caller and authorizing retention orchestration access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrustedHostAuthorization {
    authorized: bool,
}

impl TrustedHostAuthorization {
    /// Creates an authorization context.
    ///
    /// Hosts pass `true` only after authentication and authorization have succeeded.
    pub fn new(authorized: bool) -> Self {
        Self { authorized }
    }

    fn require(&self) -> Result<(), RetentionOrchestrationApiError> {
        if self.authorized {
            Ok(())
        } else {
            Err(RetentionOrchestrationApiError::Unauthorized)
        }
    }
}

/// Authorization-checked API over the Phase 12 orchestration service.
#[derive(Clone)]
pub struct RetentionOrchestrationApi {
    service: RetentionOrchestrationHostService,
}

impl RetentionOrchestrationApi {
    /// Creates the API boundary over the already assembled host service.
    pub fn new(service: RetentionOrchestrationHostService) -> Self {
        Self { service }
    }

    /// Returns a read-only status projection after authorization.
    pub async fn status(
        &self,
        authorization: &TrustedHostAuthorization,
        attempt_id: &RetentionExecutionAttemptId,
    ) -> Result<Option<RetentionOrchestrationStatus>, RetentionOrchestrationApiError> {
        authorization.require()?;
        self.service
            .status(attempt_id)
            .await
            .map_err(RetentionOrchestrationApiError::Orchestration)
    }

    /// Submits one explicit outcome after authorization.
    pub async fn submit(
        &self,
        authorization: &TrustedHostAuthorization,
        outcome: RetentionExecutionResultInput,
    ) -> Result<RetentionOrchestrationSubmissionDecision, RetentionOrchestrationApiError> {
        authorization.require()?;
        self.service
            .submit(outcome)
            .await
            .map_err(RetentionOrchestrationApiError::Orchestration)
    }
}

/// Errors returned by the Phase 14 trusted-host API boundary.
#[derive(Debug, thiserror::Error)]
pub enum RetentionOrchestrationApiError {
    /// The host did not provide an authorized request context.
    #[error("retention orchestration request is unauthorized")]
    Unauthorized,
    /// The underlying orchestration service rejected the request.
    #[error(transparent)]
    Orchestration(#[from] RetentionOrchestrationHostError),
}

impl std::fmt::Debug for RetentionOrchestrationApi {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RetentionOrchestrationApi")
            .finish_non_exhaustive()
    }
}
