// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Quiet-gate persistence and crash-safe notice delivery (RFC 0246 sections 5 and 8).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::contracts::errors::StorageError;
use crate::contracts::notices::{
    GateDecision, GateInput, InboxReason, NoticeDeliveryPort, NoticeError, NoticeRepository,
    Urgency,
};
use crate::contracts::signals::{ExternalSignal, SignalSourceId, SignalSourceKind};
use crate::runtime::quiet_gate::{
    QuietGateConfig, accumulate, dedupe_key, directory_topic_path, evaluate, state_after_notice,
    topic_id,
};

/// Sanitized counters for quiet-gate decisions and uncertain delivery operations.
#[derive(Debug, Default)]
pub struct NoticeMetrics {
    decisions: Mutex<BTreeMap<&'static str, u64>>,
    unknown: AtomicU64,
}

impl NoticeMetrics {
    fn record(&self, decision: &GateDecision) {
        let name = match decision {
            GateDecision::Duplicate => "duplicate",
            GateDecision::Inbox { reason } => match reason {
                InboxReason::Cooldown => "cooldown",
                InboxReason::BelowThreshold => "below_threshold",
                InboxReason::NoChannel => "no_channel",
                InboxReason::TooLarge => "too_large",
            },
            GateDecision::Deferred { reason, .. } => match reason {
                crate::contracts::notices::DeferReason::QuietHours => "quiet_hours",
                crate::contracts::notices::DeferReason::DailyQuota => "daily_quota",
            },
            GateDecision::Notice => "notice",
        };
        let mut decisions = self.decisions.lock().expect("notice decision metrics");
        *decisions.entry(name).or_default() += 1;
    }

    pub(crate) fn record_unknown(&self, count: u64) {
        self.unknown.fetch_add(count, Ordering::Relaxed);
    }

    /// Exports only stable decision labels and integer counters.
    pub fn export(&self) -> String {
        let decisions = self.decisions.lock().expect("notice decision metrics");
        let mut lines = decisions
            .iter()
            .map(|(decision, count)| {
                format!("quiet_gate_decisions_total{{decision=\"{decision}\"}} {count}")
            })
            .collect::<Vec<_>>();
        lines.push(format!(
            "notice_operations_unknown_total {}",
            self.unknown.load(Ordering::Relaxed)
        ));
        lines.join("\n")
    }
}

/// Applies the pure quiet gate to every signal after its watcher commit.
pub struct NoticeGate {
    repository: Arc<dyn NoticeRepository>,
    config: QuietGateConfig,
    channel_configured: bool,
    metrics: Arc<NoticeMetrics>,
}

impl std::fmt::Debug for NoticeGate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NoticeGate")
            .field("channel_configured", &self.channel_configured)
            .finish_non_exhaustive()
    }
}

impl NoticeGate {
    /// Validates configuration before any watcher can start.
    pub fn new(
        repository: Arc<dyn NoticeRepository>,
        config: QuietGateConfig,
        channel_configured: bool,
        metrics: Arc<NoticeMetrics>,
    ) -> Result<Self, NoticeError> {
        config.validate()?;
        Ok(Self {
            repository,
            config,
            channel_configured,
            metrics,
        })
    }

    /// Persists at most one non-duplicate outcome for each offered signal.
    pub async fn process(
        &self,
        source_id: &SignalSourceId,
        kind: SignalSourceKind,
        urgency: Urgency,
        signals: &[ExternalSignal],
        now_millis: i64,
        shutdown: &CancellationToken,
    ) -> Result<u64, StorageError> {
        let mut persisted = 0;
        for signal in signals {
            if shutdown.is_cancelled() {
                break;
            }
            let topic_path = match kind {
                SignalSourceKind::Directory => directory_topic_path(&signal.key),
                SignalSourceKind::Feed => "",
            };
            let input = GateInput {
                source_id: source_id.as_str().to_string(),
                signal_key: signal.key.clone(),
                content_digest: signal.content_digest,
                headline: signal.headline.clone(),
                topic_id: topic_id(source_id.as_str(), topic_path)
                    .as_str()
                    .to_string(),
                urgency,
                observed_at_millis: now_millis,
            };
            let dedupe_key = dedupe_key(source_id.as_str(), &signal.key, &signal.content_digest);
            let (state, duplicate) = self
                .repository
                .load_topic_and_duplicate(&input, &dedupe_key)
                .await?;
            if duplicate {
                self.metrics.record(&GateDecision::Duplicate);
                continue;
            }
            let delta = match urgency {
                Urgency::Normal => self.config.normal_delta,
                Urgency::Urgent => self.config.urgent_delta,
            };
            let (accumulated, decision) = match accumulate(&state, delta, &self.config) {
                Ok(accumulated) => {
                    let local_dispatched_count = self
                        .repository
                        .count_local_dispatched(
                            now_millis,
                            self.config.quiet_hours.utc_offset_minutes,
                        )
                        .await?;
                    let decision = evaluate(
                        &accumulated,
                        false,
                        urgency,
                        now_millis,
                        local_dispatched_count,
                        self.channel_configured,
                        &self.config,
                    );
                    (accumulated, decision)
                }
                Err(NoticeError::TooLarge) => (
                    state,
                    GateDecision::Inbox {
                        reason: InboxReason::TooLarge,
                    },
                ),
                Err(NoticeError::InvalidValue { .. }) => {
                    return Err(StorageError::PreconditionFailed {
                        reason: "quiet gate configuration changed after validation".to_string(),
                    });
                }
            };
            let consumes_salience = matches!(
                decision,
                GateDecision::Deferred { .. }
                    | GateDecision::Notice
                    | GateDecision::Inbox {
                        reason: InboxReason::NoChannel
                    }
            );
            let topic_after = if consumes_salience {
                state_after_notice(&accumulated, now_millis)
            } else {
                accumulated
            };
            if self
                .repository
                .apply_gate_decision(&input, &decision, &dedupe_key, now_millis, &topic_after)
                .await?
            {
                self.metrics.record(&decision);
                persisted += 1;
            } else {
                self.metrics.record(&GateDecision::Duplicate);
            }
        }
        Ok(persisted)
    }
}

