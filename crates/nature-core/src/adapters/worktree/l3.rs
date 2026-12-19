// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! L3 Worktrees on `evolution/<request_id>` (RFC 0268 section 4).
//!
//! Every Worktree is created by [`GitWorktreeAdapter`] from the request's stable commit and
//! its real path is read back from Git. The adapter only ever writes inside the Worktree and
//! to the two places Git reserves for it in the source repository (`refs/heads/evolution/*`
//! and `.git/worktrees/*`); it never touches the source index, working tree or `HEAD`.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};

use crate::adapters::skills::audit_repo::{AUDIT_AUTHOR_EMAIL, AUDIT_AUTHOR_NAME};
use crate::adapters::worktree::git::{GitWorktree, GitWorktreeAdapter, git_command, git_output};
use crate::contracts::errors::StorageError;
use crate::contracts::evolution::is_sha256_hex;
use crate::contracts::evolution_l3::{L3_BRANCH_PREFIX, L3WorktreeError, L3WorktreePort};

/// L3 Worktrees rooted under `worktree_root`, created from a source repository.
pub struct GitL3Worktree {
    adapter: GitWorktreeAdapter,
}

impl std::fmt::Debug for GitL3Worktree {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitL3Worktree")
            .finish_non_exhaustive()
    }
}

impl GitL3Worktree {
    /// Serves L3 requests for the repository at `source` under `worktree_root`.
    pub fn new(source: impl Into<PathBuf>, worktree_root: impl Into<PathBuf>) -> Self {
        Self {
            adapter: GitWorktreeAdapter::new(source, worktree_root),
        }
    }

    fn source(&self) -> PathBuf {
        self.adapter.source()
    }
}

impl L3WorktreePort for GitL3Worktree {
    fn create(&self, request_id: &str, stable_commit: &str) -> Result<PathBuf, L3WorktreeError> {
        if !is_sha256_hex(stable_commit) {
            return Err(L3WorktreeError::Git("worktree add"));
        }
        // `create_at` refuses an existing directory before running Git, so nothing is created.
        let worktree = self
            .adapter
            .create_at(request_id, &branch(request_id), Some(stable_commit))
            .map_err(|error| match error {
                StorageError::Conflict { .. } => L3WorktreeError::AlreadyExists,
                _ => L3WorktreeError::Git("worktree add"),
            })?;
        // Git allocates the `.git/worktrees/<name>` entry; the path is read back instead of
        // being derived from the request id.
        self.resolve(request_id).inspect_err(|_| {
            let _ = self.adapter.remove(&worktree);
        })
    }
    fn resolve(&self, request_id: &str) -> Result<PathBuf, L3WorktreeError> {
        let listing = git(
            &self.source(),
            "worktree list",
            &["worktree", "list", "--porcelain"],
        )?;
        let expected = format!("branch refs/heads/{}{request_id}", L3_BRANCH_PREFIX);
        let mut path = None;
        for line in listing.lines() {
            if let Some(rest) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(rest));
            } else if line == expected {
                return path.ok_or(L3WorktreeError::Missing);
            }
        }
        Err(L3WorktreeError::Missing)
    }

    fn head(&self, worktree: &Path) -> Result<String, L3WorktreeError> {
        git(worktree, "rev-parse", &["rev-parse", "HEAD"]).map(|output| output.trim().to_string())
    }

    fn apply_patch(&self, worktree: &Path, patch: &[u8]) -> Result<(), L3WorktreeError> {
        // `git apply` is all-or-nothing: on a rejected hunk the working tree is unchanged.
        let mut process = git_command(worktree).map_err(|_| L3WorktreeError::Git("apply"))?;
        process.args(["apply", "--whitespace=nowarn", "-"]);
        let mut child = process
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| L3WorktreeError::Git("apply"))?;
        if let Some(mut stdin) = child.stdin.take()
            && stdin.write_all(patch).is_err()
        {
            // The pipe closed because Git already refused the patch; fall through to the status.
        }
        match child.wait() {
            Ok(status) if status.success() => Ok(()),
            Ok(_) => Err(L3WorktreeError::PatchRejected),
            Err(_) => Err(L3WorktreeError::Git("apply")),
        }
    }

    fn changed_paths(&self, worktree: &Path) -> Result<Vec<String>, L3WorktreeError> {
        let output = git(
            worktree,
            "status",
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?;
        Ok(parse_status_z(&output))
    }

    fn discard_changes(&self, worktree: &Path) -> Result<(), L3WorktreeError> {
        git(worktree, "reset", &["reset", "--hard", "HEAD", "--quiet"])?;
        // Ignored build output stays: it is not patch content and `worktree remove` deletes it.
        git(worktree, "clean", &["clean", "-fd", "--quiet"])?;
        Ok(())
    }

    fn commit_all(&self, worktree: &Path, request_id: &str) -> Result<String, L3WorktreeError> {
        git(worktree, "add", &["add", "--all"])?;
        git(
            worktree,
            "commit",
            &[
                "-c",
                &format!("user.name={AUDIT_AUTHOR_NAME}"),
                "-c",
                &format!("user.email={AUDIT_AUTHOR_EMAIL}"),
                "commit",
                "--quiet",
                "--no-verify",
                "-m",
                &format!("evolution: {request_id}"),
            ],
        )?;
        self.head(worktree)
    }

    fn first_parent(
        &self,
        worktree: &Path,
        commit: &str,
    ) -> Result<Option<String>, L3WorktreeError> {
        if !is_sha256_hex(commit) {
            return Err(L3WorktreeError::Git("rev-list"));
        }
        let output = git(
            worktree,
            "rev-list",
            &["rev-list", "--parents", "-n", "1", commit],
        )?;
        Ok(output.split_whitespace().nth(1).map(str::to_string))
    }

    fn has_uncommitted_changes(&self, worktree: &Path) -> Result<bool, L3WorktreeError> {
        let output = git(worktree, "status", &["status", "--porcelain=v1"])?;
        Ok(!output.trim().is_empty())
    }

    fn remove(&self, worktree: &Path, request_id: &str) -> Result<(), L3WorktreeError> {
        let recorded = GitWorktree {
            path: worktree.to_path_buf(),
            branch: branch(request_id),
        };
        self.adapter
            .remove(&recorded)
            .map_err(|error| match error {
                StorageError::PreconditionFailed { .. } => L3WorktreeError::NotClean,
                _ => L3WorktreeError::Git("worktree remove"),
            })?;
        let branch = branch(request_id);
        git(&self.source(), "branch", &["branch", "-D", "--", &branch])?;
        Ok(())
    }
}

