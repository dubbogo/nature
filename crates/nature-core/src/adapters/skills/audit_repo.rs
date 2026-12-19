// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Data-directory Git audit repository for L1 Skill writes (RFC 0268 section 2).
//!
//! The repository lives inside the data directory, holds only audit commits and is the only
//! repository any command here ever runs against. Every Git invocation clears the environment
//! and passes an explicit allow-list (AGENTS.md invariant 8).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::l1::{validate_relative_path, validate_slug, write_atomic};
use crate::contracts::evolution::is_sha256_hex;
use crate::contracts::evolution_l1::SkillFileError;

/// Author recorded on audit commits.
const AUDIT_AUTHOR_NAME: &str = "nature";
/// Email recorded on audit commits.
const AUDIT_AUTHOR_EMAIL: &str = "nature@localhost";
/// Subject of the empty root commit every L1 commit is built on.
const ROOT_COMMIT_SUBJECT: &str = "l1: audit repository initialized";

/// The L1 audit repository.
#[derive(Debug, Clone)]
pub struct AuditRepo {
    repo_dir: PathBuf,
}

impl AuditRepo {
    /// Binds the audit repository to `repo_dir`.
    ///
    /// Enforcement point: `repo_dir` must lexically be a strict descendant of `data_dir`,
    /// compared component by component; otherwise no Git command is ever constructed.
    pub fn new(data_dir: &Path, repo_dir: &Path) -> Result<Self, SkillFileError> {
        if !is_strict_descendant(data_dir, repo_dir) {
            return Err(SkillFileError::AuditRepoOutsideDataDir);
        }
        Ok(Self {
            repo_dir: repo_dir.to_path_buf(),
        })
    }

    /// The audit repository directory.
    pub fn repo_dir(&self) -> &Path {
        &self.repo_dir
    }

    /// Creates the repository with an empty root commit when it does not exist yet.
    ///
    /// The root commit guarantees every L1 commit has a parent, so rollback can always read
    /// the previous content of a Skill file from `<commit>^`.
    pub fn init(&self) -> Result<(), SkillFileError> {
        if self.repo_dir.join(".git").exists() {
            return Ok(());
        }
        fs::create_dir_all(&self.repo_dir).map_err(|error| io_error(&error))?;
        self.git(&["init", "-q"])?;
        self.git(&[
            "-c",
            &format!("user.name={AUDIT_AUTHOR_NAME}"),
            "-c",
            &format!("user.email={AUDIT_AUTHOR_EMAIL}"),
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            ROOT_COMMIT_SUBJECT,
        ])?;
        Ok(())
    }

    /// Writes the Skill content under `<slug>/` and commits it as `l1: <slug>`.
    ///
    /// The commit body carries the request identifier and the content digest. Returns the
    /// full commit identifier of the new audit commit.
    pub fn commit_skill_change(
        &self,
        slug: &str,
        relative_path: &str,
        content: &[u8],
        request_id: &str,
        digest: &str,
    ) -> Result<String, SkillFileError> {
        validate_slug(slug)?;
        let relative = validate_relative_path(relative_path)?;
        let mut file = self.repo_dir.join(slug);
        for component in relative.components() {
            file.push(component);
        }
        let relative_file = format!("{slug}/{}", relative.to_forward_slash_string());
        // Reuse the atomic writer so a crash never leaves a half-written audit file.
        write_atomic(&file, content, request_id)?;
        self.git(&["add", "--", &relative_file])?;
        self.git(&[
            "-c",
            &format!("user.name={AUDIT_AUTHOR_NAME}"),
            "-c",
            &format!("user.email={AUDIT_AUTHOR_EMAIL}"),
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            &format!("l1: {slug}"),
            "-m",
            &format!("{request_id} {digest}"),
        ])?;
        self.head()
    }

    /// The current `HEAD` commit identifier.
    pub fn head(&self) -> Result<String, SkillFileError> {
        let commit = self.git(&["rev-parse", "HEAD"])?;
        let commit = commit.trim().to_string();
        if is_sha256_hex(&commit) {
            Ok(commit)
        } else {
            Err(SkillFileError::Io(
                "audit repository HEAD is not a commit".to_string(),
            ))
        }
    }

    /// The parent of `commit`; the root commit has none.
    pub fn parent_of(&self, commit: &str) -> Result<Option<String>, SkillFileError> {
        validate_commit(commit)?;
        match self.git(&["rev-parse", "--verify", "--quiet", &format!("{commit}^")]) {
            Ok(parent) => Ok(Some(parent.trim().to_string())),
            Err(_) => Ok(None),
        }
    }

    /// Reads one file as stored in `commit`, or `None` when the commit did not contain it.
    pub fn read_file_at(
        &self,
        commit: &str,
        relative_file: &str,
    ) -> Result<Option<Vec<u8>>, SkillFileError> {
        validate_commit(commit)?;
        validate_audit_relative_file(relative_file)?;
        let spec = format!("{commit}:{relative_file}");
        // `cat-file -e` has a defined exit status; Git's `show` message for a missing path
        // differs between "does not exist" and "exists on disk, but not in".
        if self.git(&["cat-file", "-e", &spec]).is_err() {
            return Ok(None);
        }
        self.git_bytes(&["show", &spec]).map(Some)
    }

    /// Reverts `commit` with `git revert --no-edit` and returns the new `HEAD`.
    ///
    /// Enforcement point: only full 40-hex identifiers are accepted, so no revision range,
    /// option-like string or branch name can reach Git.
    pub fn revert(&self, commit: &str) -> Result<String, SkillFileError> {
        validate_commit(commit)?;
        self.git(&[
            "-c",
            &format!("user.name={AUDIT_AUTHOR_NAME}"),
            "-c",
            &format!("user.email={AUDIT_AUTHOR_EMAIL}"),
            "revert",
            "--no-edit",
            commit,
        ])?;
        self.head()
    }

