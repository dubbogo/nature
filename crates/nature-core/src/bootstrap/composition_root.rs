// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! The single place where concrete adapters are wired to the core (spec §3.2 item 6).
//!
//! `main.rs` may only name `contracts` and `bootstrap`; every construction order decision lives
//! here so there is exactly one file to read when asking "which Engine runs what?".
//!
//! Phase 1 statement: the registry holds the ACP presets this phase ships (Claude Code, Codex
//! CLI). Registration only builds configuration — no process is started until a Session is
//! created — so a host without `npx` still boots and fails at session time with the engine's own
//! diagnosis instead of refusing to start.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::adapters::engines::acp::preset;
use crate::adapters::engines::llm::ModelProviderEngine;
use crate::adapters::engines::llm::config::{LlmEngineConfig, ProviderKind};
use crate::adapters::engines::registry::EngineRegistry;
use crate::adapters::engines::router::RouterEngine;
use crate::adapters::http::{ServiceRouter, TaskWatchdogEvent, TaskWatchdogFeed};
use crate::adapters::sandbox::{DockerSandboxAdapter, TokioSandboxCommandRunner};
use crate::adapters::signals::address::ValidatingResolver;
use crate::adapters::signals::directory::{DirectoryLimits, DirectorySourceConfig};
use crate::adapters::signals::feed::{FeedSource, FeedSourceConfig, ReqwestTransport};
use crate::adapters::skills::audit_repo::AuditRepo;
use crate::adapters::skills::store::LocalSkillFiles;
use crate::adapters::storage::sqlite::evolution::SqliteEvolutionRepository;
use crate::adapters::storage::sqlite::ledger::{
    SqliteOperationLedger, SqliteOutbox, SqliteStartupReconciliation, SqliteTaskLedger,
};
use crate::adapters::storage::sqlite::notices::SqliteNoticeRepository;
use crate::adapters::storage::sqlite::operation_reviews::SqliteOperationReviewRepository;
use crate::adapters::storage::sqlite::resource_locks::SqliteResourceLockRepository;
use crate::adapters::storage::sqlite::retention_orchestration::SqliteRetentionOrchestrationRepository;
use crate::adapters::storage::sqlite::signals::SqliteSignalRepository;
use crate::adapters::storage::sqlite::{migration_delta_after_second_run, open};
use crate::contracts::events::DomainEvent;
use crate::contracts::notices::NoticeRepository;
use crate::contracts::ports::StartupReconciliation;
use crate::contracts::ports::{AgentEnginePort, PermissionHandler};
use crate::kernel::permission::DenyAllTools;
use crate::kernel::routing::{EngineRouting, FallbackPolicy};
use crate::runtime::evolution_l1::L1SkillPipeline;
use crate::runtime::evolution_l2::{L2Limits, L2ToolValidator};
use crate::runtime::notice_dispatcher::{NoticeGate, NoticeMetrics};
use crate::runtime::operation_review_host::OperationReviewHostService;
use crate::runtime::outbox_publisher::OutboxPublisher;
use crate::runtime::retention_orchestration_api::RetentionOrchestrationApi;
use crate::runtime::retention_orchestration_host::RetentionOrchestrationHostService;
use crate::runtime::retention_orchestration_http::TrustedHostAuthorizationExtractor;
use crate::runtime::service_lifecycle::ServiceLifecycle;
use crate::runtime::service_lifecycle::StorageReadiness;
use crate::runtime::signal_watcher::{SignalWatcher, WatcherSource, WatcherTiming};
use crate::runtime::status_monitor::{RuntimeQueue, RuntimeStatusMonitor};
use crate::runtime::task_manager::TaskManager;
use crate::runtime::watchdog::TaskWatchdog;

use super::{Config, LlmSettings, SignalSourceSettings};

