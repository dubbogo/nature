// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 20 quiet-gate wiring and crash-safe delivery acceptance tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use nature_core::adapters::storage::sqlite::notices::SqliteNoticeRepository;
use nature_core::adapters::storage::sqlite::signals::SqliteSignalRepository;
use nature_core::adapters::storage::sqlite::{migration_delta_after_second_run, open};
use nature_core::contracts::notices::{
    GateDecision, GateInput, NoticeDeliveryPort, NoticeError, NoticeEvidenceType, NoticeRepository,
    NoticeReview, NoticeReviewOutcome, TopicState, Urgency,
};
use nature_core::contracts::signals::{
    BlockingSignalSourcePort, ExternalSignal, SignalSourceError, SignalSourceId, SignalSourceKind,
    SourceCursor, SourcePoll,
};
use nature_core::runtime::notice_dispatcher::{NoticeDispatcher, NoticeGate, NoticeMetrics};
use nature_core::runtime::quiet_gate::{QuietGateConfig, QuietHours, dedupe_key, evaluate};
use nature_core::runtime::signal_watcher::{SignalWatcher, WatcherSource, WatcherTiming};
use sqlx::SqlitePool;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const HOUR: i64 = 60 * 60 * 1000;

fn config() -> QuietGateConfig {
    QuietGateConfig {
        threshold: 35,
        quiet_hours: QuietHours {
            start_minute: 0,
            end_minute: 0,
            utc_offset_minutes: 0,
        },
        ..QuietGateConfig::default()
    }
}

fn signal(source: &str, key: &str, digest: u8) -> ExternalSignal {
    ExternalSignal {
        source_id: SignalSourceId::new(source).expect("source id"),
        key: key.to_string(),
        content_digest: [digest; 32],
        headline: "headline".to_string(),
        observed_at_millis: 12 * HOUR,
    }
}

async fn database() -> (TempDir, SqlitePool) {
    let temp = TempDir::new().expect("tempdir");
    let pool = open(&temp.path().join("nature.db")).await.expect("open");
    migration_delta_after_second_run(&pool)
        .await
        .expect("migrate");
    (temp, pool)
}

async fn process(gate: &NoticeGate, source: &str, signals: &[ExternalSignal], now: i64) -> u64 {
    gate.process(
        &SignalSourceId::new(source).expect("source id"),
        SignalSourceKind::Directory,
        Urgency::Normal,
        signals,
        now,
        &CancellationToken::new(),
    )
    .await
    .expect("process signals")
}

#[derive(Default)]
struct Probe {
    calls: AtomicUsize,
    block: bool,
}

#[async_trait]
impl NoticeDeliveryPort for Probe {
    async fn deliver(&self, _intent_id: &str) -> Result<bool, NoticeError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.block {
            std::future::pending::<()>().await;
        }
        Ok(true)
    }
}

fn dispatcher(
    repository: Arc<SqliteNoticeRepository>,
    delivery: Arc<Probe>,
    metrics: Arc<NoticeMetrics>,
) -> Arc<NoticeDispatcher> {
    Arc::new(NoticeDispatcher::new(
        repository,
        delivery,
        metrics,
        Duration::from_millis(10),
    ))
}

#[tokio::test]
async fn daily_quota_2_3_4_normal_and_quota_survives_restart() {
    let temp = TempDir::new().expect("tempdir");
    let path = temp.path().join("nature.db");
    let pool = open(&path).await.expect("open");
    migration_delta_after_second_run(&pool)
        .await
        .expect("migrate");
    {
        let repository = Arc::new(SqliteNoticeRepository::new(pool.clone()));
        let metrics = Arc::new(NoticeMetrics::default());
        let gate =
            NoticeGate::new(repository.clone(), config(), true, metrics.clone()).expect("gate");
        let probe = Arc::new(Probe::default());
        let dispatcher = dispatcher(repository.clone(), probe.clone(), metrics);
        for digest in 1..=3 {
            let signals = [signal("docs", &format!("topic-{digest}/file"), digest)];
            assert_eq!(process(&gate, "docs", &signals, 12 * HOUR).await, 1);
            assert!(
                dispatcher
                    .dispatch_once(12 * HOUR, &CancellationToken::new())
                    .await
                    .expect("dispatch")
            );
        }
        assert_eq!(probe.calls.load(Ordering::SeqCst), 3);
    }
    pool.close().await;
    let pool = open(&path).await.expect("reopen");
    migration_delta_after_second_run(&pool)
        .await
        .expect("migrate");
    let repository = Arc::new(SqliteNoticeRepository::new(pool.clone()));
    let metrics = Arc::new(NoticeMetrics::default());
    let gate = NoticeGate::new(repository.clone(), config(), true, metrics).expect("gate");
    let signals = [signal("docs", "topic-4/file", 4)];
    process(&gate, "docs", &signals, 12 * HOUR).await;
    let decision = sqlx::query_scalar::<_, String>(
        "SELECT decision FROM notice_decisions WHERE signal_key = 'topic-4/file'",
    )
    .fetch_one(&pool)
    .await
    .expect("decision");
    assert_eq!(decision, "deferred");
    assert_eq!(
        repository
            .count_local_dispatched(12 * HOUR, 0)
            .await
            .expect("persisted quota"),
        3
    );
}

