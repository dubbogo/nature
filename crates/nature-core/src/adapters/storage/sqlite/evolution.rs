// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! SQLite evolution ledger (RFC 0268 sections 1 and 5).
//!
//! Every state change and its audit row are written inside one `BEGIN IMMEDIATE` transaction.
//! The audit table is insert-only here and rejects UPDATE/DELETE at the database level.

use async_trait::async_trait;
use sqlx::SqlitePool;

use crate::contracts::errors::StorageError;
use crate::contracts::evolution::{
    EvolutionAuditEvent, EvolutionRecord, EvolutionRepository, EvolutionRequest, EvolutionStatus,
    EvolutionTarget, EvolutionTier, RequestId,
};
use crate::kernel::json_digest::canonical_json;

use super::{begin_immediate, busy_as_conflict};

fn corrupted(reason: &str) -> StorageError {
    StorageError::Corrupt {
        reason: reason.to_string(),
    }
}

fn precondition(reason: impl Into<String>) -> StorageError {
    StorageError::PreconditionFailed {
        reason: reason.into(),
    }
}

fn not_found(request_id: &RequestId) -> StorageError {
    StorageError::NotFound {
        entity: "evolution request".to_string(),
        id: request_id.as_str().to_string(),
    }
}

fn status_conflict(request_id: &RequestId) -> StorageError {
    StorageError::Conflict {
        resource: format!("evolution request {} status", request_id.as_str()),
    }
}

/// Classifies a failed write: lock contention and unique constraints are conflicts.
fn write_error(error: sqlx::Error) -> StorageError {
    match &error {
        sqlx::Error::Database(database_error) if database_error.is_unique_violation() => {
            StorageError::Conflict {
                resource: "evolution request id".to_string(),
            }
        }
        _ => busy_as_conflict(error),
    }
}

/// Canonical JSON of a domain value; serialization cannot fail for these types.
fn canonical_payload<T: serde::Serialize>(value: &T) -> Result<String, StorageError> {
    let json = serde_json::to_value(value).map_err(|_| corrupted("evolution payload"))?;
    Ok(canonical_json(&json))
}

fn parse_tier(value: String) -> Result<EvolutionTier, StorageError> {
    EvolutionTier::parse(&value).ok_or_else(|| corrupted("evolution request tier is invalid"))
}

fn parse_status(value: String) -> Result<EvolutionStatus, StorageError> {
    EvolutionStatus::parse(&value).ok_or_else(|| corrupted("evolution request status is invalid"))
}

fn parse_target(kind: &str, payload: &str) -> Result<EvolutionTarget, StorageError> {
    let json: serde_json::Value =
        serde_json::from_str(payload).map_err(|_| corrupted("evolution target payload"))?;
    let target: EvolutionTarget =
        serde_json::from_value(json).map_err(|_| corrupted("evolution target payload"))?;
    if target.kind() != kind {
        return Err(corrupted(
            "evolution target kind does not match its payload",
        ));
    }
    Ok(target)
}

async fn insert_audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    request_id: &RequestId,
    event: &EvolutionAuditEvent,
    at_millis: i64,
) -> Result<(), StorageError> {
    sqlx::query(
        "INSERT INTO evolution_audit (request_id, event, payload, at_millis) VALUES (?, ?, ?, ?)",
    )
    .bind(request_id.as_str())
    .bind(event.name())
    .bind(canonical_payload(event)?)
    .bind(at_millis)
    .execute(&mut **tx)
    .await
    .map_err(write_error)?;
    Ok(())
}

/// SQLite implementation of [`EvolutionRepository`].
#[derive(Debug, Clone)]
pub struct SqliteEvolutionRepository {
    pool: SqlitePool,
}

