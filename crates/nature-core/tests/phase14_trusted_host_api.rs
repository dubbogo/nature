// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 14 trusted-host API acceptance tests (spec section 17.14).

use std::sync::{Arc, Mutex};

use nature_core::contracts::errors::StorageError;
use nature_core::contracts::models::{RetentionExecutionAttemptId, RetentionExecutionOutcome};
use nature_core::contracts::ports::{
    RetentionExecutionResultInput, RetentionOrchestrationOutcomeRepository,
    RetentionOrchestrationRepository, RetentionOrchestrationRequest,
    RetentionOrchestrationReservationDecision, RetentionOrchestrationState,
    RetentionOrchestrationStatus, RetentionOrchestrationSubmissionDecision,
};
use nature_core::runtime::retention_orchestration_api::{
    RetentionOrchestrationApi, RetentionOrchestrationApiError, TrustedHostAuthorization,
};
use nature_core::runtime::retention_orchestration_host::RetentionOrchestrationHostService;

#[derive(Default)]
struct NoopReservationRepository;

#[async_trait::async_trait]
impl RetentionOrchestrationRepository for NoopReservationRepository {
    async fn reserve(
        &self,
        _request: RetentionOrchestrationRequest,
    ) -> Result<RetentionOrchestrationReservationDecision, StorageError> {
        Ok(RetentionOrchestrationReservationDecision::Granted)
    }
}

#[derive(Default)]
struct RecordingOutcomeRepository {
    submissions: Mutex<Vec<RetentionExecutionResultInput>>,
    status_calls: Mutex<Vec<RetentionExecutionAttemptId>>,
    status_output: Option<RetentionOrchestrationStatus>,
}

#[async_trait::async_trait]
impl RetentionOrchestrationOutcomeRepository for RecordingOutcomeRepository {
    async fn submit(
        &self,
        outcome: RetentionExecutionResultInput,
    ) -> Result<RetentionOrchestrationSubmissionDecision, StorageError> {
        self.submissions.lock().expect("submit lock").push(outcome);
        Ok(RetentionOrchestrationSubmissionDecision::AlreadyCompleted {
            outcome: RetentionExecutionOutcome::Unknown,
        })
    }

    async fn status(
        &self,
        attempt_id: &RetentionExecutionAttemptId,
    ) -> Result<Option<RetentionOrchestrationStatus>, StorageError> {
        self.status_calls
            .lock()
            .expect("status lock")
            .push(attempt_id.clone());
        Ok(self
            .status_output
            .clone()
            .filter(|status| &status.attempt_id == attempt_id))
    }
}

fn attempt_id() -> RetentionExecutionAttemptId {
    RetentionExecutionAttemptId::new("attempt")
}

fn result_input() -> RetentionExecutionResultInput {
    RetentionExecutionResultInput {
        attempt_id: attempt_id(),
        sanitized_plan: "HostHeldPayloadReferences".to_owned(),
        target_selection_digest: "target-digest".to_owned(),
        completed_at_millis: 42,
        outcome: Some(RetentionExecutionOutcome::Succeeded),
        failure_reason: None,
    }
}

fn api(
    repository: RecordingOutcomeRepository,
) -> (RetentionOrchestrationApi, Arc<RecordingOutcomeRepository>) {
    let repository = Arc::new(repository);
    let service = RetentionOrchestrationHostService::new(
        Arc::new(NoopReservationRepository),
        repository.clone(),
    );
    (RetentionOrchestrationApi::new(service), repository)
}

#[tokio::test]
async fn unauthorized_status_never_reaches_the_repository() {
    let (api, repository) = api(RecordingOutcomeRepository::default());

    let error = api
        .status(&TrustedHostAuthorization::new(false), &attempt_id())
        .await
        .expect_err("unauthorized status");

    assert!(matches!(
        error,
        RetentionOrchestrationApiError::Unauthorized
    ));
    assert!(
        repository
            .status_calls
            .lock()
            .expect("status lock")
            .is_empty()
    );
}

#[tokio::test]
async fn unauthorized_submit_never_reaches_the_repository() {
    let (api, repository) = api(RecordingOutcomeRepository::default());

    let error = api
        .submit(&TrustedHostAuthorization::new(false), result_input())
        .await
        .expect_err("unauthorized submit");

    assert!(matches!(
        error,
        RetentionOrchestrationApiError::Unauthorized
    ));
    assert!(
        repository
            .submissions
            .lock()
            .expect("submit lock")
            .is_empty()
    );
}

#[tokio::test]
async fn authorized_status_is_read_only() {
    let (api, repository) = api(RecordingOutcomeRepository {
        submissions: Mutex::new(Vec::new()),
        status_calls: Mutex::new(Vec::new()),
        status_output: Some(RetentionOrchestrationStatus {
            attempt_id: attempt_id(),
            state: RetentionOrchestrationState::Unknown,
            outcome: Some(RetentionExecutionOutcome::Unknown),
        }),
    });

    let status = api
        .status(&TrustedHostAuthorization::new(true), &attempt_id())
        .await
        .expect("authorized status");

    assert!(status.is_some());
    assert_eq!(
        repository.status_calls.lock().expect("status lock").len(),
        1
    );
    assert!(
        repository
            .submissions
            .lock()
            .expect("submit lock")
            .is_empty()
    );
}

#[tokio::test]
async fn authorized_submit_preserves_first_outcome_semantics() {
    let (api, repository) = api(RecordingOutcomeRepository::default());

    let decision = api
        .submit(&TrustedHostAuthorization::new(true), result_input())
        .await
        .expect("authorized submit");

    assert_eq!(
        decision,
        RetentionOrchestrationSubmissionDecision::AlreadyCompleted {
            outcome: RetentionExecutionOutcome::Unknown
        }
    );
    assert_eq!(repository.submissions.lock().expect("submit lock").len(), 1);
}
