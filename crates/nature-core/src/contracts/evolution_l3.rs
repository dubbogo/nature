// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! L3 core-change Ports (RFC 0268 section 4).
//!
//! The runtime L3 pipeline orchestrates the ledger, a Worktree Port and a gate runner; Git,
//! the file system and `cargo` stay behind these Ports in the adapter layer (spec §3.2
//! dependency direction). Nothing here can reach the default branch: the Worktree Port only
//! ever operates on `evolution/<request_id>` and on the Worktree checked out from it.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

/// Branch prefix of every L3 Worktree; the request id completes the name.
pub const L3_BRANCH_PREFIX: &str = "evolution/";

/// Tool name of the Operation the approval ticket authorizes: recording `Applied`.
pub const L3_OPERATION_TOOL: &str = "evolution_l3_apply";

/// Path prefixes that stay forbidden for L3 even when configured (RFC 0268 section 4).
///
/// The Supervisor crate is reserved for Phase 22; the archcheck fixtures pin the Phase 21
/// gate phase and must not be rewritten by the process they gate.
pub const FORBIDDEN_L3_PATHS: [&str; 7] = [
    "crates/nature-supervisor",
    "tools/archcheck/tests/fixtures/v55_",
    "tools/archcheck/tests/fixtures/v56_",
    "tools/archcheck/tests/fixtures/v57_",
    "tools/archcheck/tests/fixtures/v58_",
    "tools/archcheck/tests/fixtures/v59_",
    "tools/archcheck/tests/fixtures/v6",
];

/// Whether `path` is a Supervisor path, sits inside one, or covers one.
///
/// Paths are compared component by component on both platforms (separators and letter case
/// carry no meaning), so `crates/nature-supervisor-tools` is not a Supervisor path while
/// `crates\Nature-Supervisor\src` is. The last component of the entry matches the candidate's
/// component when both are equal, when the entry ends in `_` and is a prefix of it (`v55_`
/// for `v55_phase21_allowlist`), or when the candidate continues with a `_`-separated part
/// (`v6` for `v61_phase22`); `v54_x` therefore stays allowed. A configured prefix is forbidden
/// when it covers a Supervisor path or sits inside one.
pub fn covers_forbidden_l3_path(path: &str) -> bool {
    let normalized = normalize_repo_path(path);
    let components: Vec<&str> = normalized
        .split('/')
        .filter(|component| !component.is_empty())
        .collect();
    FORBIDDEN_L3_PATHS.iter().any(|forbidden| {
        let forbidden: Vec<&str> = forbidden.split('/').collect();
        has_component_prefix(&components, &forbidden)
            || has_component_prefix(&forbidden, &components)
    })
}

/// Whether `candidate` starts with `prefix`, component by component. The last prefix
/// component matches exactly, as a prefix when it ends in `_`, or when the candidate's
/// component continues with a `_`-separated part.
fn has_component_prefix(candidate: &[&str], prefix: &[&str]) -> bool {
    let Some((last, head)) = prefix.split_last() else {
        return false;
    };
    let Some(component) = candidate.get(head.len()) else {
        return false;
    };
    let matches_last = component == last
        || (last.ends_with('_') && component.starts_with(last))
        || component
            .strip_prefix(last)
            .is_some_and(|rest| rest.contains('_'));
    candidate.len() >= prefix.len() && candidate[..head.len()] == *head && matches_last
}

/// Normalizes a repository-relative path for lexical comparison: `/` separators, no
/// trailing separator, lowercase.
fn normalize_repo_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_matches('/')
        .to_ascii_lowercase()
}

/// Outcome of the L3 path policy for one touched path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathPolicyVerdict {
    /// The path matches one allowed prefix and no forbidden one.
    Allowed,
    /// The path is absolute, empty, contains `..` or NUL, or escapes the repository root.
    Malformed,
    /// The path is a Supervisor path; always refused, whatever the configuration says.
    Forbidden,
    /// The path matches no configured allowed prefix.
    NotAllowed,
}

/// Decides whether one repository-relative path may be touched by an L3 patch.
pub fn check_path_policy(path: &str, allowed_paths: &[String]) -> PathPolicyVerdict {
    let normalized = normalize_repo_path(path);
    let bytes = path.as_bytes();
    // Lexical on every platform: a leading separator or a drive prefix is absolute, whether
    // or not the host `Path` agrees.
    let absolute = path.starts_with(['/', '\\'])
        || (bytes.len() >= 2 && bytes[1] == b':')
        || Path::new(path).is_absolute();
    if path.is_empty()
        || path.contains('\0')
        || absolute
        || path.split(['/', '\\']).any(|segment| segment == "..")
        || normalized.is_empty()
        || normalized == ".git"
        || normalized.starts_with(".git/")
    {
        return PathPolicyVerdict::Malformed;
    }
    if covers_forbidden_l3_path(path) {
        return PathPolicyVerdict::Forbidden;
    }
    let allowed = allowed_paths.iter().any(|prefix| {
        let prefix = normalize_repo_path(prefix);
        !prefix.is_empty()
            && (normalized == prefix || normalized.starts_with(&format!("{prefix}/")))
    });
    if allowed {
        PathPolicyVerdict::Allowed
    } else {
        PathPolicyVerdict::NotAllowed
    }
}

/// Failures of the L3 Worktree steps.
///
/// Variants name the Git operation, never its output: stderr can contain full paths and is
/// therefore not carried into errors that may reach the audit ledger.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum L3WorktreeError {
    /// `worktree_root/<request_id>` already exists; nothing was created.
    #[error("worktree directory already exists")]
    AlreadyExists,
    /// A Git command failed.
    #[error("git {0} failed")]
    Git(&'static str),
    /// The patch does not apply to the Worktree.
    #[error("patch does not apply")]
    PatchRejected,
    /// No Worktree is checked out on `evolution/<request_id>`.
    #[error("worktree not found")]
    Missing,
    /// The Worktree holds uncommitted content and is kept for inspection.
    #[error("worktree has uncommitted content")]
    NotClean,
}

