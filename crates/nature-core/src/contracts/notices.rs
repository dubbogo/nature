// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 20 notice contracts (RFC 0246, spec section 16 Phase 20).
//!
//! Notice delivery is a side effect. A dispatcher must persist the in-flight operation before
//! calling [`NoticeDeliveryPort`], and no Phase 20 channel adapter is assembled by default.

use async_trait::async_trait;

/// Urgency configured on a signal source; it is never inferred from content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    /// Normal notices are throttled by every quiet gate.
    Normal,
    /// Urgent notices bypass cooldown, threshold, quiet hours and the daily quota.
    Urgent,
}

impl NoticeError {
    /// Field name for configuration boundary mapping.
    pub fn field(&self) -> &'static str {
        match self {
            Self::InvalidValue { field, .. } => field,
            Self::TooLarge => "effective_delta",
        }
    }

    /// Non-sensitive reason for configuration boundary mapping.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::InvalidValue { reason, .. } => reason,
            Self::TooLarge => "value is too large",
        }
    }
}

impl Urgency {
    /// Stable database spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Urgent => "urgent",
        }
    }
}

/// Stable identity of a topic derived from a signal source and its parent path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicId(String);

impl TopicId {
    /// Creates `"{source_id}/{topic_path}"`.
    pub fn new(source_id: &str, topic_path: &str) -> Self {
        Self(format!("{source_id}/{topic_path}"))
    }

    /// The identifier as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Persisted quiet-gate accumulation for one topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicState {
    /// Current accumulated salience.
    pub salience: u32,
    /// Number of user-initiated ignores applied to this topic.
    pub ignore_count: u32,
    /// Epoch milliseconds of the last accepted notice, if any.
    pub last_notice_at_millis: Option<i64>,
}

/// Reason a signal stayed as a user-visible Inbox fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxReason {
    /// A non-urgent notice is still inside the topic cooldown.
    Cooldown,
    /// The accumulated salience is below the configured threshold.
    BelowThreshold,
    /// Every gate passed, but no delivery channel is configured.
    NoChannel,
    /// A numeric overflow made the effective increment unsafe to apply.
    TooLarge,
}

/// Reason an accepted Intent is deferred instead of delivered now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferReason {
    /// The current local time is inside quiet hours.
    QuietHours,
    /// The normal-notice daily quota is exhausted.
    DailyQuota,
}

/// The one deterministic outcome of evaluating a new signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    /// The signal identity was already processed.
    Duplicate,
    /// Persist a user-visible Inbox fact; do not deliver.
    Inbox {
        /// Why delivery was not attempted.
        reason: InboxReason,
    },
    /// Persist a deferred Intent with an explicit local delivery boundary.
    Deferred {
        /// Why delivery was deferred.
        reason: DeferReason,
        /// Epoch millis after which delivery becomes eligible.
        deliver_after_millis: i64,
    },
    /// All gates passed; the dispatcher may create a notice Intent.
    Notice,
}

/// Errors defined by the notice domain.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoticeError {
    /// A value is outside its RFC 0246 domain.
    #[error("invalid notice value {field}: {reason}")]
    InvalidValue {
        /// Field that failed validation.
        field: &'static str,
        /// Non-sensitive failure class.
        reason: &'static str,
    },
    /// Effective-salience accumulation would overflow and is rejected fail-closed.
    #[error("notice salience value is too large")]
    TooLarge,
}

/// Delivery boundary for a fully queued notice Intent.
///
/// Enforcement point: callers must win and commit the conditional `Pending` to `Executing`
/// transition before this method is invoked. An uncertain transport result must remain unknown;
/// it must never be automatically classified as success or retried.
#[async_trait]
pub trait NoticeDeliveryPort: Send + Sync {
    /// Delivers one already persisted Intent and returns a transport-level outcome.
    async fn deliver(&self, intent_id: &str) -> Result<bool, NoticeError>;
}