impl SqliteEvolutionRepository {
    /// Creates the repository over an already migrated pool.
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl EvolutionRepository for SqliteEvolutionRepository {
    async fn create(&self, request: EvolutionRequest) -> Result<(), StorageError> {
        if let Some(reason) = request.creation_violation() {
            return Err(precondition(reason));
        }
        let request_id = request.request_id.clone();
        let mut tx = begin_immediate(&self.pool).await?;
        let existing = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM evolution_requests WHERE request_id = ?",
        )
        .bind(request_id.as_str())
        .fetch_one(&mut *tx)
        .await
        .map_err(busy_as_conflict)?;
        if existing != 0 {
            tx.rollback().await.map_err(busy_as_conflict)?;
            return Err(StorageError::Conflict {
                resource: "evolution request id".to_string(),
            });
        }
        let target_payload = canonical_payload(&request.target)?;
        let event = EvolutionAuditEvent::RequestCreated {
            tier: request.tier,
            authorization_ref: request.authorization_ref.clone(),
        };
        // The audit row goes first so a failed request insert must roll it back.
        insert_audit(&mut tx, &request_id, &event, request.created_at_millis).await?;
        sqlx::query(
            "INSERT INTO evolution_requests
                 (request_id, tier, status, target_kind, target_payload, stable_commit,
                  authorization_ref, created_at_millis, updated_at_millis)
             VALUES (?, ?, 'Requested', ?, ?, ?, ?, ?, ?)",
        )
        .bind(request_id.as_str())
        .bind(request.tier.as_str())
        .bind(request.target.kind())
        .bind(target_payload)
        .bind(request.stable_commit.as_deref())
        .bind(request.authorization_ref.as_str())
        .bind(request.created_at_millis)
        .bind(request.created_at_millis)
        .execute(&mut *tx)
        .await
        .map_err(write_error)?;
        tx.commit().await.map_err(busy_as_conflict)
    }