/// Assembled runtime: the router plus the ids it can reach.
#[derive(Debug)]
pub struct Composition {
    router: RouterEngine,
    engine_ids: Vec<String>,
    routing: EngineRouting,
    fallback: FallbackPolicy,
    /// Receiver of the fallback event stream. Phase 3 replaces this with the real bus, but
    /// the wiring stays here: a consumer that drops the receiver only loses events, it never
    /// blocks Session creation (the sink is best-effort by design).
    events: mpsc::Receiver<DomainEvent>,
    task_ledger: Option<SqliteTaskLedger>,
    operation_ledger: Option<SqliteOperationLedger>,
    outbox: Option<SqliteOutbox>,
    reconciliation: Option<SqliteStartupReconciliation>,
    task_manager: Option<TaskManager>,
    monitoring: Option<Arc<RuntimeStatusMonitor<SqliteTaskLedger, SqliteResourceLockRepository>>>,
    watchdog: Option<Arc<TaskWatchdog>>,
    watchdog_feed: Option<TaskWatchdogFeed>,
    health: Option<Arc<StorageReadiness>>,
    service: Option<ServiceLifecycle>,
    operation_review_host: Option<Arc<OperationReviewHostService>>,
    signal_watcher: Option<Arc<SignalWatcher>>,
    notice_repository: Option<Arc<SqliteNoticeRepository>>,
    notice_metrics: Option<Arc<NoticeMetrics>>,
    evolution_repository: Option<Arc<SqliteEvolutionRepository>>,
    evolution_l1: Option<Arc<L1SkillPipeline>>,
    /// Phase 21 L2 validator. The only place the Docker Sandbox adapter is assembled
    /// (spec section 17.6, RFC 0268 v2), and only when `[evolution]` is configured.
    evolution_l2: Option<Arc<L2ToolValidator>>,
}

impl Composition {
    /// Router for creating Sessions.
    pub fn router(&self) -> &RouterEngine {
        &self.router
    }

    /// Ids of the registered Engines, sorted.
    pub fn engine_ids(&self) -> &[String] {
        &self.engine_ids
    }

    /// Routing table the runtime was assembled with.
    pub fn routing(&self) -> &EngineRouting {
        &self.routing
    }

    /// Fallback policy the runtime was assembled with.
    pub fn fallback(&self) -> &FallbackPolicy {
        &self.fallback
    }

    /// Receiver of the fallback event stream.
    pub fn events(&mut self) -> &mut mpsc::Receiver<DomainEvent> {
        &mut self.events
    }

    /// Durable Task ledger, when persistence was wired.
    pub fn task_ledger(&self) -> Option<&SqliteTaskLedger> {
        self.task_ledger.as_ref()
    }

    /// Durable operations ledger, when persistence was wired.
    pub fn operation_ledger(&self) -> Option<&SqliteOperationLedger> {
        self.operation_ledger.as_ref()
    }

    /// Durable outbox, when persistence was wired.
    pub fn outbox(&self) -> Option<&SqliteOutbox> {
        self.outbox.as_ref()
    }

    /// Startup reconciler, when persistence was wired.
    pub fn reconciliation(&self) -> Option<&SqliteStartupReconciliation> {
        self.reconciliation.as_ref()
    }

    /// Runtime task management API, when persistence was wired.
    pub fn task_manager(&self) -> Option<&TaskManager> {
        self.task_manager.as_ref()
    }

    /// Runtime status monitoring API, when persistence was wired.
    pub fn monitoring(
        &self,
    ) -> Option<&Arc<RuntimeStatusMonitor<SqliteTaskLedger, SqliteResourceLockRepository>>> {
        self.monitoring.as_ref()
    }

    /// Task Watchdog, when persistence was wired.
    pub fn watchdog(&self) -> Option<&Arc<TaskWatchdog>> {
        self.watchdog.as_ref()
    }

    /// Fan-out that carries Watchdog timeouts to the Task Watchdog SSE route.
    pub fn watchdog_feed(&self) -> Option<&TaskWatchdogFeed> {
        self.watchdog_feed.as_ref()
    }

    /// Phase 7 storage readiness, when persistence was wired.
    pub fn health(&self) -> Option<&Arc<StorageReadiness>> {
        self.health.as_ref()
    }

    /// Phase 7 service lifecycle, when persistence was wired.
    ///
    /// Hands the lifecycle out by value: its background tasks (Watchdog, Outbox publisher) are
    /// `FnOnce`, so a clone would silently run the service without them. It can be taken once.
    pub fn service(&mut self) -> Option<ServiceLifecycle> {
        self.service.take()
    }

