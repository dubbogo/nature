// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! L1 Skill path validation and atomic file replacement (RFC 0268 section 2).
//!
//! A Skill target is `skills_dir/<slug>/<relative_path>`. Every path is assembled from
//! validated components, never by string concatenation, and containment is checked by
//! comparing path components so that a sibling such as `skills_dir-other` never matches.

use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// Windows `FILE_ATTRIBUTE_REPARSE_POINT` (winnt.h), defined locally to avoid a new crate.
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Longest valid slug: one leading character plus up to 62 of `[a-z0-9-]`.
const SLUG_MAX_LEN: usize = 63;
/// Longest request identifier embedded verbatim in a temporary file name.
const SAFE_REQUEST_ID_MAX_LEN: usize = 128;

/// Failures of the L1 filesystem steps.
///
/// Reasons are sanitized: they never contain prompt content, model output, credentials or
/// full paths, so they can be stored as audit detail.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum L1Error {
    /// The slug does not match `^[a-z0-9][a-z0-9-]{0,62}$`.
    #[error("invalid skill slug")]
    InvalidSlug,
    /// The relative path is absolute, empty, contains `..`, NUL or an empty segment.
    #[error("invalid relative path")]
    InvalidRelativePath,
    /// A component of the target is a symbolic link or a reparse point.
    #[error("symlinked component")]
    SymlinkedComponent,
    /// The assembled target does not resolve to a component-wise descendant of `skills_dir`.
    #[error("target outside skills dir")]
    OutsideSkillsDir,
    /// The atomic write failed; the temporary file was removed and the target is untouched.
    #[error("atomic write failed: {0}")]
    Write(String),
    /// The target could not be read back.
    #[error("read failed: {0}")]
    Read(String),
    /// The audit repository directory is not inside the data directory.
    #[error("audit repository outside data dir")]
    AuditRepoOutsideDataDir,
}

impl L1Error {
    /// Stable, path-free reason text for audit events.
    pub fn audit_reason(&self) -> &'static str {
        match self {
            Self::InvalidSlug => "invalid slug",
            Self::InvalidRelativePath => "invalid relative path",
            Self::SymlinkedComponent => "symlinked component",
            Self::OutsideSkillsDir => "outside skills dir",
            Self::Write(_) => "io failure",
            Self::Read(_) => "read failure",
            Self::AuditRepoOutsideDataDir => "audit repository outside data dir",
        }
    }
}

/// Checks `^[a-z0-9][a-z0-9-]{0,62}$` without a regex dependency.
pub fn validate_slug(slug: &str) -> Result<(), L1Error> {
    let bytes = slug.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= SLUG_MAX_LEN
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(L1Error::InvalidSlug)
    }
}

/// A validated, lexically normalized path relative to the Skill directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelativePath {
    components: Vec<String>,
}

impl RelativePath {
    /// The validated components; every one is a normal, non-empty segment.
    pub fn components(&self) -> &[String] {
        &self.components
    }

    /// Joins the components with `/` for audit commit subjects and Git tree lookups.
    pub fn to_forward_slash_string(&self) -> String {
        self.components.join("/")
    }
}

/// Validates a path relative to `skills_dir/<slug>`.
///
/// Rejects absolute paths (including Windows prefixes and drive letters), parent references,
/// empty segments and NUL. The result contains only normal components.
pub fn validate_relative_path(path: &str) -> Result<RelativePath, L1Error> {
    if path.is_empty() || path.contains('\0') {
        return Err(L1Error::InvalidRelativePath);
    }
    let mut components = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(segment) => match segment.to_str() {
                Some(segment) if !segment.is_empty() => components.push(segment.to_string()),
                _ => return Err(L1Error::InvalidRelativePath),
            },
            _ => return Err(L1Error::InvalidRelativePath),
        }
    }
    if components.is_empty() {
        return Err(L1Error::InvalidRelativePath);
    }
    Ok(RelativePath { components })
}

