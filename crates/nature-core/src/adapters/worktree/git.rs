// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Git Worktree adapter for Task isolation and approval-state validation.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use async_trait::async_trait;
use sha2::{Digest, Sha256};

use crate::contracts::{
    errors::StorageError,
    ports::{WorktreeSnapshot, WorktreeStatePort, WorktreeStateValidator, WorktreeValidation},
};

/// A controller-owned Git Worktree allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktree {
    /// Absolute worktree path.
    pub path: PathBuf,
    /// Branch checked out in the worktree.
    pub branch: String,
}

/// Creates and validates Git Worktrees for Tasks.
#[derive(Clone)]
pub struct GitWorktreeAdapter {
    source: PathBuf,
    root: PathBuf,
}

impl GitWorktreeAdapter {
    /// The source repository every Worktree of this adapter is created from.
    pub(super) fn source(&self) -> PathBuf {
        self.source.clone()
    }

    /// Creates a new adapter rooted under the configured data directory.
    pub fn new(source: impl Into<PathBuf>, root: impl Into<PathBuf>) -> Self {
        Self {
            source: source.into(),
            root: root.into(),
        }
    }

    /// Creates a Task-owned worktree and branch.
    pub fn create(&self, task_id: &str, branch: &str) -> Result<GitWorktree, StorageError> {
        self.create_at(task_id, branch, None)
    }

    /// Creates a Task-owned worktree and branch starting at `start_point`
    /// (the source `HEAD` when `None`).
    ///
    /// Enforcement point: `start_point` must be a full 40-hex commit id, so no revision
    /// range, option-like string or branch name can reach Git through this path.
    pub fn create_at(
        &self,
        task_id: &str,
        branch: &str,
        start_point: Option<&str>,
    ) -> Result<GitWorktree, StorageError> {
        validate_task_id(task_id)?;
        validate_branch(branch)?;
        let path = self.root.join(task_id);
        if path.exists() {
            return Err(StorageError::Conflict {
                resource: format!("worktree {task_id}"),
            });
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(unavailable)?;
        }
        let mut arguments = vec!["worktree", "add", "-b", branch];
        let path_text = path.to_string_lossy();
        arguments.push(&path_text);
        // `git worktree add [-b <branch>] <path> [<commit-ish>]`: the start point follows the path.
        if let Some(start_point) = start_point {
            if !crate::contracts::evolution::is_sha256_hex(start_point) {
                return Err(StorageError::Corrupt {
                    reason: "worktree start point must be a 40-hex commit id".to_string(),
                });
            }
            arguments.push(start_point);
        }
        run_git(&self.source, &arguments)?;
        if let Err(error) = self.verify_gitfile(&path) {
            let _ = run_git(&self.source, &["worktree", "prune"]);
            return Err(error);
        }
        Ok(GitWorktree {
            path,
            branch: branch.to_string(),
        })
    }

    /// Removes a worktree only when its recorded work is committed.
    pub fn remove(&self, worktree: &GitWorktree) -> Result<(), StorageError> {
        self.verify_gitfile(&worktree.path)?;
        if self.has_uncommitted_changes(&worktree.path)? {
            return Err(StorageError::PreconditionFailed {
                reason: "worktree has uncommitted changes".to_string(),
            });
        }
        run_git(
            &self.source,
            &["worktree", "remove", &worktree.path.to_string_lossy()],
        )
    }

    fn verify_gitfile(&self, path: &Path) -> Result<(), StorageError> {
        let dotgit = path.join(".git");
        let text = std::fs::read_to_string(&dotgit).map_err(unavailable)?;
        let target =
            text.strip_prefix("gitdir:")
                .map(str::trim)
                .ok_or_else(|| StorageError::Corrupt {
                    reason: format!("invalid .git file in {}", path.display()),
                })?;
        let target = if Path::new(target).is_absolute() {
            PathBuf::from(target)
        } else {
            path.join(target)
        };
        let target = std::fs::canonicalize(&target).map_err(unavailable)?;
        let worktrees = std::fs::canonicalize(self.source.join(".git").join("worktrees"))
            .map_err(unavailable)?;
        if !target.starts_with(&worktrees) {
            return Err(StorageError::Corrupt {
                reason: format!("worktree gitdir escapes {}", worktrees.display()),
            });
        }
        Ok(())
    }