    /// Phase 9 trusted-host Operation Review service, when persistence was wired.
    pub fn operation_review_host(&self) -> Option<&Arc<OperationReviewHostService>> {
        self.operation_review_host.as_ref()
    }

    /// Phase 19 signal watcher, present only when at least one source is configured.
    pub fn signal_watcher(&self) -> Option<&Arc<SignalWatcher>> {
        self.signal_watcher.as_ref()
    }

    /// Phase 20 notice ledger, present when persistence is wired.
    pub fn notice_repository(&self) -> Option<&Arc<SqliteNoticeRepository>> {
        self.notice_repository.as_ref()
    }

    /// Phase 20 sanitized notice metrics, present when persistence is wired.
    pub fn notice_metrics(&self) -> Option<&Arc<NoticeMetrics>> {
        self.notice_metrics.as_ref()
    }

    /// Phase 21 append-only evolution ledger, present when persistence is wired. No tier
    /// pipeline is assembled yet; the configuration is validated at load.
    pub fn evolution_repository(&self) -> Option<&Arc<SqliteEvolutionRepository>> {
        self.evolution_repository.as_ref()
    }

    /// Phase 21 L1 Skill pipeline, present when persistence and `[evolution]` are wired.
    /// L3 is not assembled in this phase.
    pub fn evolution_l1(&self) -> Option<&Arc<L1SkillPipeline>> {
        self.evolution_l1.as_ref()
    }

    /// Phase 21 L2 offline tool validation pipeline, present when `[evolution]` is configured.
    pub fn evolution_l2(&self) -> Option<&Arc<L2ToolValidator>> {
        self.evolution_l2.as_ref()
    }
}

/// Builds the runtime from configuration.
pub fn build(config: &Config) -> Composition {
    build_with_registry(config, build_registry(config))
}

fn build_with_registry(config: &Config, registry: EngineRegistry) -> Composition {
    let routing = config.routing().clone();
    let fallback = config.fallback().clone();
    let engine_ids = registry.ids().into_iter().map(str::to_string).collect();
    let (event_tx, event_rx) = mpsc::channel::<DomainEvent>(64);
    let router = RouterEngine::new(Arc::new(registry), routing.clone(), fallback.clone())
        .with_event_sink(event_tx);
    Composition {
        router,
        engine_ids,
        routing,
        fallback,
        events: event_rx,
        task_ledger: None,
        operation_ledger: None,
        outbox: None,
        reconciliation: None,
        task_manager: None,
        monitoring: None,
        watchdog: None,
        watchdog_feed: None,
        health: None,
        service: None,
        operation_review_host: None,
        signal_watcher: None,
        notice_repository: None,
        notice_metrics: None,
        evolution_repository: None,
        evolution_l1: None,
        evolution_l2: None,
    }
}

/// Builds the runtime with durable persistence and runs startup reconciliation.
///
/// This is the only assembly point that touches the storage adapters. A reconciliation failure
/// fails startup fail-closed (spec §12).
pub async fn build_persistent(
    config: &Config,
) -> Result<
    (
        Composition,
        std::sync::Arc<crate::runtime::outbox_publisher::OutboxPublisher>,
    ),
    crate::contracts::errors::StorageError,
> {
    build_persistent_with_registry(config, build_registry(config)).await
}

async fn build_persistent_with_registry(
    config: &Config,
    registry: EngineRegistry,
) -> Result<
    (
        Composition,
        std::sync::Arc<crate::runtime::outbox_publisher::OutboxPublisher>,
    ),
    crate::contracts::errors::StorageError,
