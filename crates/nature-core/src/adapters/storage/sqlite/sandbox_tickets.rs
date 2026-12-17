// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! SQLite one-shot sandbox-ticket adapter (spec section 10.5).
//!
//! Tickets are only issued here. Consumption lives exclusively in
//! [`crate::adapters::storage::sqlite::ledger::SqliteOperationLedger::begin_execution`], which
//! burns the ticket and moves the Operation to `Executing` in one `BEGIN IMMEDIATE` transaction,
//! so no path can spend a ticket without starting the side effect it authorizes.

use async_trait::async_trait;
use sqlx::SqlitePool;

use crate::adapters::storage::sqlite::{begin_immediate, busy_as_conflict};
use crate::contracts::errors::{ApprovalError, StorageError};
use crate::contracts::ports::{SandboxTicket, SandboxTicketRepository, TicketBinding};

/// Persisted marker of a ticket issued with the complete Phase 18 binding. Legacy rows keep the
/// migration default `0` and are therefore never consumable.
const BINDING_VERSION: i64 = 1;

/// Issues durable one-shot tickets.
#[derive(Debug)]
pub struct SqliteSandboxTicketRepository {
    pool: SqlitePool,
}

impl SqliteSandboxTicketRepository {
    /// Creates an adapter over the supplied pool.
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

fn storage_to_ticket(error: StorageError, ticket_id: &str) -> ApprovalError {
    match error {
        StorageError::Conflict { resource } => ApprovalError::AlreadyConsumed {
            approval_id: format!("{ticket_id} ({resource})"),
        },
        other => ApprovalError::Storage(other),
    }
}

fn incomplete(ticket_id: &str, binding: &TicketBinding) -> Result<(), ApprovalError> {
    let complete = !binding.task_id.as_str().is_empty()
        && !binding.attempt_id.as_str().is_empty()
        && !binding.approval_id.as_str().is_empty()
        && !binding.operation_id.as_str().is_empty()
        && !binding.session_id.trim().is_empty()
        && !binding.tool_name.trim().is_empty()
        && !binding.args_hash.trim().is_empty()
        && !binding.workdir.trim().is_empty()
        && !binding.snapshot_hash.trim().is_empty();
    if complete {
        Ok(())
    } else {
        Err(ApprovalError::IncompleteBinding {
            ticket_id: ticket_id.to_string(),
        })
    }
}

#[async_trait]
impl SandboxTicketRepository for SqliteSandboxTicketRepository {
    async fn issue(&self, ticket: SandboxTicket) -> Result<(), ApprovalError> {
        let ticket_id = ticket.id.as_str();
        let approval_id = ticket.binding.approval_id.as_str();
        incomplete(ticket_id, &ticket.binding)?;
        let mut tx = begin_immediate(&self.pool)
            .await
            .map_err(|error| storage_to_ticket(error, ticket_id))?;
        let approval = sqlx::query_as::<_, (String, String, String)>(
            "SELECT task_id, attempt_id, status FROM approvals WHERE id = ?",
        )
        .bind(approval_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
        let Some((task_id, attempt_id, status)) = approval else {
            tx.rollback()
                .await
                .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
            return Err(ApprovalError::NotFound {
                approval_id: approval_id.to_string(),
            });
        };
        if task_id != ticket.binding.task_id.as_str()
            || attempt_id != ticket.binding.attempt_id.as_str()
        {
            tx.rollback()
                .await
                .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
            return Err(ApprovalError::HashMismatch {
                approval_id: approval_id.to_string(),
            });
        }
        if status != "approved" {
            tx.rollback()
                .await
                .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
            return Err(ApprovalError::IllegalTransition {
                approval_id: approval_id.to_string(),
                from: "requested",
                to: "approved",
            });
        }
        sqlx::query(
            "INSERT INTO sandbox_tickets
             (id, approval_id, attempt_id, task_id, operation_id, session_id, tool_name,
              args_hash, workdir, snapshot_hash, allow_network, binding_version,
              expires_at, consumed_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(ticket_id)
        .bind(approval_id)
        .bind(ticket.binding.attempt_id.as_str())
        .bind(ticket.binding.task_id.as_str())
        .bind(ticket.binding.operation_id.as_str())
        .bind(&ticket.binding.session_id)
        .bind(&ticket.binding.tool_name)
        .bind(&ticket.binding.args_hash)
        .bind(&ticket.binding.workdir)
        .bind(&ticket.binding.snapshot_hash)
        .bind(i64::from(ticket.binding.allow_network))
        .bind(BINDING_VERSION)
        .bind(ticket.expires_at_millis as i64)
        .execute(&mut *tx)
        .await
        .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
        tx.commit()
            .await
            .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::models::{AttemptId, OperationId, TaskId};
    use sqlx::migrate;
    use tempfile::TempDir;

    async fn repository() -> (SqliteSandboxTicketRepository, SqlitePool, TempDir) {
        let temp = TempDir::new().expect("temporary directory");
        let pool = crate::adapters::storage::sqlite::open(&temp.path().join("nature.db"))
            .await
            .expect("open SQLite");
        migrate!("./migrations")
            .run(&pool)
            .await
            .expect("run migrations");
        sqlx::query("INSERT INTO sessions (id, created_at) VALUES ('session', 1)")
            .execute(&pool)
            .await
            .expect("seed session");
        sqlx::query("INSERT INTO tasks (id, status, updated_at) VALUES ('task', 'running', 1)")
            .execute(&pool)
            .await
            .expect("seed task");
        sqlx::query(
            "INSERT INTO attempts (id, task_id, session_id, reason, started_at) \
             VALUES ('attempt', 'task', 'session', 'initial', 1)",
        )
        .execute(&pool)
        .await
        .expect("seed attempt");
        sqlx::query(
            "INSERT INTO approvals
             (id, task_id, attempt_id, status, worktree_head, snapshot_hash, created_at)
             VALUES ('approval', 'task', 'attempt', 'approved', 'head', 'snapshot', 1)",
        )
        .execute(&pool)
        .await
        .expect("seed approval");
        (SqliteSandboxTicketRepository::new(pool.clone()), pool, temp)
    }

    fn binding() -> TicketBinding {
        TicketBinding {
            task_id: TaskId::new("task"),
            attempt_id: AttemptId::new("attempt"),
            approval_id: crate::contracts::models::ApprovalId::new("approval"),
            operation_id: OperationId::new("operation"),
            session_id: "session".to_string(),
            tool_name: "write_file".to_string(),
            args_hash: "args".to_string(),
            workdir: ".".to_string(),
            snapshot_hash: "snapshot".to_string(),
            allow_network: false,
        }
    }

    fn ticket(id: &str, expires_at: i64) -> SandboxTicket {
        SandboxTicket {
            id: id.to_string(),
            binding: binding(),
            expires_at_millis: expires_at as u64,
        }
    }

    async fn ticket_count(pool: &SqlitePool) -> i64 {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sandbox_tickets")
            .fetch_one(pool)
            .await
            .expect("count tickets")
    }

    #[tokio::test]
    async fn issues_a_fully_bound_ticket() {
        let (repository, pool, _temp) = repository().await;
        repository
            .issue(ticket("ticket", 40_000))
            .await
            .expect("issue ticket");
        let bound = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sandbox_tickets WHERE id = 'ticket' AND task_id = 'task' \
             AND operation_id = 'operation' AND session_id = 'session' \
             AND tool_name = 'write_file' AND args_hash = 'args' AND workdir = '.' \
             AND snapshot_hash = 'snapshot' AND allow_network = 0 AND binding_version = 1 \
             AND consumed_at IS NULL",
        )
        .fetch_one(&pool)
        .await
        .expect("count bound tickets");
        assert_eq!(bound, 1);
    }

    #[tokio::test]
    async fn rejects_an_incomplete_binding_before_writing() {
        let (repository, pool, _temp) = repository().await;
        let mut incomplete_ticket = ticket("ticket", 40_000);
        incomplete_ticket.binding.operation_id = OperationId::new("");
        assert!(matches!(
            repository.issue(incomplete_ticket).await,
            Err(ApprovalError::IncompleteBinding { .. })
        ));
        assert_eq!(ticket_count(&pool).await, 0);
    }

    #[tokio::test]
    async fn rejects_a_ticket_for_a_foreign_or_undecided_approval() {
        let (repository, pool, _temp) = repository().await;
        sqlx::query("UPDATE approvals SET status = 'requested' WHERE id = 'approval'")
            .execute(&pool)
            .await
            .expect("undo decision");
        assert!(matches!(
            repository.issue(ticket("ticket", 40_000)).await,
            Err(ApprovalError::IllegalTransition { .. })
        ));
        let mut foreign = ticket("ticket", 40_000);
        foreign.binding.task_id = TaskId::new("other");
        assert!(matches!(
            repository.issue(foreign).await,
            Err(ApprovalError::HashMismatch { .. })
        ));
        assert_eq!(ticket_count(&pool).await, 0);
    }
}
