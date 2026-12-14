// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Engine routing policy: which Engine serves which Lane (spec §2.2).
//!
//! These types carry configuration only; they hold no Engine handles and do no IO, so both the
//! configuration loader and the router adapter can depend on them without inverting the layering
//! (`bootstrap` may name `kernel`, `adapters` may name `kernel`).
//!
//! Whether an id is actually registered is **not** decided here: that is a runtime fact and the
//! router reports it as an error. Rejecting unknown ids at configuration time would require the
//! loader to know the registry, which is exactly the coupling this module avoids.

use crate::contracts::models::Lane;

/// Engine id per Lane, as configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineRouting {
    chat: String,
    task: String,
}

impl EngineRouting {
    /// Builds the routing table from the configured ids.
    pub fn new(chat: impl Into<String>, task: impl Into<String>) -> Self {
        Self {
            chat: chat.into(),
            task: task.into(),
        }
    }

    /// Engine id serving `lane`.
    pub fn for_lane(&self, lane: Lane) -> &str {
        match lane {
            Lane::Chat => &self.chat,
            Lane::Task => &self.task,
        }
    }

    /// Engine id configured for the Chat Lane.
    pub fn chat(&self) -> &str {
        &self.chat
    }

    /// Engine id configured for the Task Lane.
    pub fn task(&self) -> &str {
        &self.task
    }
}

impl Default for EngineRouting {
    /// Defaults from spec §2.2: chat goes straight to a model, tasks go to an external Agent.
    fn default() -> Self {
        Self::new(llm_engine_id("openai"), "acp:claude-code")
    }
}

/// Engine id under which a model-provider dialect is registered (spec §2.2).
///
/// The id names the dialect, not the vendor: a "compatible" endpoint must not answer to the OpenAI
/// id. The default routing target and the registration both resolve through this function, so a
/// configured provider cannot end up on a Lane nobody serves.
pub fn llm_engine_id(dialect: &str) -> &'static str {
    if dialect.trim().eq_ignore_ascii_case("openai-compatible") {
        "llm:openai-compatible"
    } else {
        "llm:openai"
    }
}

/// Substitute Engine per Lane, used only when the preferred one cannot be reached.
///
/// Each Lane carries an `Option`, so "fallback enabled but no target configured" cannot be
/// expressed. `None` for a Lane means the spec default: fail, never substitute.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FallbackPolicy {
    chat: Option<String>,
    task: Option<String>,
}

impl FallbackPolicy {
    /// Builds a policy from per-Lane targets; `None` disables fallback for that Lane.
    pub fn new(chat: Option<String>, task: Option<String>) -> Self {
        Self { chat, task }
    }

    /// Substitute Engine for `lane`, or `None` when fallback is disabled for it.
    pub fn target(&self, lane: Lane) -> Option<&str> {
        match lane {
            Lane::Chat => self.chat.as_deref(),
            Lane::Task => self.task.as_deref(),
        }
    }

    /// Substitute Engine configured for the Chat Lane.
    pub fn chat(&self) -> Option<&str> {
        self.chat.as_deref()
    }

    /// Substitute Engine configured for the Task Lane.
    pub fn task(&self) -> Option<&str> {
        self.task.as_deref()
    }

    /// Whether no Lane allows a substitute.
    pub fn is_disabled(&self) -> bool {
        self.chat.is_none() && self.task.is_none()
    }
}