/// Whether a Windows file-attributes value carries the reparse-point bit.
///
/// Every reparse type is rejected rather than classified (RFC 0268 Drawbacks).
pub fn is_reparse_point(file_attributes: u32) -> bool {
    file_attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Whether `metadata` (from `symlink_metadata`, so links are not followed) is a link.
pub fn is_link_metadata(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_type().is_symlink() || is_reparse_point(metadata.file_attributes())
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Rejects the target when `skills_dir` or any existing component below it is a link.
///
/// Enforcement point: a link anywhere from `skills_dir` down to and including the target
/// returns [`L1Error::SymlinkedComponent`] before anything is created or written. Missing
/// components end the walk; they are checked again after directory creation by
/// [`write_atomic`].
pub fn reject_symlinked_components(skills_dir: &Path, target: &Path) -> Result<(), L1Error> {
    let relative = target
        .strip_prefix(skills_dir)
        .map_err(|_| L1Error::OutsideSkillsDir)?;
    let mut current = skills_dir.to_path_buf();
    let mut pending = vec![current.clone()];
    for component in relative.components() {
        match component {
            Component::Normal(segment) => {
                current.push(segment);
                pending.push(current.clone());
            }
            _ => return Err(L1Error::OutsideSkillsDir),
        }
    }
    for path in pending {
        match fs::symlink_metadata(&path) {
            Ok(metadata) if is_link_metadata(&metadata) => return Err(L1Error::SymlinkedComponent),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(L1Error::Write(sanitize_io(&error))),
        }
    }
    Ok(())
}

/// Assembles and validates the target `skills_dir/<slug>/<relative_path>`.
///
/// Returns the target and its parent directory.
pub fn resolve_target(
    skills_dir: &Path,
    slug: &str,
    relative_path: &str,
) -> Result<(PathBuf, PathBuf), L1Error> {
    validate_slug(slug)?;
    let relative = validate_relative_path(relative_path)?;
    let mut target = skills_dir.to_path_buf();
    target.push(slug);
    for component in relative.components() {
        target.push(component);
    }
    let parent = target
        .parent()
        .ok_or(L1Error::InvalidRelativePath)?
        .to_path_buf();
    if !target.starts_with(skills_dir) || target == skills_dir {
        return Err(L1Error::OutsideSkillsDir);
    }
    Ok((target, parent))
}

/// Lowercase SHA-256 of raw bytes, the same digest family as the canonical JSON digest.
pub fn digest_bytes(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Reads `path` and returns its content digest.
pub fn digest_file(path: &Path) -> Result<String, L1Error> {
    let content = fs::read(path).map_err(|error| L1Error::Read(sanitize_io(&error)))?;
    Ok(digest_bytes(&content))
}

/// Replaces `target` with `content` atomically.
///
/// The temporary file `.<name>.tmp-<request_id>` is created in the target directory, written,
/// flushed to disk with `sync_all` and renamed over the target. Enforcement point: on any
/// failure the temporary file is removed, the error is returned and the target keeps its
/// previous content. A request identifier that is not file-name safe is replaced by a digest
/// so it can never inject a path separator.
pub fn write_atomic(target: &Path, content: &[u8], request_id: &str) -> Result<(), L1Error> {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(L1Error::InvalidRelativePath)?;
    let parent = target
        .parent()
        .ok_or(L1Error::InvalidRelativePath)?;
    fs::create_dir_all(parent).map_err(|error| L1Error::Write(sanitize_io(&error)))?;
    reject_symlinked_components(parent, target)?;
    let temp = parent.join(format!(".{name}.tmp-{}", temp_suffix(request_id)));
    let result = write_temp_then_rename(&temp, target, content);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_temp_then_rename(temp: &Path, target: &Path, content: &[u8]) -> Result<(), L1Error> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)
        .map_err(|error| L1Error::Write(sanitize_io(&error)))?;
    file.write_all(content)
        .and_then(|()| file.sync_all())
        .map_err(|error| L1Error::Write(sanitize_io(&error)))?;
    drop(file);
    fs::rename(temp, target).map_err(|error| L1Error::Write(sanitize_io(&error)))
}

fn temp_suffix(request_id: &str) -> String {
    let safe = !request_id.is_empty()
        && request_id.len() <= SAFE_REQUEST_ID_MAX_LEN
        && request_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if safe {
        request_id.to_string()
    } else {
        digest_bytes(request_id.as_bytes())[..16].to_string()
    }
}

/// Keeps only the error kind so no path or OS detail reaches the audit ledger.
fn sanitize_io(error: &std::io::Error) -> String {
    format!("{:?}", error.kind())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_rules_match_the_rfc_pattern() {
        assert_eq!(validate_slug("a"), Ok(()));
        assert_eq!(validate_slug("sk-ill-2"), Ok(()));
        assert_eq!(validate_slug(&format!("a{}", "b".repeat(62))), Ok(()));
        assert_eq!(validate_slug(""), Err(L1Error::InvalidSlug));
        assert_eq!(validate_slug("-skill"), Err(L1Error::InvalidSlug));
        assert_eq!(validate_slug("Skill"), Err(L1Error::InvalidSlug));
        assert_eq!(validate_slug("skill/md"), Err(L1Error::InvalidSlug));
        assert_eq!(
            validate_slug(&format!("a{}", "b".repeat(63))),
            Err(L1Error::InvalidSlug)
        );
    }

    #[test]
    fn relative_path_rejects_escape_vectors() {
        assert_eq!(
            validate_relative_path("../x").err(),
            Some(L1Error::InvalidRelativePath)
        );
        assert_eq!(
            validate_relative_path("/etc/passwd").err(),
            Some(L1Error::InvalidRelativePath)
        );
        assert_eq!(
            validate_relative_path("C:\\Windows\\x").err(),
            Some(L1Error::InvalidRelativePath)
        );
        assert_eq!(
            validate_relative_path("a//b").err(),
            Some(L1Error::InvalidRelativePath)
        );
        assert_eq!(
            validate_relative_path("a\0b").err(),
            Some(L1Error::InvalidRelativePath)
        );
        assert_eq!(
            validate_relative_path("./SKILL.md")
                .unwrap()
                .components(),
            ["SKILL.md"]
        );
    }

    #[test]
    fn reparse_point_predicate_checks_only_the_attribute_bit() {
        assert!(is_reparse_point(FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(is_reparse_point(0x410));
        assert!(!is_reparse_point(0x10));
        assert!(!is_reparse_point(0));
    }

    #[cfg(windows)]
    #[test]
    fn link_metadata_rejects_fake_reparse_point_attributes() {
        use std::os::windows::fs::MetadataExt;
        let metadata = fs::metadata(".").expect("metadata");
        assert!(!is_link_metadata(&metadata));
        assert!(is_reparse_point(
            metadata.file_attributes() | FILE_ATTRIBUTE_REPARSE_POINT
        ));
    }

    #[test]
    fn target_is_assembled_by_components() {
        let (target, parent) =
            resolve_target(Path::new("/data/skills"), "slug", "sub/SKILL.md").expect("target");
        assert_eq!(target, Path::new("/data/skills/slug/sub/SKILL.md"));
        assert_eq!(parent, Path::new("/data/skills/slug/sub"));
        let error = resolve_target(Path::new("/data/skills"), "../skills-x", "SKILL.md");
        assert_eq!(error.err(), Some(L1Error::InvalidSlug));
    }

    #[test]
    fn unsafe_request_ids_cannot_escape_the_temp_directory() {
        assert_eq!(temp_suffix("req-1"), "req-1");
        let suffix = temp_suffix("../../evil");
        assert_eq!(suffix.len(), 16);
        assert!(suffix.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}
