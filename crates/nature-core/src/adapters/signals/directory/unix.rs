// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Unix directory source (Linux and macOS, RFC 0229 A2).

use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat};
use sha2::{Digest, Sha256};

use async_trait::async_trait;

use super::{DirectoryLimits, ScanCounters};
use crate::contracts::signals::{
    ExternalSignal, SignalFileState, SignalSourceError, SignalSourceId, SignalSourcePort,
    SourceCursor, SourcePoll,
};
use crate::kernel::signal_headline::sanitise_headline;

/// A directory signal source; construction opens and validates the root.
pub struct DirectorySource {
    inner: Arc<Inner>,
}

struct Inner {
    source_id: SignalSourceId,
    root: String,
    limits: DirectoryLimits,
    anchor: OwnedFd,
    counters: Mutex<ScanCounters>,
}

impl std::fmt::Debug for DirectorySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The canonical root may be sensitive; only the identifier and counters are printable.
        f.debug_struct("DirectorySource")
            .field("id", &self.inner.source_id)
            .field("limits", &self.inner.limits)
            .finish_non_exhaustive()
    }
}

impl DirectorySource {
    /// The canonical root text persisted in `signal_source_state.root` (A6).
    pub fn root(&self) -> &str {
        &self.inner.root
    }

    /// The configured limits.
    pub fn limits(&self) -> &DirectoryLimits {
        &self.inner.limits
    }

    /// Counters of the most recent scan.
    pub fn counters(&self) -> ScanCounters {
        *self.inner.counters.lock().unwrap()
    }
}

#[async_trait]
impl SignalSourcePort for DirectorySource {
    /// Convenience wrapper over [`Self::scan`]; the watcher uses `scan` directly so it owns
    /// the blocking task's `JoinHandle` (RFC 0229 §4).
    async fn poll(&self, cursor: Option<&SourceCursor>) -> Result<SourcePoll, SignalSourceError> {
        let source = self.clone();
        let cursor = cursor.cloned();
        tokio::task::spawn_blocking(move || source.scan(cursor.as_ref()))
            .await
            .map_err(|_| SignalSourceError::Cancelled)?
    }
}

/// Configuration of one directory source.
pub struct DirectorySourceConfig {
    source_id: SignalSourceId,
    root: PathBuf,
    limits: DirectoryLimits,
    anchor: OwnedFd,
}

impl std::fmt::Debug for DirectorySourceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The root may be sensitive; only the validated identifier is printable.
        f.debug_struct("DirectorySourceConfig")
            .field("id", &self.source_id)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

fn invalid(field: &'static str, reason: &str) -> SignalSourceError {
    SignalSourceError::InvalidConfig {
        field,
        reason: reason.to_string(),
    }
}

impl DirectorySourceConfig {
    /// Validates the configuration and opens the root (RFC 0229 §2, A6).
    ///
    /// `root` must be absolute. Its ancestors are resolved (`std::fs::canonicalize`), the final
    /// component is kept and rejected when it is a symlink, and the result is opened once with
    /// `O_NOFOLLOW | O_DIRECTORY`; the handle anchors every later read. Failures name `root`
    /// or a limit field, never the path.
    pub fn new(
        source_id: &str,
        root: &str,
        limits: DirectoryLimits,
    ) -> Result<Self, SignalSourceError> {
        let source_id = SignalSourceId::new(source_id)?;
        limits.validate()?;
        let root = PathBuf::from(root);
        if !root.is_absolute() {
            return Err(invalid("root", "must be an absolute path"));
        }
        // Ancestors are resolved; the final component is kept for the no-follow open.
        let canonical = match (root.parent(), root.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                let parent = std::fs::canonicalize(parent)
                    .map_err(|_| invalid("root", "ancestors cannot be resolved"))?;
                parent.join(name)
            }
            _ => root.clone(),
        };
        let metadata = std::fs::symlink_metadata(&canonical)
            .map_err(|_| invalid("root", "cannot be inspected"))?;
        if metadata.file_type().is_symlink() {
            return Err(invalid("root", "final component must not be a symlink"));
        }
        if canonical.to_str().is_none() {
            return Err(invalid("root", "must be valid UTF-8"));
        }
        let anchor = rustix::fs::open(
            &canonical,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| invalid("root", "cannot be opened without following symlinks"))?;
        verify_identity(&anchor, metadata.dev(), metadata.ino())
            .map_err(|_| invalid("root", "changed during validation"))?;
        Ok(Self {
            source_id,
            root: canonical,
            limits,
            anchor,
        })
    }

    /// Builds the source from the root handle pinned during validation.
    pub fn build(self) -> Result<DirectorySource, SignalSourceError> {
        let root = self.root.to_str().unwrap_or_default().to_string();
        Ok(DirectorySource {
            inner: Arc::new(Inner {
                source_id: self.source_id,
                root,
                limits: self.limits,
                anchor: self.anchor,
                counters: Mutex::new(ScanCounters::default()),
            }),
        })
    }
}

