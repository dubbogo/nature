// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Axum health protocol boundary.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::contracts::ports::{ServiceHealth, TaskManagement};

/// Creates the `/healthz` and `/readyz` routes.
///
/// `/healthz` proves the process can execute a route. `/readyz` delegates to the runtime health
/// Port, so a storage failure cannot masquerade as readiness.
pub fn health_router(health: Arc<dyn ServiceHealth>) -> Router {
    Router::new()
        .route("/healthz", get(live))
        .route("/readyz", get(ready))
        .with_state(health)
}

/// Combines Task routes and health routes into one service router.
pub fn service_router(
    task_manager: Arc<dyn TaskManagement>,
    health: Arc<dyn ServiceHealth>,
) -> Router {
    crate::adapters::http::task_router(task_manager).merge(health_router(health))
}

async fn live() -> &'static str {
    "ok"
}

#[derive(Serialize)]
struct ReadyResponse {
    ready: bool,
}

async fn ready(State(health): State<Arc<dyn ServiceHealth>>) -> Response {
    match health.ready().await {
        Ok(()) => (StatusCode::OK, Json(ReadyResponse { ready: true })).into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ReadyResponse { ready: false }),
        )
            .into_response(),
    }
}
