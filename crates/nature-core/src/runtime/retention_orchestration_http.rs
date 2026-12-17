// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Axum transport for the Phase 14 trusted-host retention orchestration API.

use std::sync::Arc;

use super::retention_orchestration_api::{RetentionOrchestrationApi, TrustedHostAuthorization};
use crate::contracts::models::{RetentionExecutionAttemptId, RetentionExecutionOutcome};
use crate::contracts::ports::{
    RetentionExecutionResultInput, RetentionOrchestrationState,
    RetentionOrchestrationSubmissionDecision,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Protocol version of the trusted-host retention orchestration HTTP API.
pub const RETENTION_ORCHESTRATION_API_VERSION: &str = "1";

/// Machine-readable JSON Schema for the trusted-host retention orchestration API.
pub const RETENTION_ORCHESTRATION_API_SCHEMA: &str = r#"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "Nature Trusted Host Retention Orchestration API",
  "type": "object",
  "properties": {
    "api_version": {"const": "1"},
    "attempt_id": {"type": "string", "pattern": "^[A-Za-z0-9][A-Za-z0-9._-]{0,254}$"},
    "sanitized_plan": {"type": "string", "minLength": 1, "maxLength": 4096},
    "target_selection_digest": {"type": "string", "minLength": 1, "maxLength": 512},
    "completed_at_millis": {"type": "integer", "minimum": 1},
    "outcome": {"enum": ["Succeeded", "Failed", "Unknown"]},
    "failure_reason": {"type": ["string", "null"], "minLength": 1, "maxLength": 4096},
    "state": {"enum": ["Reserved", "Completed", "Unknown"]},
    "decision": {"enum": ["Recorded", "AlreadyCompleted"]},
    "error": {"enum": ["unauthorized", "invalid_json", "invalid_request", "not_found", "binding_conflict", "service_unavailable"]}
  },
  "$defs": {
    "outcome_request": {
      "required": ["attempt_id", "sanitized_plan", "target_selection_digest", "completed_at_millis", "outcome"],
      "allOf": [
        {"if": {"properties": {"outcome": {"const": "Failed"}}}, "then": {"required": ["failure_reason"]}},
        {"if": {"properties": {"outcome": {"const": "Succeeded"}}}, "then": {"properties": {"failure_reason": {"const": null}}}},
        {"if": {"properties": {"outcome": {"const": "Unknown"}}}, "then": {"properties": {"failure_reason": {"const": null}}}}
      ]
    },
    "status_response": {"required": ["attempt_id", "state"]},
    "submission_response": {"required": ["decision", "outcome"]},
    "error_response": {"required": ["error"]}
  }
}"#;

/// Authorization state supplied by the trusted host.
///
/// The HTTP transport never parses credentials. The host converts its own authorization result
/// into this state before routes call the Phase 14 API.
#[derive(Clone, Copy)]
pub enum TrustedHostAuthorizationExtractor {
    /// Authentication and authorization succeeded.
    Authorized,
    /// Authentication or authorization failed.
    Unauthorized,
}

/// Request body for an explicit outcome submission.
#[derive(Debug, Deserialize)]
pub struct RetentionOutcomeRequestDto {
    /// Stable execution attempt identifier.
    pub attempt_id: String,
    /// Host-held sanitized plan reference.
    pub sanitized_plan: String,
    /// Sanitized target-selection digest.
    pub target_selection_digest: String,
    /// Host clock time in epoch milliseconds.
    pub completed_at_millis: u64,
    /// Explicit host outcome.
    pub outcome: String,
    /// Sanitized failure evidence reference for `Failed`.
    pub failure_reason: Option<String>,
}

/// Stable protocol error body.
#[derive(Debug, Serialize)]
pub struct RetentionOrchestrationErrorResponseDto {
    /// Stable machine-readable error code.
    pub error: &'static str,
}

/// Versioned schema response.
#[derive(Debug, Serialize)]
pub struct RetentionOrchestrationSchemaResponseDto {
    /// API protocol version.
    pub api_version: &'static str,
    /// JSON Schema document.
    pub schema: serde_json::Value,
}

/// Creates the trusted-host retention orchestration routes.
pub fn router(
    authorization: TrustedHostAuthorizationExtractor,
    api: RetentionOrchestrationApi,
) -> axum::Router {
    let state = Arc::new((authorization, api));
    axum::Router::new()
        .route(
            "/api/trusted-host/retention-orchestration/{attempt_id}/status",
            axum::routing::get(status),
        )
        .route(
            "/api/trusted-host/retention-orchestration/outcomes",
            axum::routing::post(submit),
        )
        .route(
            "/api/schema/trusted-host/retention-orchestration",
            axum::routing::get(schema),
        )
        .with_state(state)
}

async fn schema() -> axum::Json<RetentionOrchestrationSchemaResponseDto> {
    axum::Json(RetentionOrchestrationSchemaResponseDto {
        api_version: RETENTION_ORCHESTRATION_API_VERSION,
        schema: serde_json::from_str(RETENTION_ORCHESTRATION_API_SCHEMA)
            .expect("retention orchestration schema is valid JSON"),
    })
}

async fn status(
    axum::extract::State(state): axum::extract::State<TransportState>,
    axum::extract::Path(attempt_id): axum::extract::Path<String>,
) -> Result<axum::Json<serde_json::Value>, RetentionHttpError> {
    let authorization = require_authorized(state.0)?;
    let attempt_id = RetentionExecutionAttemptId::new(attempt_id);
    let status = state
        .1
        .status(&authorization, &attempt_id)
        .await
        .map_err(RetentionHttpError::from_api)?;
    match status {
        Some(status) => Ok(axum::Json(json!({
            "attempt_id": status.attempt_id.as_str(),
            "state": state_name(status.state),
            "outcome": status.outcome.map(|outcome| outcome.as_str()),
        }))),
        None => Err(RetentionHttpError::not_found()),
    }
}