    fn git(&self, arguments: &[&str]) -> Result<String, SkillFileError> {
        let output = self.git_bytes(arguments)?;
        Ok(String::from_utf8_lossy(&output).to_string())
    }

    fn git_bytes(&self, arguments: &[&str]) -> Result<Vec<u8>, SkillFileError> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.repo_dir)
            .arg("-c")
            .arg(format!("core.hooksPath={}", empty_hooks_dir()?.display()))
            .arg("-c")
            .arg("core.fsmonitor=false")
            .arg("-c")
            .arg("commit.gpgsign=false")
            .args(arguments)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", empty_git_config()?)
            .output()
            .map_err(|error| SkillFileError::Io(format!("git unavailable: {:?}", error.kind())))?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(SkillFileError::Io(sanitize_git_stderr(
                arguments,
                &output.stderr,
            )))
        }
    }
}

/// Whether `candidate` is a strict component-wise descendant of `base`.
///
/// Both paths are made absolute and compared component by component; any `..` in `candidate`
/// is rejected because `std::path::absolute` does not normalize it on Unix.
fn is_strict_descendant(base: &Path, candidate: &Path) -> bool {
    let (Ok(base), Ok(candidate)) = (std::path::absolute(base), std::path::absolute(candidate))
    else {
        return false;
    };
    let plain = candidate.components().all(|component| {
        matches!(
            component,
            std::path::Component::Normal(_) | std::path::Component::RootDir
        )
    });
    plain && candidate.starts_with(&base) && candidate != base
}

fn validate_commit(commit: &str) -> Result<(), SkillFileError> {
    if is_sha256_hex(commit) {
        Ok(())
    } else {
        Err(SkillFileError::Io(
            "audit commit is not a full identifier".to_string(),
        ))
    }
}

/// Accepts only `<slug>/<normal segments>` so no revision spec can be smuggled in.
fn validate_audit_relative_file(relative_file: &str) -> Result<(), SkillFileError> {
    let (slug, rest) = relative_file
        .split_once('/')
        .ok_or(SkillFileError::InvalidRelativePath)?;
    validate_slug(slug)?;
    if validate_relative_path(rest)
        .map(|path| path.to_forward_slash_string() == rest)
        .unwrap_or(false)
    {
        Ok(())
    } else {
        Err(SkillFileError::InvalidRelativePath)
    }
}

/// Reduces Git stderr to a stable, path-free failure code.
fn sanitize_git_stderr(arguments: &[&str], stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lowered = text.to_ascii_lowercase();
    let reason = if lowered.contains("not found")
        || lowered.contains("does not exist")
        || lowered.contains("exists on disk, but not in")
    {
        "not found"
    } else if lowered.contains("not a git repository") {
        "not a git repository"
    } else if lowered.contains("could not revert") || lowered.contains("revert failed") {
        "revert failed"
    } else if lowered.contains("nothing to commit") {
        "nothing to commit"
    } else {
        "git command failed"
    };
    let command = arguments
        .iter()
        .copied()
        .find(|argument| !argument.starts_with('-') && !argument.contains('='))
        .unwrap_or("");
    format!("git {command} failed: {reason}")
}

fn empty_hooks_dir() -> Result<PathBuf, SkillFileError> {
    let path = std::env::temp_dir().join(format!("nature-audit-hooks-{}", std::process::id()));
    fs::create_dir_all(&path).map_err(|error| io_error(&error))?;
    Ok(path)
}

fn empty_git_config() -> Result<PathBuf, SkillFileError> {
    let path = std::env::temp_dir().join(format!("nature-audit-config-{}", std::process::id()));
    fs::write(&path, []).map_err(|error| io_error(&error))?;
    Ok(path)
}

fn io_error(error: &std::io::Error) -> SkillFileError {
    SkillFileError::Io(format!("{:?}", error.kind()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_repo_must_be_inside_the_data_dir() {
        assert!(AuditRepo::new(Path::new("/data"), Path::new("/data/audit")).is_ok());
        assert_eq!(
            AuditRepo::new(Path::new("/data"), Path::new("/data")).err(),
            Some(SkillFileError::AuditRepoOutsideDataDir)
        );
        assert_eq!(
            AuditRepo::new(Path::new("/data"), Path::new("/data-other/audit")).err(),
            Some(SkillFileError::AuditRepoOutsideDataDir)
        );
        assert_eq!(
            AuditRepo::new(Path::new("/data"), Path::new("/data/../audit")).err(),
            Some(SkillFileError::AuditRepoOutsideDataDir)
        );
    }

    #[test]
    fn git_stderr_is_reduced_to_a_path_free_code() {
        let message = sanitize_git_stderr(
            &["-c", "user.name=nature", "show", "abc:path"],
            b"fatal: path 'x' exists on disk, but not in 'abc'",
        );
        assert_eq!(message, "git show failed: not found");
    }

    #[test]
    fn audit_tree_paths_cannot_carry_revision_syntax() {
        assert_eq!(validate_audit_relative_file("skill/SKILL.md"), Ok(()));
        for bad in [
            "SKILL.md",
            "skill",
            "skill/../x",
            "skill//x",
            "-x/y",
            "/skill/x",
            "Bad/x",
        ] {
            assert!(validate_audit_relative_file(bad).is_err(), "{bad}");
        }
    }
}
