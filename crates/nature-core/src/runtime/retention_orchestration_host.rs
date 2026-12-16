// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Trusted-host retention orchestration service (spec Phase 12).

use std::sync::Arc;

use crate::contracts::errors::{OperationRetentionError, StorageError};
use crate::contracts::ports::{
    RetentionOrchestrationRepository, RetentionOrchestrationRequest,
    RetentionOrchestrationReservationDecision,
};

/// Maps a trusted-host request into the durable reservation boundary.
///
/// Authentication, authorization, target selection and irreversible deletion remain host
/// responsibilities. This service validates the request, delegates exactly once to the host
/// repository, and never retries repository failures.
#[derive(Clone)]
pub struct RetentionOrchestrationHostService {
    repository: Arc<dyn RetentionOrchestrationRepository>,
}

impl RetentionOrchestrationHostService {
    /// Creates a service over the assembled host repository.
    pub fn new(repository: Arc<dyn RetentionOrchestrationRepository>) -> Self {
        Self { repository }
    }

    /// Requests durable execution authority after domain validation.
    pub async fn reserve(
        &self,
        request: RetentionOrchestrationRequest,
    ) -> Result<RetentionOrchestrationReservationDecision, RetentionOrchestrationHostError> {
        request.validate()?;
        self.repository
            .reserve(request)
            .await
            .map_err(RetentionOrchestrationHostError::Repository)
    }
}

/// Errors returned by the Phase 12 orchestration service.
#[derive(Debug, thiserror::Error)]
pub enum RetentionOrchestrationHostError {
    /// The trusted host supplied an invalid request.
    #[error(transparent)]
    InvalidRequest(#[from] OperationRetentionError),
    /// The host repository rejected the reservation; no execution authority is granted.
    #[error(transparent)]
    Repository(#[from] StorageError),
}

impl std::fmt::Debug for RetentionOrchestrationHostService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RetentionOrchestrationHostService")
            .finish_non_exhaustive()
    }
}
