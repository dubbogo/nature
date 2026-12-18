// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 20 notice-ledger schema assertions (RFC 0246 section 4).

#[cfg(test)]
mod tests {
    use sqlx::{Row, SqlitePool};

    use super::super::{migration_delta_after_second_run, open};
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

    #[tokio::test]
    async fn notice_ledger_schema_is_created_and_dedupe_is_unique() {
        let (_temp, pool) = pool().await;
        sqlx::query(
            "INSERT INTO notice_topics              (topic_id, source_id, urgency, salience, ignore_count, updated_at_millis)              VALUES ('topic', 'docs', 'normal', 0, 0, 1)",
        )
        .execute(&pool)
        .await
        .expect("insert topic");
        sqlx::query(
            "INSERT INTO notice_intents              (intent_id, topic_id, urgency, dedupe_key, headline, state, reason,               created_at_millis, updated_at_millis)              VALUES ('intent', 'topic', 'normal', 'digest', 'headline', 'inbox', 'no_channel', 1, 1)",
        )
        .execute(&pool)
        .await
        .expect("insert intent");
        let error = sqlx::query(
            "INSERT INTO notice_intents              (intent_id, topic_id, urgency, dedupe_key, headline, state, reason,               created_at_millis, updated_at_millis)              VALUES ('other', 'topic', 'normal', 'digest', 'headline', 'inbox', 'no_channel', 2, 2)",
        )
        .execute(&pool)
        .await
        .expect_err("dedupe key must be unique");
        assert!(matches!(error, sqlx::Error::Database(_)));
    }

    #[tokio::test]
    async fn only_one_pending_or_executing_operation_is_allowed_per_intent() {
        let (_temp, pool) = pool().await;
        sqlx::query(
            "INSERT INTO notice_topics              (topic_id, source_id, urgency, salience, ignore_count, updated_at_millis)              VALUES ('topic', 'docs', 'normal', 0, 0, 1)",
        )
        .execute(&pool)
        .await
        .expect("insert topic");
        sqlx::query(
            "INSERT INTO notice_intents              (intent_id, topic_id, urgency, dedupe_key, headline, state, reason,               created_at_millis, updated_at_millis)              VALUES ('intent', 'topic', 'normal', 'digest', 'headline', 'queued', 'no_channel', 1, 1)",
        )
        .execute(&pool)
        .await
        .expect("insert intent");
        let insert = "INSERT INTO notice_operations              (operation_id, intent_id, channel, attempt, idempotency_key, status, review_status,               created_at_millis)              VALUES (?, 'intent', '', 1, ?, ?, 'Unreviewed', 1)";
        sqlx::query(insert)
            .bind("pending")
            .bind("idempotent-pending")
            .bind("Pending")
            .execute(&pool)
            .await
            .expect("insert pending operation");
        let conflicting = sqlx::query(insert)
            .bind("executing")
            .bind("idempotent-executing")
            .bind("Executing")
            .execute(&pool)
            .await
            .expect_err("partial index must block a second active operation");
        assert!(matches!(conflicting, sqlx::Error::Database(_)));
        sqlx::query(insert)
            .bind("succeeded")
            .bind("idempotent-succeeded")
            .bind("Succeeded")
            .execute(&pool)
            .await
            .expect("terminal operations do not conflict");
        let count = sqlx::query("SELECT COUNT(*) AS count FROM notice_operations")
            .fetch_one(&pool)
            .await
            .expect("count operations")
            .get::<i64, _>("count");
        assert_eq!(count, 2);
    }
}
