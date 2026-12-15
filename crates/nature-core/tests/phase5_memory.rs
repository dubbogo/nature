// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 5 Markdown memory acceptance tests (spec §13).

use std::sync::Arc;

use nature_core::{
    adapters::memory::markdown::MarkdownMemoryRepository,
    contracts::{
        errors::MemoryError,
        memory::{MemoryKind, MemoryStatus, MemoryWrite},
        ports::MemoryRepository,
    },
    runtime::memory_manager::MemoryManager,
};
use tempfile::TempDir;

fn write(kind: MemoryKind, title: &str, body: &str) -> MemoryWrite {
    MemoryWrite {
        kind,
        title: title.to_string(),
        body: body.to_string(),
        source: "user:test".to_string(),
        status: MemoryStatus::Pending,
    }
}

#[tokio::test]
async fn markdown_is_authoritative_and_the_index_is_rebuildable() {
    let temp = TempDir::new().expect("temporary directory");
    let repository = MarkdownMemoryRepository::open(temp.path())
        .await
        .expect("open repository");
    let manager = MemoryManager::new(Arc::new(repository), Vec::new());
    let record = manager
        .write_confirmed(
            "core-memory".to_string(),
            write(
                MemoryKind::Core,
                "Core fact",
                "Uses Markdown as source of truth",
            ),
            1,
        )
        .await
        .expect("write memory");
    assert_eq!(record.status, MemoryStatus::Confirmed);
    assert!(temp.path().join("core-memory.md").exists());

    let hits = manager.search("markdown truth", 5).await.expect("search");
    assert_eq!(hits.len(), 1);
    let reopened = MarkdownMemoryRepository::open(temp.path())
        .await
        .expect("reopen repository");
    let count = reopened.reindex().await.expect("rebuild index");
    assert_eq!(count, 1);
}

#[tokio::test]
async fn archive_and_forget_remove_active_memory_but_preserve_audit_semantics() {
    let temp = TempDir::new().expect("temporary directory");
    let repository = MarkdownMemoryRepository::open(temp.path())
        .await
        .expect("open repository");
    let manager = MemoryManager::new(Arc::new(repository), Vec::new());
    manager
        .write_confirmed(
            "lesson-1".to_string(),
            write(
                MemoryKind::Lesson,
                "Lesson",
                "Do not repeat unsafe commands",
            ),
            1,
        )
        .await
        .expect("write lesson");
    let archived = manager
        .archive("lesson-1", 2)
        .await
        .expect("archive lesson");
    assert!(temp.path().join("archive").join("lesson-1.md").exists());
    assert!(!temp.path().join("lessons").join("lesson-1.md").exists());
    assert_eq!(archived.kind, MemoryKind::Archive);

    manager.forget("lesson-1").await.expect("forget lesson");
    assert!(!temp.path().join("archive").join("lesson-1.md").exists());
}

#[tokio::test]
async fn agent_proposals_and_dlp_hits_do_not_become_confirmed_long_term_facts() {
    let temp = TempDir::new().expect("temporary directory");
    let repository = MarkdownMemoryRepository::open(temp.path())
        .await
        .expect("open repository");
    let manager = MemoryManager::new(Arc::new(repository), vec!["SECRET_TOKEN".to_string()]);
    let proposal = manager
        .propose(
            "project-1".to_string(),
            write(
                MemoryKind::Project,
                "Proposal",
                "Agent inferred this preference",
            ),
            1,
        )
        .await
        .expect("write proposal");
    assert_eq!(proposal.status, MemoryStatus::Pending);

    let denied = manager
        .propose(
            "project-2".to_string(),
            write(
                MemoryKind::Project,
                "Denied",
                "SECRET_TOKEN must not persist",
            ),
            2,
        )
        .await;
    assert_eq!(
        denied.unwrap_err(),
        MemoryError::DlpDenied {
            reason: "content contains denied pattern 'SECRET_TOKEN'".to_string()
        }
    );
}
