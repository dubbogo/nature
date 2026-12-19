// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Local filesystem implementation of the L1 [`SkillFilePort`].

use std::fs;
use std::path::{Path, PathBuf};

use super::audit_repo::AuditRepo;
use super::l1::{digest_file, reject_symlinked_components, resolve_target, write_atomic};
use crate::contracts::evolution_l1::{SkillFileError, SkillFilePort};

/// Skill files under `skills_dir` with a Git audit repository in the data directory.
#[derive(Debug, Clone)]
pub struct LocalSkillFiles {
    skills_dir: PathBuf,
    audit: AuditRepo,
}

impl LocalSkillFiles {
    /// Binds the store to the configured Skill directory and audit repository.
    pub fn new(skills_dir: PathBuf, audit: AuditRepo) -> Self {
        Self { skills_dir, audit }
    }

    /// The configured Skill directory.
    pub fn skills_dir(&self) -> &Path {
        &self.skills_dir
    }

    fn target(&self, slug: &str, relative_path: &str) -> Result<PathBuf, SkillFileError> {
        let (target, _) = resolve_target(&self.skills_dir, slug, relative_path)?;
        reject_symlinked_components(&self.skills_dir, &target)?;
        Ok(target)
    }
}

impl SkillFilePort for LocalSkillFiles {
    fn validate(&self, slug: &str, relative_path: &str) -> Result<(), SkillFileError> {
        self.target(slug, relative_path).map(|_| ())
    }

    fn write(
        &self,
        slug: &str,
        relative_path: &str,
        content: &[u8],
        request_id: &str,
    ) -> Result<String, SkillFileError> {
        let target = self.target(slug, relative_path)?;
        write_atomic(&target, content, request_id)?;
        digest_file(&target)
    }

    fn audit_commit(
        &self,
        slug: &str,
        relative_path: &str,
        content: &[u8],
        request_id: &str,
        digest: &str,
    ) -> Result<String, SkillFileError> {
        self.audit.init()?;
        self.audit
            .commit_skill_change(slug, relative_path, content, request_id, digest)
    }

    fn previous_content(
        &self,
        commit: &str,
        slug: &str,
        relative_path: &str,
    ) -> Result<Option<Vec<u8>>, SkillFileError> {
        let relative = super::l1::validate_relative_path(relative_path)?;
        let audit_file = format!("{slug}/{}", relative.to_forward_slash_string());
        match self.audit.parent_of(commit)? {
            Some(parent) => self.audit.read_file_at(&parent, &audit_file),
            None => Ok(None),
        }
    }

    fn audit_revert(&self, commit: &str) -> Result<String, SkillFileError> {
        self.audit.revert(commit)
    }

    fn restore(
        &self,
        slug: &str,
        relative_path: &str,
        content: Option<&[u8]>,
        request_id: &str,
    ) -> Result<(), SkillFileError> {
        let target = self.target(slug, relative_path)?;
        match content {
            Some(content) => write_atomic(&target, content, request_id),
            None => match fs::remove_file(&target) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(SkillFileError::Io(format!("{:?}", error.kind()))),
            },
        }
    }
}