#[tokio::test]
async fn urgent_bypasses_quota_and_quiet_hours() {
    let (_temp, pool) = database().await;
    let repository = Arc::new(SqliteNoticeRepository::new(pool.clone()));
    let mut quiet = config();
    quiet.daily_quota = 1;
    quiet.quiet_hours = QuietHours {
        start_minute: 23 * 60,
        end_minute: 8 * 60,
        utc_offset_minutes: 0,
    };
    let metrics = Arc::new(NoticeMetrics::default());
    let gate = NoticeGate::new(repository.clone(), quiet, true, metrics.clone()).expect("gate");
    let probe = Arc::new(Probe::default());
    let dispatcher = dispatcher(repository, probe.clone(), metrics);
    let signals = [signal("docs", "normal/file", 1)];
    gate.process(
        &SignalSourceId::new("docs").expect("source id"),
        SignalSourceKind::Directory,
        Urgency::Normal,
        &signals,
        0,
        &CancellationToken::new(),
    )
    .await
    .expect("normal signal");
    let urgent = [signal("docs", "urgent/file", 2)];
    gate.process(
        &SignalSourceId::new("docs").expect("source id"),
        SignalSourceKind::Directory,
        Urgency::Urgent,
        &urgent,
        0,
        &CancellationToken::new(),
    )
    .await
    .expect("urgent signal");
    assert!(
        dispatcher
            .dispatch_once(0, &CancellationToken::new())
            .await
            .expect("urgent delivery")
    );
    assert_eq!(probe.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn cooldown_boundary_24h() {
    let state = TopicState {
        salience: 100,
        ignore_count: 0,
        last_notice_at_millis: Some(0),
    };
    assert_eq!(
        evaluate(
            &state,
            false,
            Urgency::Normal,
            24 * HOUR - 1,
            0,
            true,
            &config()
        ),
        GateDecision::Inbox {
            reason: nature_core::contracts::notices::InboxReason::Cooldown,
        }
    );
    assert_eq!(
        evaluate(
            &state,
            false,
            Urgency::Normal,
            24 * HOUR,
            0,
            true,
            &config()
        ),
        GateDecision::Notice
    );
}

#[tokio::test]
async fn failed_gates_never_call_delivery_port() {
    let (_temp, pool) = database().await;
    let repository = Arc::new(SqliteNoticeRepository::new(pool));
    let mut quiet = config();
    quiet.threshold = 60;
    quiet.quiet_hours = QuietHours {
        start_minute: 23 * 60,
        end_minute: 8 * 60,
        utc_offset_minutes: 0,
    };
    let metrics = Arc::new(NoticeMetrics::default());
    let gate = NoticeGate::new(repository.clone(), quiet, true, metrics.clone()).expect("gate");
    let probe = Arc::new(Probe::default());
    let dispatcher = dispatcher(repository, probe.clone(), metrics);
    let below = [signal("docs", "below/file", 1)];
    process(&gate, "docs", &below, 12 * HOUR).await;
    let deferred = [
        signal("docs", "deferred-a/file", 1),
        signal("docs", "deferred-a/other", 2),
    ];
    process(&gate, "docs", &deferred, 0).await;
    assert!(
        !dispatcher
            .dispatch_once(0, &CancellationToken::new())
            .await
            .expect("no eligible delivery")
    );
    assert_eq!(probe.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn executing_becomes_unknown_on_restart_unknown_is_not_replayed_and_manual_resolution_allows_new_attempt()
 {
    let temp = TempDir::new().expect("tempdir");
    let path = temp.path().join("nature.db");
    let pool = open(&path).await.expect("open");
    migration_delta_after_second_run(&pool)
        .await
        .expect("migrate");
    let operation_id;
    {
        let repository = SqliteNoticeRepository::new(pool.clone());
        let input = GateInput {
            source_id: "docs".to_string(),
            signal_key: "topic/file".to_string(),
            content_digest: [9; 32],
            headline: "headline".to_string(),
            topic_id: "docs/topic".to_string(),
            urgency: Urgency::Normal,
            observed_at_millis: 12 * HOUR,
        };
        let key = dedupe_key("docs", "topic/file", &[9; 32]);
        repository
            .apply_gate_decision(
                &input,
                &GateDecision::Notice,
                &key,
                12 * HOUR,
                &TopicState {
                    salience: 0,
                    ignore_count: 0,
                    last_notice_at_millis: Some(12 * HOUR),
                },
            )
            .await
            .expect("queue");
        operation_id = repository
            .claim_due_notice(12 * HOUR)
            .await
            .expect("claim")
            .expect("operation")
            .operation_id;
    }
    pool.close().await;
    let pool = open(&path).await.expect("reopen");
    migration_delta_after_second_run(&pool)
        .await
        .expect("migrate");
    let repository = Arc::new(SqliteNoticeRepository::new(pool.clone()));
    let metrics = Arc::new(NoticeMetrics::default());
    let probe = Arc::new(Probe::default());
    let dispatcher = dispatcher(repository.clone(), probe.clone(), metrics.clone());
    assert_eq!(dispatcher.reconcile(13 * HOUR).await.expect("recover"), 1);
    assert!(
        !dispatcher
            .dispatch_once(14 * HOUR, &CancellationToken::new())
            .await
            .expect("unknown blocked")
    );
    assert_eq!(probe.calls.load(Ordering::SeqCst), 0);
    repository
        .submit_review(NoticeReview {
            review_id: "review".to_string(),
            operation_id: operation_id.clone(),
            reviewer: "operator".to_string(),
            reviewed_at_millis: 15 * HOUR,
            outcome: NoticeReviewOutcome::ConfirmedFailure,
            evidence_type: NoticeEvidenceType::HumanVoucher,
            evidence_ref: "voucher".to_string(),
        })
        .await
        .expect("review");
    assert!(
        dispatcher
            .dispatch_once(16 * HOUR, &CancellationToken::new())
            .await
            .expect("manual retry")
    );
    assert_eq!(probe.calls.load(Ordering::SeqCst), 1);
    let status = sqlx::query_scalar::<_, String>(
        "SELECT status FROM notice_operations WHERE operation_id = ?",
    )
    .bind(&operation_id)
    .fetch_one(&pool)
    .await
    .expect("status");
    assert_eq!(status, "Unknown");
    assert!(
        metrics
            .export()
            .contains("notice_operations_unknown_total 1")
    );
}

#[tokio::test]
async fn cancellation_records_unknown_without_leaving_executing() {
    let (_temp, pool) = database().await;
    let repository = Arc::new(SqliteNoticeRepository::new(pool.clone()));
    let input = GateInput {
        source_id: "docs".to_string(),
        signal_key: "topic/file".to_string(),
        content_digest: [7; 32],
        headline: "headline".to_string(),
        topic_id: "docs/topic".to_string(),
        urgency: Urgency::Normal,
        observed_at_millis: 12 * HOUR,
    };
    repository
        .apply_gate_decision(
            &input,
            &GateDecision::Notice,
            "cancel",
            12 * HOUR,
            &TopicState {
                salience: 0,
                ignore_count: 0,
                last_notice_at_millis: Some(12 * HOUR),
            },
        )
        .await
        .expect("queue");
    let probe = Arc::new(Probe {
        calls: AtomicUsize::new(0),
        block: true,
    });
    let metrics = Arc::new(NoticeMetrics::default());
    let dispatcher = dispatcher(repository, probe.clone(), metrics);
    let shutdown = CancellationToken::new();
    let task = {
        let dispatcher = dispatcher.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move { dispatcher.dispatch_once(12 * HOUR, &shutdown).await })
    };
    while probe.calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    shutdown.cancel();
    assert!(task.await.expect("join").expect("dispatch"));
    let executing = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM notice_operations WHERE status = 'Executing'",
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(executing, 0);
}

struct RepeatedSource {
    signal: ExternalSignal,
}

impl BlockingSignalSourcePort for RepeatedSource {
    fn poll_blocking(
        &self,
        _cursor: Option<&SourceCursor>,
        _is_cancelled: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<SourcePoll, SignalSourceError> {
        Ok(SourcePoll::Changed {
            cursor: SourceCursor {
                value: "cursor".to_string(),
                resume_after: None,
                validators: Default::default(),
            },
            entries: vec![self.signal.clone()],
            budget_exhausted: false,
            files: Vec::new(),
        })
    }
}

#[tokio::test]
async fn watcher_persists_exactly_one_outcome_for_a_new_signal() {
    let (_temp, pool) = database().await;
    let notices = Arc::new(SqliteNoticeRepository::new(pool.clone()));
    let gate = Arc::new(
        NoticeGate::new(notices, config(), false, Arc::new(NoticeMetrics::default()))
            .expect("gate"),
    );
    let watcher = SignalWatcher::new(
        Vec::new(),
        Arc::new(SqliteSignalRepository::new(pool.clone())),
        WatcherTiming::new(Duration::from_secs(10)).expect("timing"),
        Arc::new(|| 12 * HOUR),
    )
    .expect("watcher")
    .with_notice_gate(gate);
    for expected in [1, 0] {
        let source = WatcherSource::blocking(
            SignalSourceId::new("docs").expect("source id"),
            "/docs".to_string(),
            Arc::new(RepeatedSource {
                signal: signal("docs", "topic/file", 1),
            }),
        );
        assert_eq!(
            watcher
                .poll_once(&source, CancellationToken::new())
                .await
                .expect("poll"),
            Some(expected)
        );
    }
    let outcomes = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM notice_decisions")
        .fetch_one(&pool)
        .await
        .expect("outcomes");
    assert_eq!(outcomes, 1);
}