> {
    let mut composition = build_with_registry(config, registry);
    config.quiet_gate().validate().map_err(|error| {
        crate::contracts::errors::StorageError::PreconditionFailed {
            reason: format!(
                "invalid quiet gate configuration: {}: {}",
                error.field(),
                error.reason()
            ),
        }
    })?;
    let signal_sources = build_signal_sources(config)?;
    let signal_timing = WatcherTiming::new(config.signal_poll_interval()).map_err(|error| {
        crate::contracts::errors::StorageError::PreconditionFailed {
            reason: error.to_string(),
        }
    })?;
    std::fs::create_dir_all(config.data_dir()).map_err(|error| {
        crate::contracts::errors::StorageError::Unavailable {
            reason: error.to_string(),
        }
    })?;
    let pool = open(&config.database_path()).await?;
    migration_delta_after_second_run(&pool).await?;
    let reconciliation = SqliteStartupReconciliation::new(pool.clone());
    reconciliation.reconcile_on_startup().await?;
    let notice_repository = Arc::new(SqliteNoticeRepository::new(pool.clone()));
    let evolution_repository = Arc::new(SqliteEvolutionRepository::new(pool.clone()));
    let evolution_l1 = match config.evolution() {
        Some(evolution) => {
            let precondition = |error: crate::contracts::evolution_l1::SkillFileError| {
                crate::contracts::errors::StorageError::PreconditionFailed {
                    reason: error.to_string(),
                }
            };
            // `[evolution]` paths are stored relative to `data_dir` (RFC 0268 section 6).
            let data_dir = config.data_dir();
            let skills_dir = data_dir.join(evolution.skills_dir());
            let audit_dir = data_dir.join(evolution.audit_repo_dir());
            let audit_repo = AuditRepo::new(data_dir, &audit_dir).map_err(precondition)?;
            let files = LocalSkillFiles::new(skills_dir, audit_repo).map_err(precondition)?;
            Some(Arc::new(L1SkillPipeline::new(
                evolution_repository.clone(),
                Arc::new(files),
            )))
        }
        None => None,
    };
    // `[evolution]` paths are stored relative to `data_dir` (RFC 0268 section 6). This is the
    // only assembly of the Docker Sandbox adapter; without `[evolution]` nothing L2 exists.
    let evolution_l2 = config.evolution().map(|evolution| {
        let l2 = evolution.l2();
        Arc::new(
            L2ToolValidator::new(
                evolution_repository.clone(),
                Arc::new(DockerSandboxAdapter::new(TokioSandboxCommandRunner)),
                config.data_dir(),
                L2Limits::new(
                    l2.cpu_count(),
                    l2.memory_bytes(),
                    l2.process_limit(),
                    l2.timeout_millis(),
                ),
            )
            .with_registry_path(evolution.tools_registry()),
        )
    });
    let recovered_notices = notice_repository
        .reconcile_executing(system_epoch_millis() as i64)
        .await?;
    let notice_metrics = Arc::new(NoticeMetrics::default());
    notice_metrics.record_unknown(recovered_notices);
    let task_ledger = SqliteTaskLedger::new(pool.clone());
    let task_manager = TaskManager::new(std::sync::Arc::new(task_ledger.clone()));
    let watchdog_feed = TaskWatchdogFeed::new(64);
    let watchdog = Arc::new(
        TaskWatchdog::new(
            Arc::new(task_ledger.clone()),
            Duration::from_secs(5),
            Duration::from_secs(300),
        )
        .with_timeout_sink(Arc::new(FeedSink(watchdog_feed.clone()))),
    );
    let health = Arc::new(StorageReadiness::new(Arc::new(task_manager.clone())));
    let operation_ledger = SqliteOperationLedger::new(pool.clone());
    let operation_review_repository = Arc::new(SqliteOperationReviewRepository::new(pool.clone()));
    let operation_review_host =
        Arc::new(OperationReviewHostService::new(operation_review_repository));
    let resource_locks = SqliteResourceLockRepository::new(pool.clone());
    let outbox = SqliteOutbox::new(pool.clone());
    let publisher = std::sync::Arc::new(
        OutboxPublisher::new(std::sync::Arc::new(outbox.clone()))
            .with_timing(OUTBOX_PUBLISHER_TIMING)
            .expect("outbox publisher timing is a valid constant"),
    );
    let signal_watcher = if signal_sources.is_empty() {
        None
    } else {
        Some(Arc::new(
            SignalWatcher::new(
                signal_sources,
                Arc::new(SqliteSignalRepository::new(pool.clone())),
                signal_timing,
                Arc::new(|| system_epoch_millis() as i64),
            )
            .map_err(
                |error| crate::contracts::errors::StorageError::PreconditionFailed {
                    reason: error.to_string(),
                },
            )?
            .with_notice_gate(Arc::new(
                NoticeGate::new(
                    notice_repository.clone(),
                    *config.quiet_gate(),
                    false,
                    notice_metrics.clone(),
                )
                .map_err(|error| {
                    crate::contracts::errors::StorageError::PreconditionFailed {
                        reason: error.to_string(),
                    }
                })?,
            )),
        ))
    };
    let monitor = RuntimeStatusMonitor::new(
        task_ledger.clone(),
        resource_locks,
        RuntimeQueue::new(Arc::new(EmptyRuntimeQueueState)),
        composition.engine_ids.clone(),
        vec![
            composition.routing.chat().to_string(),
            composition.routing.task().to_string(),
        ],
        composition
            .fallback
            .chat()
            .into_iter()
            .chain(composition.fallback.task())
            .map(str::to_string)
            .collect(),
    )
    .with_clock(Arc::new(system_epoch_millis));
    composition.watchdog = Some(watchdog.clone());
    composition.watchdog_feed = Some(watchdog_feed.clone());
    composition.health = Some(health.clone());
    // The main service ships no authenticator, so every trusted-host route fails closed. Wiring
    // them anyway keeps the routes reachable and proves the rejection path is the one in force.
    let retention_repository = Arc::new(SqliteRetentionOrchestrationRepository::new(pool.clone()));
    let trusted_host_routes = crate::runtime::retention_orchestration_http::router(
        TrustedHostAuthorizationExtractor::Unauthorized,
        RetentionOrchestrationApi::new(RetentionOrchestrationHostService::new(
            retention_repository.clone(),
            retention_repository,
        )),
    );
    let ingress = CancellationToken::new();
    let monitor = Arc::new(monitor);
    let router = ServiceRouter::new(Arc::new(task_manager.clone()), health.clone())
        .with_runtime_status(monitor.clone())
        .with_watchdog_feed(watchdog_feed, ingress.clone())
        .with_trusted_host_routes(trusted_host_routes)
        .with_inbox(notice_repository.clone())
        .build();
    composition.monitoring = Some(monitor);
    let publisher_for_service = publisher.clone();
    let mut service = ServiceLifecycle::new(router, health)
        .with_ingress_shutdown(ingress)
        .with_task(move |background| Box::pin(async move { watchdog.run(background).await }))
        .with_task(move |background| {
            Box::pin(async move { publisher_for_service.run(background).await })
        });
    if let Some(watcher) = signal_watcher.clone() {
        service = service
            .with_task(move |background| Box::pin(async move { watcher.run(background).await }));
    }
    composition.signal_watcher = signal_watcher;
    composition.notice_repository = Some(notice_repository);
    composition.notice_metrics = Some(notice_metrics);
    composition.evolution_repository = Some(evolution_repository);
    composition.evolution_l1 = evolution_l1;
    composition.evolution_l2 = evolution_l2;
    composition.service = Some(service);
    composition.task_ledger = Some(task_ledger);
    composition.task_manager = Some(task_manager);
    composition.operation_ledger = Some(operation_ledger);
    composition.operation_review_host = Some(operation_review_host);
    composition.outbox = Some(outbox);
    composition.reconciliation = Some(reconciliation);
    Ok((composition, publisher))
}