/// Claims durable notice operations before invoking the external delivery boundary.
pub struct NoticeDispatcher {
    repository: Arc<dyn NoticeRepository>,
    delivery: Arc<dyn NoticeDeliveryPort>,
    metrics: Arc<NoticeMetrics>,
    poll_interval: Duration,
}

impl std::fmt::Debug for NoticeDispatcher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NoticeDispatcher")
            .field("poll_interval", &self.poll_interval)
            .finish_non_exhaustive()
    }
}

impl NoticeDispatcher {
    /// Builds a dispatcher; production Phase 20 does not assemble one without a channel.
    pub fn new(
        repository: Arc<dyn NoticeRepository>,
        delivery: Arc<dyn NoticeDeliveryPort>,
        metrics: Arc<NoticeMetrics>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            repository,
            delivery,
            metrics,
            poll_interval,
        }
    }

    /// Reconciles in-flight work before any new delivery claim.
    pub async fn reconcile(&self, now_millis: i64) -> Result<u64, StorageError> {
        let recovered = self.repository.reconcile_executing(now_millis).await?;
        self.metrics.record_unknown(recovered);
        Ok(recovered)
    }

    /// Performs at most one complete delivery attempt.
    pub async fn dispatch_once(
        &self,
        now_millis: i64,
        shutdown: &CancellationToken,
    ) -> Result<bool, StorageError> {
        if shutdown.is_cancelled() {
            return Ok(false);
        }
        let Some(operation) = self.repository.claim_due_notice(now_millis).await? else {
            return Ok(false);
        };
        let delivery = self.delivery.deliver(&operation.intent_id);
        tokio::pin!(delivery);
        let outcome = tokio::select! {
            biased;
            _ = shutdown.cancelled() => None,
            outcome = &mut delivery => Some(outcome),
        };
        match outcome {
            Some(Ok(succeeded)) => {
                self.repository
                    .complete_notice(&operation.operation_id, succeeded, now_millis)
                    .await?;
            }
            Some(Err(_)) | None => {
                self.repository
                    .mark_unknown(
                        &operation.operation_id,
                        now_millis,
                        "delivery outcome uncertain",
                    )
                    .await?;
                self.metrics.record_unknown(1);
            }
        }
        Ok(true)
    }

    /// Runs recovery and delivery until cancellation, with no executing operation left after a
    /// normal cancellation race has been recorded.
    pub async fn run(
        self: Arc<Self>,
        now_millis: Arc<dyn Fn() -> i64 + Send + Sync>,
        shutdown: CancellationToken,
    ) {
        if let Err(error) = self.reconcile(now_millis()).await {
            Self::log_storage_error("notice recovery failed", &error);
            return;
        }
        loop {
            if shutdown.is_cancelled() {
                break;
            }
            match self.dispatch_once(now_millis(), &shutdown).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => Self::log_storage_error("notice dispatch failed", &error),
            }
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => break,
                _ = tokio::time::sleep(self.poll_interval) => {}
            }
        }
    }

    fn log_storage_error(message: &'static str, error: &StorageError) {
        let error_class = match error {
            StorageError::Unavailable { .. } => "unavailable",
            StorageError::Conflict { .. } => "conflict",
            StorageError::NotFound { .. } => "not_found",
            StorageError::Corrupt { .. } => "corrupt",
            StorageError::PreconditionFailed { .. } => "precondition_failed",
            StorageError::RetentionBindingConflict => "binding_conflict",
            StorageError::OperationReviewRejected { .. } => "review_rejected",
        };
        tracing::warn!(error_class, "{message}");
    }
}
