// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Launch presets for the ACP agents this phase supports.
//!
//! A preset is only a command line: it carries no credential handling and no configuration of its
//! own. Authentication stays where it belongs — inside the agent, against the profile directory the
//! engine isolates for it (spec §5 items 2-4). That is also why every preset goes through `npx`:
//! no global install is required on the host, and the version in the profile is explicit.

use std::path::Path;
use std::sync::Arc;

use crate::contracts::errors::AgentError;
use crate::contracts::ports::PermissionHandler;

use super::AcpEngine;
use super::config::AcpEngineConfig;

/// How to start one well-known ACP agent.
#[derive(Debug, Clone, Copy)]
pub struct AcpPreset {
    /// Engine id, in the `<kind>:<name>` form from RFC 0012 §3.1.
    pub engine_id: &'static str,
    /// Executable to launch.
    pub command: &'static str,
    /// Arguments for that executable.
    pub args: &'static [&'static str],
}

impl AcpPreset {
    /// Builds the engine for this preset.
    ///
    /// `data_dir` roots the per-agent profile, so two agents never share a `HOME` and therefore
    /// never share credentials or session state.
    pub fn engine(
        &self,
        data_dir: &Path,
        permission: Arc<dyn PermissionHandler>,
    ) -> Result<AcpEngine, AgentError> {
        let config = AcpEngineConfig::new(self.command, data_dir).args(self.args.iter().copied());
        AcpEngine::new(self.engine_id, config, permission)
    }
}

/// Claude Code through the official ACP bridge.
///
/// The bridge was published as `@zed-industries/claude-code-acp` and renamed to
/// `@agentclientprotocol/claude-agent-acp`; the old name still resolves but is deprecated, so the
/// preset follows the new one.
pub const CLAUDE_CODE: AcpPreset = AcpPreset {
    engine_id: "acp:claude-code",
    command: "npx",
    args: &["-y", "@agentclientprotocol/claude-agent-acp"],
};

/// Codex CLI through its ACP bridge.
pub const CODEX: AcpPreset = AcpPreset {
    engine_id: "acp:codex",
    command: "npx",
    args: &["-y", "@agentclientprotocol/codex-acp"],
};

/// Every preset this phase offers, in registration order.
pub const PRESETS: &[AcpPreset] = &[CLAUDE_CODE, CODEX];