fn build_signal_sources(
    config: &Config,
) -> Result<Vec<WatcherSource>, crate::contracts::errors::StorageError> {
    config
        .signal_sources()
        .iter()
        .map(|settings| match settings.kind {
            crate::contracts::signals::SignalSourceKind::Directory => {
                let limits = DirectoryLimits {
                    max_files_per_poll: settings.max_files_per_poll,
                    max_file_bytes: settings.max_file_bytes,
                    max_total_bytes: settings.max_total_bytes,
                    max_dir_entries_per_poll: settings.max_dir_entries_per_poll,
                    max_depth: settings.max_depth,
                };
                DirectorySourceConfig::new(
                    settings.id.as_str(),
                    settings.root.as_deref().unwrap_or_default(),
                    limits,
                )
                .and_then(DirectorySourceConfig::build)
                .map(|source| {
                    WatcherSource::blocking(
                        settings.id.clone(),
                        source.root().to_string(),
                        Arc::new(source),
                    )
                    .with_urgency(settings.urgency())
                })
                .map_err(|error| signal_source_config_error(settings, error))
            }
            crate::contracts::signals::SignalSourceKind::Feed => {
                let feed = FeedSourceConfig::new(
                    settings.id.as_str(),
                    settings.feed_url.as_deref().unwrap_or_default(),
                    Some(settings.max_body_bytes),
                )
                .map_err(|error| signal_source_config_error(settings, error))?;
                let transport = ReqwestTransport::new(Arc::new(ValidatingResolver::default()))
                    .map_err(|error| signal_source_config_error(settings, error))?;
                WatcherSource::new(
                    settings.id.clone(),
                    crate::contracts::signals::SignalSourceKind::Feed,
                    None,
                    Some(feed.feed_url().to_string()),
                    Arc::new(FeedSource::new(feed, Arc::new(transport))),
                )
                .map_err(
                    |error| crate::contracts::errors::StorageError::PreconditionFailed {
                        reason: error.to_string(),
                    },
                )
                .map(|watcher| watcher.with_urgency(settings.urgency()))
            }
        })
        .collect()
}