fn branch(request_id: &str) -> String {
    format!("{}{request_id}", L3_BRANCH_PREFIX)
}

fn git(
    root: &Path,
    operation: &'static str,
    arguments: &[&str],
) -> Result<String, L3WorktreeError> {
    git_output(root, arguments).map_err(|_| L3WorktreeError::Git(operation))
}

/// Parses `git status --porcelain=v1 -z`: one record per path, `XY <path>`.
///
/// Rename and copy records carry two NUL-separated paths (`XY <old>` NUL `<new>`); the new
/// path is the one the patch touches. Paths come back with `/` separators, sorted and unique.
fn parse_status_z(output: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut records = output.split('\0').filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        let status = record.get(..2).unwrap_or_default();
        let path = if status.starts_with('R') || status.starts_with('C') {
            records.next().unwrap_or_default()
        } else {
            record.get(3..).unwrap_or_default()
        };
        paths.push(path.replace('\\', "/"));
    }
    paths.sort();
    paths.dedup();
    paths
}

#[cfg(test)]
mod tests {
    use super::parse_status_z;

    #[test]
    fn parses_added_modified_untracked_and_rename_records() {
        let output =
            " M crates/old.rs\0?? crates\\new.rs\0A  docs/guide.md\0R  crates/a.rs\0crates/b.rs\0";
        assert_eq!(
            parse_status_z(output),
            vec![
                "crates/b.rs",
                "crates/new.rs",
                "crates/old.rs",
                "docs/guide.md"
            ]
        );
    }

    #[test]
    fn an_empty_status_has_no_paths() {
        assert_eq!(parse_status_z(""), Vec::<String>::new());
        assert_eq!(parse_status_z("\0\0"), Vec::<String>::new());
    }
}