impl Clone for DirectorySource {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

/// One regular-file candidate collected during enumeration.
struct Candidate {
    rel_path: String,
    parent: String,
    name: CString,
    dev: u64,
    ino: u64,
    len: u64,
}

#[derive(Clone, Copy)]
struct DirectoryIdentity {
    dev: u64,
    ino: u64,
}

/// Result of opening and hashing one candidate.
enum ReadOutcome {
    /// The file was hashed within both budgets.
    Hashed {
        digest: [u8; 32],
        bytes: u64,
        mtime_millis: i64,
    },
    /// The file was skipped and counted; any bytes already read are still charged.
    Skipped { bytes: u64 },
    /// The remaining per-poll byte budget cannot hold this file; stop the scan here so the
    /// next poll resumes after the last processed file instead of reading a partial file.
    Budget,
}

impl DirectorySource {
    /// Blocking scan entry point; the caller owns the blocking task (RFC 0229 §4).
    ///
    /// Returns `Changed { budget_exhausted: true, .. }` with `resume_after` set to the last
    /// processed relative path when a read budget runs out; the next poll continues after that
    /// point, and the poll after a finished continuation is a full scan again. Enumeration
    /// beyond `max_dir_entries_per_poll` or `max_depth` is `TooLarge` and commits nothing.
    pub fn scan(&self, cursor: Option<&SourceCursor>) -> Result<SourcePoll, SignalSourceError> {
        let resume_after = cursor.and_then(|cursor| cursor.resume_after.clone());
        let mut counters = ScanCounters::default();
        let mut candidates = Vec::new();
        let mut directories = HashMap::new();
        self.enumerate(&mut candidates, &mut directories, &mut counters)?;
        // Byte order of the relative path, without locale, case folding or normalisation (A2).
        candidates.sort_unstable_by(|left, right| left.rel_path.cmp(&right.rel_path));

        let mut signals = Vec::new();
        let mut files = Vec::new();
        let mut manifest = Vec::new();
        let mut total_bytes = 0u64;
        let mut budget_exhausted = false;
        let mut last_processed: Option<String> = None;
        let mut parents = ParentCache::default();

        for candidate in &candidates {
            if resume_after
                .as_deref()
                .is_some_and(|point| candidate.rel_path.as_str() <= point)
            {
                continue;
            }
            if counters.files_read >= self.inner.limits.max_files_per_poll
                || total_bytes >= self.inner.limits.max_total_bytes
            {
                budget_exhausted = true;
                break;
            }
            let remaining = self.inner.limits.max_total_bytes - total_bytes;
            let allowance = self.file_cap().min(remaining);
            match self.read_candidate(
                candidate,
                &directories,
                &mut parents,
                &mut counters,
                allowance,
            ) {
                ReadOutcome::Hashed {
                    digest,
                    bytes,
                    mtime_millis,
                } => {
                    total_bytes += bytes;
                    counters.files_read += 1;
                    manifest.push(candidate.rel_path.as_str());
                    files.push(SignalFileState {
                        rel_path: candidate.rel_path.clone(),
                        mtime_millis,
                        len: bytes as i64,
                        digest,
                    });
                    if bytes > 0 {
                        signals.push(ExternalSignal {
                            source_id: self.inner.source_id.clone(),
                            key: candidate.rel_path.clone(),
                            content_digest: digest,
                            headline: sanitise_headline(
                                candidate.name.to_str().unwrap_or_default(),
                            ),
                            observed_at_millis: epoch_millis(),
                        });
                    }
                    last_processed = Some(candidate.rel_path.clone());
                }
                ReadOutcome::Skipped { bytes } => {
                    total_bytes += bytes;
                    // A skipped candidate is examined, not pending: advancing the checkpoint
                    // past it keeps a repeatedly failing file from starving every later file.
                    // It emits no row, so the leg stays placeable by the repository.
                    last_processed = Some(candidate.rel_path.clone());
                }
                ReadOutcome::Budget => {
                    // The scan stops here; the bytes already read are not committed and the
                    // next poll starts with a fresh budget.
                    budget_exhausted = true;
                    break;
                }
            }
        }
        *self.inner.counters.lock().unwrap() = counters;

        let manifest_digest = Sha256::digest(manifest.join("\n").as_bytes());
        let cursor = SourceCursor {
            value: manifest_digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            resume_after: if budget_exhausted {
                last_processed
            } else {
                None
            },
            ..Default::default()
        };
        if signals.is_empty() && !budget_exhausted {
            return Ok(SourcePoll::Unchanged { cursor, files });
        }
        Ok(SourcePoll::Changed {
            cursor,
            entries: signals,
            budget_exhausted,
            files,
        })
    }