fn signal_source_config_error(
    settings: &SignalSourceSettings,
    error: crate::contracts::signals::SignalSourceError,
) -> crate::contracts::errors::StorageError {
    use crate::contracts::signals::SignalSourceError;
    let (field, class) = match error {
        SignalSourceError::InvalidConfig { field, .. } => (field, "invalid_config"),
        SignalSourceError::ForbiddenTarget { .. } => ("feed_url", "forbidden_target"),
        SignalSourceError::TooLarge { .. } => ("limits", "too_large"),
        SignalSourceError::Timeout { .. } => ("transport", "timeout"),
        SignalSourceError::Transport { .. } => ("transport", "transport"),
        SignalSourceError::Malformed { .. } => ("source", "malformed"),
        SignalSourceError::Cancelled => ("source", "cancelled"),
    };
    crate::contracts::errors::StorageError::PreconditionFailed {
        reason: format!("invalid signal source {}: {field}: {class}", settings.id),
    }
}

/// Poll and retry cadence of the Outbox publisher (spec §16 Phase 18: bounded polling and
/// bounded failure backoff; both stay far below the service shutdown budget so cancellation is
/// observed promptly).
const OUTBOX_PUBLISHER_TIMING: crate::runtime::outbox_publisher::PublisherTiming =
    crate::runtime::outbox_publisher::PublisherTiming {
        poll_interval: Duration::from_millis(500),
        retry_backoff: Duration::from_millis(500),
        max_backoff: Duration::from_secs(30),
    };

/// Engines this phase can offer.
///
/// The model-provider engine is a separate change; when it lands it is registered here and
/// nothing else in the runtime has to change, because the router resolves engines by id.
fn build_registry(config: &Config) -> EngineRegistry {
    let mut registry = EngineRegistry::new();
    for engine in registered_engines(config) {
        // A duplicate or malformed id can only come from this file, so failing loudly is correct.
        registry
            .register(engine)
            .expect("engines registered by the composition root must have unique valid ids");
    }
    registry
}