    fn has_uncommitted_changes(&self, path: &Path) -> Result<bool, StorageError> {
        let output = git_output(path, &["status", "--porcelain=v1"])?;
        Ok(!output.trim().is_empty())
    }
}

#[async_trait]
impl WorktreeStatePort for GitWorktreeAdapter {
    async fn snapshot(&self, workdir: String) -> Result<WorktreeSnapshot, StorageError> {
        let path = Path::new(&workdir);
        self.verify_gitfile(path)?;
        let head = git_output(path, &["rev-parse", "HEAD"])?.trim().to_string();
        let status = git_output(path, &["status", "--porcelain=v1"])?;
        let mut hasher = Sha256::new();
        hasher.update(head.as_bytes());
        for line in status.lines() {
            hasher.update(line.as_bytes());
        }
        Ok(WorktreeSnapshot {
            head,
            state_hash: {
                let digest = hasher.finalize();
                digest.iter().map(|byte| format!("{byte:02x}")).collect()
            },
        })
    }
}

#[async_trait]
impl WorktreeStateValidator for GitWorktreeAdapter {
    async fn validate(
        &self,
        expected: &WorktreeSnapshot,
        workdir: String,
    ) -> Result<WorktreeValidation, StorageError> {
        let current = self.snapshot(workdir).await?;
        if current == *expected {
            Ok(WorktreeValidation::Match)
        } else {
            Ok(WorktreeValidation::Mismatch)
        }
    }
}

fn run_git(root: &Path, arguments: &[&str]) -> Result<(), StorageError> {
    git_output(root, arguments).map(|_| ())
}

/// Reads the stdout of one hardened Git invocation run in `root`.
pub(super) fn git_output(root: &Path, arguments: &[&str]) -> Result<String, StorageError> {
    let mut command = git_command(root)?;
    command.args(arguments);
    let output = command.output().map_err(unavailable)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(StorageError::Unavailable {
            reason: format!(
                "git {} failed: {}",
                arguments.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        })
    }
}

/// Builds a Git command for `root` with prompts, hooks, system and global configuration
/// disabled and the environment cleared down to an explicit allow-list.
pub(super) fn git_command(root: &Path) -> Result<Command, StorageError> {
    let hooks = empty_hooks_dir()?;
    let git_config = empty_git_config()?;
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            &format!("core.hooksPath={}", hooks.display()),
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgsign=false",
        ])
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", git_config);
    Ok(command)
}

fn empty_hooks_dir() -> Result<PathBuf, StorageError> {
    let path = std::env::temp_dir().join(format!("nature-git-hooks-{}", std::process::id()));
    std::fs::create_dir_all(&path).map_err(unavailable)?;
    Ok(path)
}

fn empty_git_config() -> Result<PathBuf, StorageError> {
    let path = std::env::temp_dir().join(format!("nature-git-config-{}", std::process::id()));
    std::fs::write(&path, []).map_err(unavailable)?;
    Ok(path)
}

fn validate_task_id(task_id: &str) -> Result<(), StorageError> {
    let valid = !task_id.is_empty()
        && task_id.len() <= 128
        && task_id
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || matches!(char, '-' | '_'));
    if valid {
        Ok(())
    } else {
        Err(StorageError::Corrupt {
            reason: format!("invalid task id '{task_id}'"),
        })
    }
}

fn validate_branch(branch: &str) -> Result<(), StorageError> {
    let invalid = branch.is_empty()
        || branch.starts_with('-')
        || branch.contains("..")
        || branch
            .chars()
            .any(|char| matches!(char, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'));
    if invalid {
        Err(StorageError::Corrupt {
            reason: format!("invalid worktree branch '{branch}'"),
        })
    } else {
        Ok(())
    }
}

fn unavailable(error: std::io::Error) -> StorageError {
    StorageError::Unavailable {
        reason: error.to_string(),
    }
}
