// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! At-least-once Outbox delivery. This Phase 4 MVP ships an in-process consumer; a real
//! cross-process consumer must stay idempotent on `event_id` (spec §11.3).

use crate::contracts::errors::StorageError;
use crate::contracts::ports::OutboxRepository;

/// Delivers every pending outbox message once per call.
pub struct OutboxPublisher {
    repository: std::sync::Arc<dyn OutboxRepository>,
}

impl OutboxPublisher {
    /// Builds the publisher over an outbox adapter.
    pub fn new(repository: std::sync::Arc<dyn OutboxRepository>) -> Self {
        Self { repository }
    }

    /// Publishes one batch of pending messages and marks them published.
    pub async fn publish_pending(&self) -> Result<usize, StorageError> {
        let pending = self.repository.pending().await?;
        for message in &pending {
            self.repository
                .mark_published(&message.event_id, message.created_at_millis)
                .await?;
        }
        Ok(pending.len())
    }
}