/// Concrete Engines available in this phase.
///
/// Every engine shares one permission handler: policy is a runtime-wide decision, not a per-engine
/// one, so two engines cannot end up with different answers to the same tool-call question.
///
/// The model-provider engine is registered only when a provider was configured. Registering it
/// unconditionally would make the chat Lane's default engine resolve to something that cannot
/// answer a single prompt; leaving it out keeps the failure honest ("not registered" instead of
/// "no credentials" for a user who never configured one).
fn registered_engines(config: &Config) -> Vec<Arc<dyn AgentEnginePort>> {
    let permission: Arc<dyn PermissionHandler> = Arc::new(DenyAllTools);
    let mut engines: Vec<Arc<dyn AgentEnginePort>> = preset::PRESETS
        .iter()
        .filter_map(
            |preset| match preset.engine(config.data_dir(), permission.clone()) {
                Ok(engine) => Some(Arc::new(engine) as Arc<dyn AgentEnginePort>),
                Err(error) => {
                    // A preset that cannot even be described is a bug in this file, not a user error,
                    // but one broken preset must not take the other engine down with it.
                    tracing::error!(
                        engine = preset.engine_id,
                        error = %error,
                        "acp preset rejected by configuration validation"
                    );
                    None
                }
            },
        )
        .collect();

    for (name, settings) in config.llms() {
        let llm_config = llm_config_from(settings);
        let engine_id = llm_engine_id(llm_config.provider_kind());
        let engine_id = format!("{engine_id}:{name}");
        let tools = Arc::new(crate::runtime::tool_ledger::LedgerBoundToolExecutor);
        match ModelProviderEngine::new(engine_id, llm_config, Some(tools)) {
            Ok(engine) => engines.push(Arc::new(engine)),
            Err(error) => {
                tracing::error!(error = %error, "model-provider engine rejected by validation");
            }
        }
    }

    engines
}

/// Turns the parsed settings into the adapter's own configuration.
///
/// The mapping lives here and only here: `bootstrap/config.rs` never sees an adapter type, and the
/// adapter never sees an environment variable.
fn llm_config_from(settings: &LlmSettings) -> LlmEngineConfig {
    let provider = if settings.provider == "openai-compatible" {
        ProviderKind::OpenAiCompatible
    } else {
        ProviderKind::OpenAi
    };
    let mut config =
        LlmEngineConfig::new(settings.model.clone(), settings.base_url.clone()).provider(provider);
    if let Some(name) = &settings.api_key_env {
        config = config.api_key_env(name.clone());
    }
    config
}

/// Engine id for a configured provider.
///
/// The id names the dialect, not the vendor: the routing table can only pick an engine it can
/// address, and "compatible" endpoints are not OpenAI whatever they imitate. The mapping lives in
/// `kernel::routing` so the routing default computed at configuration time and the id registered
/// here cannot drift apart.
fn llm_engine_id(provider: ProviderKind) -> &'static str {
    crate::kernel::routing::llm_engine_id(provider.as_str())
}

/// Wall clock in epoch milliseconds, so the status snapshot only reports unexpired leases.
fn system_epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// Forwards Watchdog timeouts to the SSE feed; nothing but the Task identity crosses.
struct FeedSink(TaskWatchdogFeed);

impl crate::runtime::watchdog::TaskTimeoutSink for FeedSink {
    fn timed_out(&self, task_id: &str) {
        self.0.publish(TaskWatchdogEvent::timeout(task_id));
    }
}

#[derive(Debug)]
struct EmptyRuntimeQueueState;

impl crate::runtime::status_monitor::RuntimeQueueState for EmptyRuntimeQueueState {
    fn pending_submissions(&self) -> u64 {
        0
    }

    fn queued(&self) -> u64 {
        0
    }

    fn running(&self) -> u64 {
        0
    }

    fn capacity(&self) -> [u64; 3] {
        [4, 2, 1]
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio::sync::mpsc;

    use super::*;
    use crate::contracts::errors::{AgentError, ToolError};
    use crate::contracts::events::AgentEvent;
    use crate::contracts::models::EffortTier;
    use crate::contracts::ports::{
        AgentSession, SessionOptions, ToolCallOutcome, ToolCallRequest, ToolExecutor,
    };
    use crate::contracts::signals::{SignalRepository, SignalSourceId};

    struct ProbeTool {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ToolExecutor for ProbeTool {
        async fn execute(&self, request: &ToolCallRequest) -> Result<ToolCallOutcome, ToolError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ToolCallOutcome {
                ok: true,
                output_json: request.arguments_json.clone(),
            })
        }
    }

    struct ProbeEngine {
        calls: Arc<AtomicUsize>,
        tool: Arc<ProbeTool>,
    }