    /// Largest file that can ever be hashed in one poll. A file above this is skipped instead
    /// of being retried forever when `max_total_bytes` is below `max_file_bytes`.
    fn file_cap(&self) -> u64 {
        self.inner
            .limits
            .max_file_bytes
            .min(self.inner.limits.max_total_bytes)
    }

    /// Walks the whole tree from the anchor with handle-relative, no-follow opens.
    fn enumerate(
        &self,
        candidates: &mut Vec<Candidate>,
        directories: &mut HashMap<String, DirectoryIdentity>,
        counters: &mut ScanCounters,
    ) -> Result<(), SignalSourceError> {
        let mut pending: VecDeque<(String, OwnedFd, usize)> = VecDeque::new();
        let root_stat =
            rustix::fs::fstat(&self.inner.anchor).map_err(|_| SignalSourceError::Transport {
                reason: "root handle cannot be inspected".to_string(),
            })?;
        directories.insert(
            String::new(),
            DirectoryIdentity {
                dev: root_stat.st_dev,
                ino: root_stat.st_ino,
            },
        );
        // `Dir::read_from` opens an independent descriptor of "." relative to this one, so
        // consecutive polls never share a directory-stream offset.
        let root = duplicate(&self.inner.anchor).map_err(|_| SignalSourceError::Transport {
            reason: "root handle cannot be duplicated".to_string(),
        })?;
        pending.push_back((String::new(), root, 0));
        let mut entries_seen = 0usize;

        while let Some((prefix, directory, depth)) = pending.pop_front() {
            let mut listing =
                Dir::read_from(&directory).map_err(|_| SignalSourceError::Transport {
                    reason: "directory listing failed".to_string(),
                })?;
            for entry in listing.by_ref() {
                let entry = entry.map_err(|_| SignalSourceError::Transport {
                    reason: "directory listing failed".to_string(),
                })?;
                entries_seen += 1;
                if entries_seen > self.inner.limits.max_dir_entries_per_poll {
                    return Err(SignalSourceError::TooLarge {
                        reason: "directory entries exceed max_dir_entries_per_poll".to_string(),
                    });
                }
                let name = entry.file_name();
                if name.to_bytes() == b"." || name.to_bytes() == b".." {
                    continue;
                }
                let Some(name_text) = name.to_str().ok() else {
                    counters.skipped_non_utf8_name += 1;
                    continue;
                };
                let rel_path = if prefix.is_empty() {
                    name_text.to_string()
                } else {
                    format!("{prefix}/{name_text}")
                };
                let stat = match rustix::fs::statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(stat) => stat,
                    Err(_) => {
                        counters.skipped_special += 1;
                        continue;
                    }
                };
                match FileType::from_raw_mode(stat.st_mode) {
                    FileType::RegularFile => candidates.push(Candidate {
                        rel_path,
                        parent: prefix.clone(),
                        name: name.to_owned(),
                        dev: stat.st_dev,
                        ino: stat.st_ino,
                        len: stat.st_size.max(0) as u64,
                    }),
                    FileType::Directory => {
                        if depth + 1 > self.inner.limits.max_depth {
                            return Err(SignalSourceError::TooLarge {
                                reason: "directory depth exceeds max_depth".to_string(),
                            });
                        }
                        match open_child(&directory, name, OFlags::DIRECTORY).and_then(|child| {
                            verify_identity(&child, stat.st_dev, stat.st_ino)?;
                            Ok(child)
                        }) {
                            Ok(child) => {
                                directories.insert(
                                    rel_path.clone(),
                                    DirectoryIdentity {
                                        dev: stat.st_dev,
                                        ino: stat.st_ino,
                                    },
                                );
                                pending.push_back((rel_path, child, depth + 1));
                            }
                            Err(_) => counters.skipped_special += 1,
                        }
                    }
                    // Symlinks, sockets, FIFOs and devices are never opened.
                    _ => counters.skipped_special += 1,
                }
            }
        }
        Ok(())
    }

