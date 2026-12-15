// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! SQLite one-shot sandbox-ticket adapter (spec section 10.5).

use async_trait::async_trait;
use sqlx::SqlitePool;

use crate::adapters::storage::sqlite::{begin_immediate, busy_as_conflict};
use crate::contracts::errors::{ApprovalError, StorageError};
use crate::contracts::models::ApprovalId;
use crate::contracts::ports::{SandboxTicket, SandboxTicketRepository, TicketBinding};

/// Issues and atomically consumes durable one-shot tickets.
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
        StorageError::Conflict { .. } => ApprovalError::AlreadyConsumed {
            approval_id: ticket_id.to_string(),
        },
        other => panic!("unexpected storage failure: {other}"),
    }
}

#[async_trait]
impl SandboxTicketRepository for SqliteSandboxTicketRepository {
    async fn issue(&self, ticket: SandboxTicket) -> Result<(), ApprovalError> {
        let mut tx = begin_immediate(&self.pool)
            .await
            .map_err(|error| storage_to_ticket(error, ticket.id.as_str()))?;
        sqlx::query(
            "INSERT INTO sandbox_tickets (id, approval_id, attempt_id, expires_at, consumed_at)
             VALUES (?, ?, ?, ?, NULL)",
        )
        .bind(ticket.id.as_str())
        .bind(ticket.approval_id.as_str())
        .bind(ticket.attempt_id.as_str())
        .bind(ticket.expires_at_millis as i64)
        .execute(&mut *tx)
        .await
        .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket.id.as_str()))?;
        tx.commit()
            .await
            .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket.id.as_str()))?;
        Ok(())
    }

    async fn consume(&self, binding: &TicketBinding) -> Result<ApprovalId, ApprovalError> {
        let ticket_id = binding.ticket_id.as_str();
        let mut tx = begin_immediate(&self.pool)
            .await
            .map_err(|error| storage_to_ticket(error, ticket_id))?;
        let row = sqlx::query_as::<_, (String, String, String, Option<i64>, i64)>(
            "SELECT t.approval_id, t.attempt_id, a.task_id, t.consumed_at, t.expires_at \
             FROM sandbox_tickets t JOIN approvals a ON a.id = t.approval_id WHERE t.id = ?",
        )
        .bind(ticket_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
        let Some((approval_id, attempt_id, task_id, consumed_at, expires_at)) = row else {
            tx.rollback()
                .await
                .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
            return Err(ApprovalError::NotFound {
                approval_id: ticket_id.to_string(),
            });
        };
        if approval_id != binding.approval_id.as_str()
            || task_id != binding.task_id.as_str()
            || attempt_id != binding.attempt_id.as_str()
            || binding.tool_name.is_empty()
            || binding.args_hash.is_empty()
            || binding.workdir.is_empty()
            || binding.snapshot_hash.is_empty()
        {
            return Err(ApprovalError::HashMismatch {
                approval_id: approval_id.clone(),
            });
        }
        if consumed_at.is_some() {
            tx.rollback()
                .await
                .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
            return Err(ApprovalError::AlreadyConsumed { approval_id });
        }
        let now = binding.now_millis.min(i64::MAX as u64) as i64;
        if expires_at <= now {
            tx.rollback()
                .await
                .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
            return Err(ApprovalError::Expired { approval_id });
        }
        let updated = sqlx::query(
            "UPDATE sandbox_tickets SET consumed_at = ? WHERE id = ? AND consumed_at IS NULL",
        )
        .bind(now)
        .bind(ticket_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?
        .rows_affected();
        if updated != 1 {
            tx.rollback()
                .await
                .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
            return Err(ApprovalError::AlreadyConsumed {
                approval_id: approval_id.clone(),
            });
        }
        tx.commit()
            .await
            .map_err(|error| storage_to_ticket(busy_as_conflict(error), ticket_id))?;
        Ok(ApprovalId::new(approval_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::models::TaskId;
    use sqlx::migrate;
    use tempfile::TempDir;

    async fn repository() -> (SqliteSandboxTicketRepository, TempDir) {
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
        (SqliteSandboxTicketRepository::new(pool), temp)
    }

    fn ticket(id: &str, expires_at: i64) -> SandboxTicket {
        SandboxTicket {
            id: id.to_string(),
            approval_id: ApprovalId::new("approval"),
            attempt_id: crate::contracts::models::AttemptId::new("attempt"),
            expires_at_millis: expires_at as u64,
        }
    }

    fn binding(id: &str) -> TicketBinding {
        TicketBinding {
            ticket_id: id.to_string(),
            task_id: TaskId::new("task"),
            attempt_id: crate::contracts::models::AttemptId::new("attempt"),
            approval_id: ApprovalId::new("approval"),
            tool_name: "write_file".to_string(),
            args_hash: "args".to_string(),
            workdir: ".".to_string(),
            snapshot_hash: "snapshot".to_string(),
            allow_network: false,
            now_millis: 10_000,
        }
    }

    #[tokio::test]
    async fn consumes_a_ticket_exactly_once() {
        let (repository, _temp) = repository().await;
        repository
            .issue(ticket("ticket", 40_000))
            .await
            .expect("issue ticket");
        assert_eq!(
            repository
                .consume(&binding("ticket"))
                .await
                .expect("consume ticket"),
            ApprovalId::new("approval")
        );
        assert!(matches!(
            repository.consume(&binding("ticket")).await,
            Err(ApprovalError::AlreadyConsumed { .. })
        ));
    }
}