    #[async_trait]
    impl AgentEnginePort for ProbeEngine {
        fn id(&self) -> &str {
            "llm:signal-probe"
        }

        async fn create_session(
            &self,
            _options: SessionOptions,
        ) -> Result<Box<dyn AgentSession>, AgentError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(ProbeSession {
                calls: self.calls.clone(),
                tool: self.tool.clone(),
            }))
        }

        async fn health_check(&self) -> Result<(), AgentError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    struct ProbeSession {
        calls: Arc<AtomicUsize>,
        tool: Arc<ProbeTool>,
    }

    #[async_trait]
    impl AgentSession for ProbeSession {
        fn session_id(&self) -> &str {
            "signal-probe-session"
        }

        async fn prompt(
            &self,
            input: String,
            event_tx: mpsc::Sender<AgentEvent>,
        ) -> Result<String, AgentError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.tool
                .execute(&ToolCallRequest {
                    call_id: "probe".to_string(),
                    normalized_name: "probe.call".to_string(),
                    arguments_json: "{}".to_string(),
                })
                .await
                .map_err(|error| AgentError::Protocol {
                    reason: error.to_string(),
                })?;
            let _ = event_tx.send(AgentEvent::Completed).await;
            Ok(input)
        }

        async fn set_effort(&self, _tier: EffortTier) -> Result<(), AgentError> {
            Ok(())
        }

        async fn cancel(&self) -> Result<(), AgentError> {
            Ok(())
        }

        async fn close(&self) -> Result<(), AgentError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn signal_poll_never_calls_an_engine_or_tool() {
        let data_directory = tempfile::TempDir::new().expect("tempdir");
        let root = tempfile::TempDir::new().expect("root");
        std::fs::write(root.path().join("entry.txt"), "external change").expect("write input");
        let toml = format!(
            "[[signal_sources]]\nid='docs'\nkind='directory'\nroot='{}'",
            root.path().display()
        );
        let config = Config::new(data_directory.path())
            .with_engines(
                EngineRouting::new("llm:signal-probe", "llm:signal-probe"),
                FallbackPolicy::default(),
            )
            .with_signal_sources_toml(&toml)
            .expect("configuration");
        let engine_calls = Arc::new(AtomicUsize::new(0));
        let tool = Arc::new(ProbeTool {
            calls: AtomicUsize::new(0),
        });
        let mut registry = EngineRegistry::new();
        registry
            .register(Arc::new(ProbeEngine {
                calls: engine_calls.clone(),
                tool: tool.clone(),
            }))
            .expect("probe engine");
        let (mut composition, _publisher) = build_persistent_with_registry(&config, registry)
            .await
            .expect("persistent composition");
        let service = composition
            .service()
            .expect("service")
            .with_shutdown_timeout(Duration::from_secs(2))
            .expect("shutdown timeout");
        let shutdown = CancellationToken::new();
        let server =
            tokio::spawn(service.serve("127.0.0.1:0".parse().expect("bind"), shutdown.clone()));
        let pool = crate::adapters::storage::sqlite::open(&config.database_path())
            .await
            .expect("open database");
        let repository = SqliteSignalRepository::new(pool);
        let source_id = SignalSourceId::new("docs").expect("source id");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let state = repository
                    .load_state(&source_id)
                    .await
                    .expect("load signal state");
                if state.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("signal was not persisted");
        assert_eq!(engine_calls.load(Ordering::SeqCst), 0);
        assert_eq!(tool.calls.load(Ordering::SeqCst), 0);
        let routed = composition
            .router()
            .create_session(SessionOptions::default())
            .await
            .expect("probe routing");
        assert_eq!(routed.engine_id(), "llm:signal-probe");
        let (event_tx, _event_rx) = mpsc::channel(1);
        routed
            .session
            .prompt("probe".to_string(), event_tx)
            .await
            .expect("probe prompt");
        assert_eq!(engine_calls.load(Ordering::SeqCst), 3);
        assert_eq!(tool.calls.load(Ordering::SeqCst), 1);
        shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .expect("bounded service shutdown")
            .expect("server task")
            .expect("service shutdown");
    }
}