    /// Opens one candidate relative to its parent handle and reads it when the identity holds.
    ///
    /// `allowance` is the smaller of the per-file cap and the remaining per-poll byte budget;
    /// every read is bounded by it, so neither budget is ever exceeded, not even by one buffer
    /// when the file grows after the metadata check.
    fn read_candidate(
        &self,
        candidate: &Candidate,
        directories: &HashMap<String, DirectoryIdentity>,
        parents: &mut ParentCache,
        counters: &mut ScanCounters,
        allowance: u64,
    ) -> ReadOutcome {
        let file_cap = self.file_cap();
        if candidate.len > file_cap {
            counters.skipped_too_large += 1;
            return ReadOutcome::Skipped { bytes: 0 };
        }
        if candidate.len > allowance {
            return ReadOutcome::Budget;
        }
        let parent = match parents.open(&self.inner.anchor, &candidate.parent, directories) {
            Ok(parent) => parent,
            Err(_) => {
                counters.skipped_special += 1;
                return ReadOutcome::Skipped { bytes: 0 };
            }
        };
        let file = match open_child(&parent, &candidate.name, OFlags::NONBLOCK) {
            Ok(file) => file,
            Err(_) => {
                counters.skipped_special += 1;
                return ReadOutcome::Skipped { bytes: 0 };
            }
        };
        let stat = match rustix::fs::fstat(&file) {
            Ok(stat) => stat,
            Err(_) => {
                counters.skipped_special += 1;
                return ReadOutcome::Skipped { bytes: 0 };
            }
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_dev != candidate.dev
            || stat.st_ino != candidate.ino
        {
            counters.skipped_special += 1;
            return ReadOutcome::Skipped { bytes: 0 };
        }
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            // Never read beyond either budget. The final metadata check detects growth without
            // consuming a probe byte that the poll cannot account for.
            let remaining = allowance - total;
            let want = usize::try_from(remaining)
                .unwrap_or(usize::MAX)
                .min(buffer.len());
            if want == 0 {
                break;
            }
            match rustix::io::read(&file, &mut buffer[..want]) {
                Ok(0) => break,
                Ok(count) => {
                    total += count as u64;
                    hasher.update(&buffer[..count]);
                }
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => {
                    counters.skipped_special += 1;
                    return ReadOutcome::Skipped { bytes: total };
                }
            }
        }
        let final_stat = match rustix::fs::fstat(&file) {
            Ok(stat) => stat,
            Err(_) => {
                counters.skipped_special += 1;
                return ReadOutcome::Skipped { bytes: total };
            }
        };
        let final_len = final_stat.st_size.max(0) as u64;
        if final_len > allowance {
            if allowance < file_cap {
                return ReadOutcome::Budget;
            }
            counters.skipped_too_large += 1;
            return ReadOutcome::Skipped { bytes: total };
        }
        if final_len != total
            || final_stat.st_dev != candidate.dev
            || final_stat.st_ino != candidate.ino
            || final_stat.st_mtime != stat.st_mtime
            || final_stat.st_mtime_nsec != stat.st_mtime_nsec
        {
            counters.skipped_special += 1;
            return ReadOutcome::Skipped { bytes: total };
        }
        ReadOutcome::Hashed {
            digest: hasher.finalize().into(),
            bytes: total,
            mtime_millis: stat_millis(&final_stat),
        }
    }
}