impl L3WorktreeError {
    /// Stable, path-free reason text for audit events.
    pub const fn audit_reason(&self) -> &'static str {
        match self {
            Self::AlreadyExists => "worktree directory already exists",
            Self::Git(_) => "git failure",
            Self::PatchRejected => "patch does not apply",
            Self::Missing => "worktree not found",
            Self::NotClean => "worktree has uncommitted content",
        }
    }
}

/// One Worktree per L3 request, created from the stable commit on `evolution/<request_id>`.
///
/// Enforcement points: `create` refuses an existing directory without creating anything and
/// returns the path Git actually allocated; `remove` never deletes a Worktree that still has
/// uncommitted content.
pub trait L3WorktreePort: Send + Sync {
    /// Creates the Worktree on `evolution/<request_id>` at `stable_commit` and returns the
    /// real path read back from Git.
    fn create(&self, request_id: &str, stable_commit: &str) -> Result<PathBuf, L3WorktreeError>;

    /// The real path of the Worktree checked out on `evolution/<request_id>`.
    fn resolve(&self, request_id: &str) -> Result<PathBuf, L3WorktreeError>;

    /// The commit `HEAD` of the Worktree points to.
    fn head(&self, worktree: &Path) -> Result<String, L3WorktreeError>;

    /// Applies `patch` to the Worktree's working tree only; on failure nothing is changed.
    fn apply_patch(&self, worktree: &Path, patch: &[u8]) -> Result<(), L3WorktreeError>;

    /// Repository-relative paths the working tree differs in, tracked or not.
    fn changed_paths(&self, worktree: &Path) -> Result<Vec<String>, L3WorktreeError>;

    /// Discards every uncommitted change in the Worktree, tracked or not.
    fn discard_changes(&self, worktree: &Path) -> Result<(), L3WorktreeError>;

    /// Commits every change as one commit authored by the Runtime and returns its id.
    fn commit_all(&self, worktree: &Path, request_id: &str) -> Result<String, L3WorktreeError>;

    /// The first parent of `commit`, or `None` for a root commit.
    fn first_parent(
        &self,
        worktree: &Path,
        commit: &str,
    ) -> Result<Option<String>, L3WorktreeError>;

    /// Whether the Worktree has uncommitted or untracked content.
    fn has_uncommitted_changes(&self, worktree: &Path) -> Result<bool, L3WorktreeError>;

    /// Removes the Worktree and deletes `evolution/<request_id>`; refuses uncommitted content.
    fn remove(&self, worktree: &Path, request_id: &str) -> Result<(), L3WorktreeError>;
}

/// The fixed L3 gates, in execution order (RFC 0268 section 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum L3Gate {
    /// `cargo fmt --all -- --check`
    Fmt,
    /// `cargo clippy --locked --workspace --all-targets -- -D warnings`
    Clippy,
    /// `cargo test --locked --workspace`
    Test,
    /// `cargo run --locked --quiet -p nature-archcheck`
    Archcheck,
}

impl L3Gate {
    /// Every gate in execution order.
    pub const ALL: [L3Gate; 4] = [L3Gate::Fmt, L3Gate::Clippy, L3Gate::Test, L3Gate::Archcheck];

    /// Short gate name recorded on audit rows.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fmt => "fmt",
            Self::Clippy => "clippy",
            Self::Test => "test",
            Self::Archcheck => "archcheck",
        }
    }

    /// The exact command of the gate: program followed by its arguments.
    pub fn command(self) -> Vec<&'static str> {
        match self {
            Self::Fmt => vec!["cargo", "fmt", "--all", "--", "--check"],
            Self::Clippy => vec![
                "cargo",
                "clippy",
                "--locked",
                "--workspace",
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
            Self::Test => vec!["cargo", "test", "--locked", "--workspace"],
            Self::Archcheck => vec![
                "cargo",
                "run",
                "--locked",
                "--quiet",
                "-p",
                "nature-archcheck",
            ],
        }
    }
}

impl std::fmt::Display for L3Gate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name())
    }
}

/// Result of one gate that ran to completion within its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateResult {
    /// Exit status zero.
    Passed,
    /// Non-zero exit status.
    Failed,
}

/// Why a gate produced no result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GateError {
    /// The gate exceeded `gate_timeout_millis`; its process tree was killed.
    #[error("gate {gate} timed out")]
    Timeout {
        /// Gate that timed out.
        gate: L3Gate,
    },
    /// The caller cancelled; the process tree was killed.
    #[error("gate {gate} cancelled")]
    Cancelled {
        /// Gate that was cancelled.
        gate: L3Gate,
    },
    /// The gate could not be started or waited for.
    #[error("gate {gate} could not run: {reason}")]
    Spawn {
        /// Gate that did not start.
        gate: L3Gate,
        /// Sanitized failure description; never the gate's output.
        reason: String,
    },
}

/// Runs one fixed gate inside a Worktree with a bounded budget.
///
/// Enforcement point: an implementation must clear the environment and forward only an
/// explicit allow-list (AGENTS.md invariant 8), run with the Worktree as working directory and
/// kill the whole process tree on timeout or cancellation.
#[async_trait]
pub trait GateRunner: Send + Sync {
    /// Runs `gate` in `worktree`; `Ok(Failed)` is a completed gate with a non-zero status.
    async fn run(
        &self,
        gate: L3Gate,
        worktree: &Path,
        timeout_millis: u64,
        cancellation: CancellationToken,
    ) -> Result<GateResult, GateError>;
}