    async fn get(&self, request_id: &RequestId) -> Result<EvolutionRecord, StorageError> {
        let row =
            sqlx::query_as::<_, (String, String, String, String, Option<String>, String, i64)>(
                "SELECT tier, status, target_kind, target_payload, stable_commit,
                    authorization_ref, created_at_millis
             FROM evolution_requests WHERE request_id = ?",
            )
            .bind(request_id.as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(busy_as_conflict)?
            .ok_or_else(|| not_found(request_id))?;
        let (
            tier,
            status,
            target_kind,
            target_payload,
            stable_commit,
            authorization_ref,
            created_at_millis,
        ) = row;
        let tier = parse_tier(tier)?;
        let target = parse_target(&target_kind, &target_payload)?;
        Ok(EvolutionRecord {
            request: EvolutionRequest {
                request_id: request_id.clone(),
                tier,
                target,
                stable_commit,
                authorization_ref,
                created_at_millis,
            },
            status: parse_status(status)?,
        })
    }

    async fn record_status(
        &self,
        request_id: &RequestId,
        expected: EvolutionStatus,
        next: EvolutionStatus,
        event: EvolutionAuditEvent,
        at_millis: i64,
    ) -> Result<(), StorageError> {
        let mut tx = begin_immediate(&self.pool).await?;
        let stored = sqlx::query_scalar::<_, String>(
            "SELECT status FROM evolution_requests WHERE request_id = ?",
        )
        .bind(request_id.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(busy_as_conflict)?;
        match stored {
            None => {
                tx.rollback().await.map_err(busy_as_conflict)?;
                return Err(not_found(request_id));
            }
            Some(stored) if stored != expected.as_str() => {
                tx.rollback().await.map_err(busy_as_conflict)?;
                return Err(status_conflict(request_id));
            }
            _ => {}
        }
        let changed = sqlx::query(
            "UPDATE evolution_requests
             SET status = ?, updated_at_millis = ?
             WHERE request_id = ? AND status = ?",
        )
        .bind(next.as_str())
        .bind(at_millis)
        .bind(request_id.as_str())
        .bind(expected.as_str())
        .execute(&mut *tx)
        .await
        .map_err(busy_as_conflict)?
        .rows_affected();
        if changed != 1 {
            tx.rollback().await.map_err(busy_as_conflict)?;
            return Err(status_conflict(request_id));
        }
        insert_audit(&mut tx, request_id, &event, at_millis).await?;
        tx.commit().await.map_err(busy_as_conflict)
    }

    async fn change_tier(
        &self,
        request_id: &RequestId,
        next: EvolutionTier,
        authorization_ref: String,
        at_millis: i64,
    ) -> Result<(), StorageError> {
        if authorization_ref.trim().is_empty() {
            return Err(precondition("tier change requires a new authorization_ref"));
        }
        let mut tx = begin_immediate(&self.pool).await?;
        let stored = sqlx::query_scalar::<_, String>(
            "SELECT tier FROM evolution_requests WHERE request_id = ?",
        )
        .bind(request_id.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(busy_as_conflict)?;
        let Some(stored) = stored else {
            tx.rollback().await.map_err(busy_as_conflict)?;
            return Err(not_found(request_id));
        };
        let from = parse_tier(stored)?;
        if from == next {
            tx.rollback().await.map_err(busy_as_conflict)?;
            return Err(precondition("tier change must select a different tier"));
        }
        let event = match next.cmp(&from) {
            std::cmp::Ordering::Greater => EvolutionAuditEvent::TierEscalated {
                from,
                to: next,
                authorization_ref: authorization_ref.clone(),
            },
            _ => EvolutionAuditEvent::TierDeescalated {
                from,
                to: next,
                authorization_ref: authorization_ref.clone(),
            },
        };
        sqlx::query(
            "UPDATE evolution_requests
             SET tier = ?, status = 'AwaitingApproval', authorization_ref = ?, updated_at_millis = ?
             WHERE request_id = ?",
        )
        .bind(next.as_str())
        .bind(authorization_ref.as_str())
        .bind(at_millis)
        .bind(request_id.as_str())
        .execute(&mut *tx)
        .await
        .map_err(busy_as_conflict)?;
        insert_audit(&mut tx, request_id, &event, at_millis).await?;
        tx.commit().await.map_err(busy_as_conflict)
    }

    async fn list_audit(
        &self,
        request_id: &RequestId,
    ) -> Result<Vec<EvolutionAuditEvent>, StorageError> {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT event, payload FROM evolution_audit WHERE request_id = ? ORDER BY id",
        )
        .bind(request_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(busy_as_conflict)?;
        rows.into_iter()
            .map(|(event, payload)| {
                let parsed: EvolutionAuditEvent = serde_json::from_str(&payload)
                    .map_err(|_| corrupted("evolution audit payload"))?;
                if parsed.name() != event {
                    return Err(corrupted("evolution audit event name does not match"));
                }
                Ok(parsed)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{migration_delta_after_second_run, open};
    use super::*;
    use crate::contracts::evolution::EvolutionAuditEvent;
    use tempfile::TempDir;

    async fn pool() -> (TempDir, SqlitePool) {
        let temp = TempDir::new().expect("create temporary directory");
        let pool = open(&temp.path().join("nature.db"))
            .await
            .expect("open SQLite pool");
        migration_delta_after_second_run(&pool)
            .await
            .expect("run migrations");
        (temp, pool)
    }

    fn request(id: &str, tier: EvolutionTier, authorization_ref: &str) -> EvolutionRequest {
        let target = match tier {
            EvolutionTier::L1 => EvolutionTarget::Skill {
                slug: "slug".to_string(),
                relative_path: "SKILL.md".to_string(),
                content_sha256: "a".repeat(64),
            },
            EvolutionTier::L2 => EvolutionTarget::Tool {
                directory: "tools/demo".to_string(),
                entry_point: "run.py".to_string(),
            },
            EvolutionTier::L3 => EvolutionTarget::CorePatch {
                paths: vec!["crates/nature-core/src/runtime/mod.rs".to_string()],
            },
        };
        EvolutionRequest {
            request_id: RequestId::new(id),
            tier,
            target,
            stable_commit: (tier == EvolutionTier::L3).then(|| "b".repeat(40)),
            authorization_ref: authorization_ref.to_string(),
            created_at_millis: 10,
        }
    }

    async fn audit_count(pool: &SqlitePool) -> i64 {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM evolution_audit")
            .fetch_one(pool)
            .await
            .expect("count audit")
    }

    #[tokio::test]
    async fn create_and_get_round_trip() {
        let (_temp, pool) = pool().await;
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let expected = request("request", EvolutionTier::L3, "approval-1");
        repository
            .create(expected.clone())
            .await
            .expect("create request");
        let record = repository
            .get(&expected.request_id)
            .await
            .expect("get request");
        assert_eq!(record.request, expected);
        assert_eq!(record.status, EvolutionStatus::Requested);
        assert_eq!(
            repository
                .list_audit(&expected.request_id)
                .await
                .expect("list audit"),
            vec![EvolutionAuditEvent::RequestCreated {
                tier: EvolutionTier::L3,
                authorization_ref: "approval-1".to_string(),
            }]
        );
        assert!(matches!(
            repository.get(&RequestId::new("missing")).await,
            Err(StorageError::NotFound { .. })
        ));
    }

    #[tokio::test]
    async fn create_rolls_back_audit_when_request_insert_fails() {
        let (_temp, pool) = pool().await;
        sqlx::query(
            "CREATE TRIGGER block_request BEFORE INSERT ON evolution_requests
             BEGIN SELECT RAISE(ABORT, 'blocked'); END",
        )
        .execute(&pool)
        .await
        .expect("create blocking trigger");
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let error = repository
            .create(request("request", EvolutionTier::L1, "approval-1"))
            .await
            .expect_err("request insert is blocked");
        assert!(
            matches!(error, StorageError::Unavailable { .. }),
            "{error:?}"
        );
        assert_eq!(audit_count(&pool).await, 0);
    }

    #[tokio::test]
    async fn create_rejects_invalid_requests_and_duplicate_ids_without_writing() {
        let (_temp, pool) = pool().await;
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let mut mismatched = request("mismatch", EvolutionTier::L1, "approval-1");
        mismatched.stable_commit = Some("b".repeat(40));
        assert!(matches!(
            repository.create(mismatched).await,
            Err(StorageError::PreconditionFailed { .. })
        ));
        let unauthorized = request("unauthorized", EvolutionTier::L1, "  ");
        assert!(matches!(
            repository.create(unauthorized).await,
            Err(StorageError::PreconditionFailed { .. })
        ));
        assert_eq!(audit_count(&pool).await, 0);
        let valid = request("request", EvolutionTier::L1, "approval-1");
        repository.create(valid.clone()).await.expect("create");
        assert!(matches!(
            repository.create(valid).await,
            Err(StorageError::Conflict { .. })
        ));
        assert_eq!(audit_count(&pool).await, 1);
    }

    #[tokio::test]
    async fn record_status_appends_audit_in_same_transaction() {
        let (_temp, pool) = pool().await;
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let created = request("request", EvolutionTier::L1, "approval-1");
        repository.create(created.clone()).await.expect("create");
        let event = EvolutionAuditEvent::ValidationStarted { gate: None };
        repository
            .record_status(
                &created.request_id,
                EvolutionStatus::Requested,
                EvolutionStatus::Validating,
                event.clone(),
                20,
            )
            .await
            .expect("record status");
        let record = repository.get(&created.request_id).await.expect("get");
        assert_eq!(record.status, EvolutionStatus::Validating);
        assert_eq!(
            repository
                .list_audit(&created.request_id)
                .await
                .expect("list audit"),
            vec![
                EvolutionAuditEvent::RequestCreated {
                    tier: EvolutionTier::L1,
                    authorization_ref: "approval-1".to_string()
                },
                event,
            ]
        );
    }

    #[tokio::test]
    async fn record_status_conflict_does_not_append_audit() {
        let (_temp, pool) = pool().await;
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let created = request("request", EvolutionTier::L1, "approval-1");
        repository.create(created.clone()).await.expect("create");
        let error = repository
            .record_status(
                &created.request_id,
                EvolutionStatus::Validating,
                EvolutionStatus::Applied,
                EvolutionAuditEvent::Applied {
                    digest_or_commit: "d".repeat(64),
                },
                20,
            )
            .await
            .expect_err("stale expected status");
        assert!(matches!(error, StorageError::Conflict { .. }), "{error:?}");
        assert_eq!(
            repository
                .get(&created.request_id)
                .await
                .expect("get")
                .status,
            EvolutionStatus::Requested
        );
        assert_eq!(audit_count(&pool).await, 1);
        assert!(matches!(
            repository
                .record_status(
                    &RequestId::new("missing"),
                    EvolutionStatus::Requested,
                    EvolutionStatus::Validating,
                    EvolutionAuditEvent::ValidationStarted { gate: None },
                    20
                )
                .await,
            Err(StorageError::NotFound { .. })
        ));
    }

    #[tokio::test]
    async fn change_tier_without_authorization_is_rejected() {
        let (_temp, pool) = pool().await;
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let created = request("request", EvolutionTier::L1, "approval-1");
        repository.create(created.clone()).await.expect("create");
        for blank in ["", "   "] {
            let error = repository
                .change_tier(
                    &created.request_id,
                    EvolutionTier::L3,
                    blank.to_string(),
                    20,
                )
                .await
                .expect_err("blank authorization");
            assert!(
                matches!(error, StorageError::PreconditionFailed { .. }),
                "{error:?}"
            );
        }
        let same = repository
            .change_tier(
                &created.request_id,
                EvolutionTier::L1,
                "approval-2".to_string(),
                20,
            )
            .await
            .expect_err("same tier");
        assert!(matches!(same, StorageError::PreconditionFailed { .. }));
        let record = repository.get(&created.request_id).await.expect("get");
        assert_eq!(record.request.tier, EvolutionTier::L1);
        assert_eq!(record.status, EvolutionStatus::Requested);
        assert_eq!(record.request.authorization_ref, "approval-1");
        assert_eq!(audit_count(&pool).await, 1);
    }

    #[tokio::test]
    async fn change_tier_escalates_and_deescalates_with_audit() {
        let (_temp, pool) = pool().await;
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let created = request("request", EvolutionTier::L1, "approval-1");
        repository.create(created.clone()).await.expect("create");
        repository
            .change_tier(
                &created.request_id,
                EvolutionTier::L3,
                "approval-2".to_string(),
                20,
            )
            .await
            .expect("escalate");
        let escalated = repository.get(&created.request_id).await.expect("get");
        assert_eq!(escalated.request.tier, EvolutionTier::L3);
        assert_eq!(escalated.request.authorization_ref, "approval-2");
        assert_eq!(escalated.status, EvolutionStatus::AwaitingApproval);
        repository
            .change_tier(
                &created.request_id,
                EvolutionTier::L2,
                "approval-3".to_string(),
                30,
            )
            .await
            .expect("deescalate");
        assert_eq!(
            repository
                .get(&created.request_id)
                .await
                .expect("get")
                .status,
            EvolutionStatus::AwaitingApproval
        );
        assert_eq!(
            repository
                .list_audit(&created.request_id)
                .await
                .expect("list audit"),
            vec![
                EvolutionAuditEvent::RequestCreated {
                    tier: EvolutionTier::L1,
                    authorization_ref: "approval-1".to_string()
                },
                EvolutionAuditEvent::TierEscalated {
                    from: EvolutionTier::L1,
                    to: EvolutionTier::L3,
                    authorization_ref: "approval-2".to_string()
                },
                EvolutionAuditEvent::TierDeescalated {
                    from: EvolutionTier::L3,
                    to: EvolutionTier::L2,
                    authorization_ref: "approval-3".to_string()
                },
            ]
        );
    }

    #[tokio::test]
    async fn audit_has_no_mutation_path() {
        // The adapter source is the Port's only writer: it must never update or delete audit.
        let source = include_str!("evolution.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("production source precedes the tests");
        assert!(!source.contains("UPDATE evolution_audit"));
        assert!(!source.contains("DELETE FROM evolution_audit"));
        let (_temp, pool) = pool().await;
        let repository = SqliteEvolutionRepository::new(pool.clone());
        let created = request("request", EvolutionTier::L1, "approval-1");
        repository.create(created.clone()).await.expect("create");
        for statement in [
            "UPDATE evolution_audit SET payload = '{}' WHERE request_id = 'request'",
            "DELETE FROM evolution_audit WHERE request_id = 'request'",
        ] {
            let error = sqlx::query(statement)
                .execute(&pool)
                .await
                .expect_err("audit rows are append-only");
            assert!(matches!(error, sqlx::Error::Database(_)));
        }
        assert_eq!(audit_count(&pool).await, 1);
    }
}