async fn submit(
    axum::extract::State(state): axum::extract::State<TransportState>,
    extraction: Result<
        axum::Json<RetentionOutcomeRequestDto>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Result<(axum::http::StatusCode, axum::Json<serde_json::Value>), RetentionHttpError> {
    let axum::Json(request) = extraction.map_err(RetentionHttpError::from)?;
    let authorization = require_authorized(state.0)?;
    let outcome = parse_outcome(&request)?;
    let input = RetentionExecutionResultInput {
        attempt_id: RetentionExecutionAttemptId::new(request.attempt_id),
        sanitized_plan: request.sanitized_plan,
        target_selection_digest: request.target_selection_digest,
        completed_at_millis: request.completed_at_millis,
        outcome: Some(outcome),
        failure_reason: request.failure_reason,
    };
    let decision = state
        .1
        .submit(&authorization, input)
        .await
        .map_err(RetentionHttpError::from_api)?;
    let (decision_name, outcome) = match decision {
        RetentionOrchestrationSubmissionDecision::Recorded => ("Recorded", outcome),
        RetentionOrchestrationSubmissionDecision::AlreadyCompleted { outcome } => {
            ("AlreadyCompleted", outcome)
        }
    };
    Ok((
        axum::http::StatusCode::CREATED,
        axum::Json(json!({"decision": decision_name, "outcome": outcome.as_str()})),
    ))
}

type TransportState = Arc<(TrustedHostAuthorizationExtractor, RetentionOrchestrationApi)>;

fn require_authorized(
    extractor: TrustedHostAuthorizationExtractor,
) -> Result<TrustedHostAuthorization, RetentionHttpError> {
    match extractor {
        TrustedHostAuthorizationExtractor::Authorized => Ok(TrustedHostAuthorization::authorized()),
        TrustedHostAuthorizationExtractor::Unauthorized => Err(RetentionHttpError::unauthorized()),
    }
}

fn parse_outcome(
    request: &RetentionOutcomeRequestDto,
) -> Result<RetentionExecutionOutcome, RetentionHttpError> {
    let outcome = match request.outcome.as_str() {
        "Succeeded" => RetentionExecutionOutcome::Succeeded,
        "Failed" => RetentionExecutionOutcome::Failed,
        "Unknown" => RetentionExecutionOutcome::Unknown,
        _ => return Err(RetentionHttpError::invalid_request()),
    };
    match (&request.failure_reason, outcome) {
        (Some(_), RetentionExecutionOutcome::Failed) => Ok(outcome),
        (None, RetentionExecutionOutcome::Failed) => Err(RetentionHttpError::invalid_request()),
        (Some(_), _) => Err(RetentionHttpError::invalid_request()),
        (None, _) => Ok(outcome),
    }
}

fn state_name(state: RetentionOrchestrationState) -> &'static str {
    match state {
        RetentionOrchestrationState::Reserved => "Reserved",
        RetentionOrchestrationState::Completed => "Completed",
        RetentionOrchestrationState::Unknown => "Unknown",
    }
}

#[derive(Debug)]
struct RetentionHttpError {
    status: axum::http::StatusCode,
    body: RetentionOrchestrationErrorResponseDto,
}

impl RetentionHttpError {
    fn unauthorized() -> Self {
        Self {
            status: axum::http::StatusCode::UNAUTHORIZED,
            body: RetentionOrchestrationErrorResponseDto {
                error: "unauthorized",
            },
        }
    }

    fn invalid_request() -> Self {
        Self {
            status: axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            body: RetentionOrchestrationErrorResponseDto {
                error: "invalid_request",
            },
        }
    }

    fn not_found() -> Self {
        Self {
            status: axum::http::StatusCode::NOT_FOUND,
            body: RetentionOrchestrationErrorResponseDto { error: "not_found" },
        }
    }

    fn from_api(error: super::retention_orchestration_api::RetentionOrchestrationApiError) -> Self {
        match error {
            super::retention_orchestration_api::RetentionOrchestrationApiError::Orchestration(
                super::retention_orchestration_host::RetentionOrchestrationHostError::Repository(
                    crate::contracts::errors::StorageError::RetentionBindingConflict,
                ),
            ) => Self {
                status: axum::http::StatusCode::CONFLICT,
                body: RetentionOrchestrationErrorResponseDto {
                    error: "binding_conflict",
                },
            },
            _ => Self {
                status: axum::http::StatusCode::SERVICE_UNAVAILABLE,
                body: RetentionOrchestrationErrorResponseDto {
                    error: "service_unavailable",
                },
            },
        }
    }
}

impl axum::response::IntoResponse for RetentionHttpError {
    fn into_response(self) -> axum::response::Response {
        (self.status, axum::Json(self.body)).into_response()
    }
}

impl From<axum::extract::rejection::JsonRejection> for RetentionHttpError {
    fn from(_: axum::extract::rejection::JsonRejection) -> Self {
        Self {
            status: axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            body: RetentionOrchestrationErrorResponseDto {
                error: "invalid_json",
            },
        }
    }
}

/// Returns the machine-readable trusted-host retention orchestration schema.
pub fn retention_orchestration_api_schema() -> serde_json::Value {
    json!(RetentionOrchestrationSchemaResponseDto {
        api_version: RETENTION_ORCHESTRATION_API_VERSION,
        schema: serde_json::from_str(RETENTION_ORCHESTRATION_API_SCHEMA)
            .expect("retention orchestration schema is valid JSON"),
    })
}