/// Re-opens the parent chain from the anchor, caching the most recent chain.
#[derive(Default)]
struct ParentCache {
    prefix: Option<String>,
    chain: Vec<OwnedFd>,
}

impl ParentCache {
    fn open(
        &mut self,
        anchor: &OwnedFd,
        parent: &str,
        directories: &HashMap<String, DirectoryIdentity>,
    ) -> std::io::Result<OwnedFd> {
        if self.prefix.as_deref() != Some(parent) {
            let mut chain = Vec::new();
            let mut current = duplicate(anchor)?;
            if !parent.is_empty() {
                let mut prefix = String::new();
                for component in parent.split('/') {
                    let name = CString::new(component)
                        .map_err(|_| std::io::Error::other("invalid component"))?;
                    current = open_child(&current, &name, OFlags::DIRECTORY)?;
                    if !prefix.is_empty() {
                        prefix.push('/');
                    }
                    prefix.push_str(component);
                    let expected = directories
                        .get(&prefix)
                        .ok_or_else(|| std::io::Error::other("unknown parent directory"))?;
                    verify_identity(&current, expected.dev, expected.ino)?;
                    chain.push(duplicate(&current)?);
                }
            } else {
                chain.push(duplicate(&current)?);
            }
            self.prefix = Some(parent.to_string());
            self.chain = chain;
        }
        duplicate(
            self.chain
                .last()
                .ok_or_else(|| std::io::Error::other("empty chain"))?,
        )
    }
}

fn duplicate(fd: &OwnedFd) -> std::io::Result<OwnedFd> {
    Ok(rustix::io::dup(fd)?)
}

fn open_child(directory: impl AsFd, name: &CStr, extra: OFlags) -> std::io::Result<OwnedFd> {
    Ok(rustix::fs::openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | extra,
        Mode::empty(),
    )?)
}

fn verify_identity(
    directory: impl AsFd,
    expected_dev: u64,
    expected_ino: u64,
) -> std::io::Result<()> {
    let actual = rustix::fs::fstat(directory)?;
    if actual.st_dev != expected_dev || actual.st_ino != expected_ino {
        return Err(std::io::Error::other("directory identity changed"));
    }
    Ok(())
}

fn stat_millis(stat: &Stat) -> i64 {
    stat.st_mtime.saturating_mul(1000) + (stat.st_mtime_nsec as i64) / 1_000_000
}

fn epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
