// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 21 L2 offline tool validation (RFC 0268 section 3, test map section 9).
//!
//! These tests use a fake `Sandbox` and a fake ledger. They prove the Runtime's orchestration,
//! not that Docker isolates anything; the Docker arguments are asserted by the adapter tests.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use nature_core::bootstrap::{Config, build_persistent};
use nature_core::contracts::errors::StorageError;
use nature_core::contracts::evolution::{
    EvolutionAuditEvent, EvolutionRecord, EvolutionRepository, EvolutionRequest, EvolutionStatus,
    EvolutionTarget, EvolutionTier, RequestId,
};
use nature_core::contracts::sandbox::{
    Sandbox, SandboxCleanupResult, SandboxConfig, SandboxError, SandboxExecution, SandboxHandle,
};
use nature_core::runtime::evolution_l2::{
    L2Error, L2Limits, L2Outcome, L2ToolValidator, TAMPERED_DETAIL,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const TOOL_DIRECTORY: &str = "tools/greeter";
const ENTRY_POINT: &str = "run.py";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Behavior {
    #[default]
    Pass,
    Unavailable,
    Hang,
    MutateWorkspace,
    ExitNonZero,
}

#[derive(Debug, Clone, Default)]
struct SandboxState {
    behavior: Behavior,
    configs: Vec<SandboxConfig>,
    create_calls: usize,
    start_calls: usize,
    execute_calls: usize,
    stop_calls: usize,
    cleanup_calls: usize,
    /// Lifecycle calls in order, for example `["create", "start", "execute", "stop", "cleanup"]`.
    log: Vec<&'static str>,
}

#[derive(Clone, Default)]
struct FakeSandbox {
    state: Arc<Mutex<SandboxState>>,
}

impl FakeSandbox {
    fn with(behavior: Behavior) -> Self {
        Self {
            state: Arc::new(Mutex::new(SandboxState {
                behavior,
                ..SandboxState::default()
            })),
        }
    }

    fn with_state(&self) -> SandboxState {
        (*self.state.lock().unwrap()).clone()
    }

    fn record(&self, call: &'static str) {
        let mut state = self.state.lock().unwrap();
        state.log.push(call);
        match call {
            "start" => state.start_calls += 1,
            "execute" => state.execute_calls += 1,
            "stop" => state.stop_calls += 1,
            "cleanup" => state.cleanup_calls += 1,
            _ => {}
        }
    }
}

#[async_trait]
impl Sandbox for FakeSandbox {
    async fn create(&self, config: &SandboxConfig) -> Result<SandboxHandle, SandboxError> {
        let mut state = self.state.lock().unwrap();
        state.create_calls += 1;
        state.log.push("create");
        state.configs.push(config.clone());
        if state.behavior == Behavior::Unavailable {
            return Err(SandboxError::Unavailable {
                reason: "docker daemon is unavailable".to_string(),
            });
        }
        Ok(SandboxHandle {
            container_id: "container-1".to_string(),
            command: config.command.clone(),
        })
    }

    async fn start(&self, _handle: &SandboxHandle) -> Result<(), SandboxError> {
        self.record("start");
        Ok(())
    }

    async fn execute(&self, handle: &SandboxHandle) -> Result<SandboxExecution, SandboxError> {
        assert!(!handle.container_id.is_empty());
        let (behavior, workspace) = {
            let mut state = self.state.lock().unwrap();
            state.execute_calls += 1;
            state.log.push("execute");
            (
                state.behavior.clone(),
                state
                    .configs
                    .last()
                    .map(|config| PathBuf::from(&config.workspace))
                    .unwrap_or_default(),
            )
        };
        match behavior {
            Behavior::Hang => {
                tokio::time::sleep(Duration::from_secs(3600)).await;
                Ok(exit(0))
            }
            Behavior::MutateWorkspace => {
                std::fs::write(workspace.join("injected.py"), "print('injected')").unwrap();
                Ok(exit(0))
            }
            Behavior::ExitNonZero => Ok(exit(3)),
            Behavior::Pass | Behavior::Unavailable => Ok(exit(0)),
        }
    }

    async fn stop(&self, _handle: &SandboxHandle) -> Result<SandboxCleanupResult, SandboxError> {
        self.record("stop");
        Ok(SandboxCleanupResult::Completed)
    }

    async fn cleanup(&self, _handle: &SandboxHandle) -> Result<SandboxCleanupResult, SandboxError> {
        self.record("cleanup");
        Ok(SandboxCleanupResult::Completed)
    }
}

fn exit(code: i32) -> SandboxExecution {
    SandboxExecution {
        exit_code: code,
        output: "sensitive tool output".to_string(),
    }
}

#[derive(Debug, Default)]
struct LedgerState {
    records: HashMap<String, EvolutionRecord>,
    audit: HashMap<String, Vec<EvolutionAuditEvent>>,
    /// Makes the `-> Applied` transition fail, like a ledger outage after the registry write.
    fail_applied: bool,
}

#[derive(Clone, Default)]
struct FakeRepository {
    state: Arc<Mutex<LedgerState>>,
}

impl FakeRepository {
    fn status(&self, request_id: &RequestId) -> EvolutionStatus {
        self.state.lock().unwrap().records[request_id.as_str()].status
    }

    fn audit(&self, request_id: &RequestId) -> Vec<EvolutionAuditEvent> {
        self.state.lock().unwrap().audit[request_id.as_str()].clone()
    }

    fn fail_applied(&self) {
        self.state.lock().unwrap().fail_applied = true;
    }
}

#[async_trait]
impl EvolutionRepository for FakeRepository {
    async fn create(&self, request: EvolutionRequest) -> Result<(), StorageError> {
        let mut state = self.state.lock().unwrap();
        let request_id = request.request_id.as_str().to_string();
        if state.records.contains_key(&request_id) {
            return Err(StorageError::Conflict {
                resource: request_id,
            });
        }
        state.audit.insert(
            request_id.clone(),
            vec![EvolutionAuditEvent::RequestCreated {
                tier: request.tier,
                authorization_ref: request.authorization_ref.clone(),
            }],
        );
        state.records.insert(
            request_id,
            EvolutionRecord {
                request,
                status: EvolutionStatus::Requested,
            },
        );
        Ok(())
    }

    async fn get(&self, request_id: &RequestId) -> Result<EvolutionRecord, StorageError> {
        self.state
            .lock()
            .unwrap()
            .records
            .get(request_id.as_str())
            .cloned()
            .ok_or_else(|| StorageError::Conflict {
                resource: request_id.as_str().to_string(),
            })
    }

    async fn record_status(
        &self,
        request_id: &RequestId,
        expected: EvolutionStatus,
        next: EvolutionStatus,
        event: EvolutionAuditEvent,
        _at_millis: i64,
    ) -> Result<(), StorageError> {
        let mut state = self.state.lock().unwrap();
        if next == EvolutionStatus::Applied && state.fail_applied {
            return Err(StorageError::Unavailable {
                reason: "ledger offline".to_string(),
            });
        }
        let record =
            state
                .records
                .get_mut(request_id.as_str())
                .ok_or_else(|| StorageError::Conflict {
                    resource: request_id.as_str().to_string(),
                })?;
        if record.status != expected {
            return Err(StorageError::Conflict {
                resource: request_id.as_str().to_string(),
            });
        }
        record.status = next;
        state
            .audit
            .get_mut(request_id.as_str())
            .expect("audit exists")
            .push(event);
        Ok(())
    }

    async fn change_tier(
        &self,
        _request_id: &RequestId,
        _next: EvolutionTier,
        _stable_commit: Option<String>,
        _authorization_ref: String,
        _at_millis: i64,
    ) -> Result<(), StorageError> {
        Err(StorageError::PreconditionFailed {
            reason: "not used by L2".to_string(),
        })
    }

    async fn list_audit(
        &self,
        request_id: &RequestId,
    ) -> Result<Vec<EvolutionAuditEvent>, StorageError> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .audit
            .get(request_id.as_str())
            .cloned()
            .unwrap_or_default())
    }
}

struct Fixture {
    _temp: TempDir,
    data_dir: PathBuf,
    sandbox: FakeSandbox,
    repository: FakeRepository,
    validator: L2ToolValidator,
    registry: PathBuf,
}

fn limits(timeout_millis: u64) -> L2Limits {
    L2Limits::new(1.5, 268_435_456, 128, timeout_millis)
}

async fn new_fixture(behavior: Behavior, timeout_millis: u64) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let tool_dir = data_dir.join(TOOL_DIRECTORY);
    std::fs::create_dir_all(&tool_dir).unwrap();
    std::fs::write(tool_dir.join(ENTRY_POINT), "print('hello')\n").unwrap();
    let sandbox = FakeSandbox::with(behavior);
    let repository = FakeRepository::default();
    let validator = L2ToolValidator::new(
        Arc::new(repository.clone()),
        Arc::new(sandbox.clone()),
        data_dir.clone(),
        limits(timeout_millis),
    );
    let registry = data_dir.join("tools").join("registry.json");
    Fixture {
        _temp: temp,
        data_dir,
        sandbox,
        repository,
        validator,
        registry,
    }
}

fn l2_request(id: &str) -> EvolutionRequest {
    EvolutionRequest {
        request_id: RequestId::new(id),
        tier: EvolutionTier::L2,
        target: EvolutionTarget::Tool {
            directory: TOOL_DIRECTORY.to_string(),
            entry_point: ENTRY_POINT.to_string(),
        },
        stable_commit: None,
        authorization_ref: "operator:1".to_string(),
        created_at_millis: 1,
    }
}

async fn requested(fixture: &Fixture, id: &str) -> RequestId {
    let request = l2_request(id);
    let request_id = request.request_id.clone();
    fixture.repository.create(request).await.unwrap();
    request_id
}

async fn validate(fixture: &Fixture, request_id: &RequestId) -> Result<L2Outcome, L2Error> {
    fixture
        .validator
        .validate(request_id, &CancellationToken::new())
        .await
}

fn registry_entries(path: &Path) -> Vec<serde_json::Value> {
    serde_json::from_slice::<Vec<serde_json::Value>>(&std::fs::read(path).unwrap()).unwrap()
}

fn assert_no_registry(path: &Path) {
    assert!(!path.exists(), "no registry entry may be written");
    let temp = PathBuf::from(format!("{}.tmp", path.display()));
    assert!(!temp.exists(), "no temporary registry file may remain");
}

#[tokio::test]
async fn l2_passes_allow_network_false_to_sandbox() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-net").await;

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert!(matches!(outcome, L2Outcome::Passed { .. }), "{outcome:?}");
    let state = fixture.sandbox.with_state();
    assert_eq!(state.configs.len(), 1);
    assert!(!state.configs[0].allow_network);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Validating
    );
    assert_eq!(fixture.repository.audit(&request_id)[1..2], [started()]);
}

#[tokio::test]
async fn l2_passes_configured_limits_to_sandbox() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-limits").await;

    validate(&fixture, &request_id).await.unwrap();

    let config = &fixture.sandbox.with_state().configs[0];
    assert_eq!(config.cpu_count, 1.5);
    assert_eq!(config.memory_bytes, 268_435_456);
    assert_eq!(config.process_limit, 128);
    assert_eq!(config.command, ["/usr/bin/python3", "/workspace/run.py"]);
    assert_eq!(
        Path::new(&config.workspace),
        fixture.data_dir.join(TOOL_DIRECTORY)
    );
}

#[tokio::test]
async fn l2_timeout_fails_and_cleans_up_without_registering() {
    let mut fixture = new_fixture(Behavior::Hang, 60_000).await;
    fixture.validator = L2ToolValidator::new(
        Arc::new(fixture.repository.clone()),
        Arc::new(fixture.sandbox.clone()),
        fixture.data_dir.clone(),
        limits(50),
    );
    let request_id = requested(&fixture, "req-timeout").await;

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert_eq!(
        outcome,
        L2Outcome::Failed {
            reason: "timeout".to_string()
        }
    );
    let state = fixture.sandbox.with_state();
    assert_eq!((state.stop_calls, state.cleanup_calls), (1, 1));
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Failed
    );
    assert_eq!(
        fixture.repository.audit(&request_id).last(),
        Some(&EvolutionAuditEvent::Failed {
            reason: "timeout".to_string()
        })
    );
    assert!(
        fixture
            .validator
            .register(&request_id, &"0".repeat(64))
            .await
            .is_err()
    );
    assert_no_registry(&fixture.registry);
}

#[tokio::test]
async fn l2_rejects_disallowed_file_type_or_missing_entry_before_spawn() {
    // Disallowed file type.
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-exe").await;
    std::fs::write(
        fixture.data_dir.join(TOOL_DIRECTORY).join("helper.exe"),
        [0u8, 1],
    )
    .unwrap();

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert_eq!(
        outcome,
        L2Outcome::Rejected {
            reason: "disallowed file type: helper.exe".to_string()
        }
    );
    assert_eq!(fixture.sandbox.with_state().create_calls, 0);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Rejected
    );

    // Missing entry point.
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let mut request = l2_request("req-missing");
    request.target = EvolutionTarget::Tool {
        directory: TOOL_DIRECTORY.to_string(),
        entry_point: "absent.py".to_string(),
    };
    let request_id = request.request_id.clone();
    fixture.repository.create(request).await.unwrap();

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert!(matches!(outcome, L2Outcome::Rejected { .. }), "{outcome:?}");
    assert_eq!(fixture.sandbox.with_state().create_calls, 0);

    // Entry point escaping through `..`.
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    std::fs::write(fixture.data_dir.join("outside.py"), "print(1)").unwrap();
    let mut request = l2_request("req-escape");
    request.target = EvolutionTarget::Tool {
        directory: TOOL_DIRECTORY.to_string(),
        entry_point: "../outside.py".to_string(),
    };
    let request_id = request.request_id.clone();
    fixture.repository.create(request).await.unwrap();

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert!(matches!(outcome, L2Outcome::Rejected { .. }), "{outcome:?}");
    assert_eq!(fixture.sandbox.with_state().create_calls, 0);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Rejected
    );
}

#[tokio::test]
async fn l2_tampered_after_validation_needs_human_check_and_does_not_register() {
    let fixture = new_fixture(Behavior::MutateWorkspace, 60_000).await;
    let request_id = requested(&fixture, "req-tamper").await;
    let before = nature_core::runtime::evolution_l2::digest_directory(
        &fixture.data_dir.join(TOOL_DIRECTORY),
    )
    .unwrap();

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert_eq!(outcome, L2Outcome::NeedsHumanCheck);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::NeedsHumanCheck
    );
    assert_eq!(
        fixture.repository.audit(&request_id).last(),
        Some(&EvolutionAuditEvent::ValidationFinished {
            gate: Some("l2_sandbox".to_string()),
            passed: false,
            detail: Some(TAMPERED_DETAIL.to_string()),
        })
    );
    assert_eq!(fixture.sandbox.with_state().cleanup_calls, 1);
    assert!(
        fixture
            .validator
            .register(&request_id, &before)
            .await
            .is_err()
    );
    assert_no_registry(&fixture.registry);
}

#[tokio::test]
async fn l2_failed_registration_leaves_no_registry_entry() {
    // The registry's parent would be a regular file: the write cannot succeed.
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-regfail").await;
    let L2Outcome::Passed { digest } = validate(&fixture, &request_id).await.unwrap() else {
        panic!("validation must pass");
    };
    let blocked_relative = Path::new(TOOL_DIRECTORY)
        .join(ENTRY_POINT)
        .join("registry.json");
    let blocked = fixture.data_dir.join(&blocked_relative);
    let validator = L2ToolValidator::new(
        Arc::new(fixture.repository.clone()),
        Arc::new(fixture.sandbox.clone()),
        fixture.data_dir.clone(),
        limits(60_000),
    )
    .with_registry_path(&blocked_relative);

    let error = validator.register(&request_id, &digest).await;

    assert!(matches!(error, Err(L2Error::Io { .. })), "{error:?}");
    assert_no_registry(&blocked);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Validating
    );

    // An existing registry that is not valid JSON is left byte-for-byte untouched.
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-corrupt").await;
    let L2Outcome::Passed { digest } = validate(&fixture, &request_id).await.unwrap() else {
        panic!("validation must pass");
    };
    std::fs::create_dir_all(fixture.registry.parent().unwrap()).unwrap();
    std::fs::write(&fixture.registry, b"{not json").unwrap();

    let error = fixture.validator.register(&request_id, &digest).await;

    assert_eq!(error, Err(L2Error::CorruptRegistry));
    assert_eq!(std::fs::read(&fixture.registry).unwrap(), b"{not json");
    assert_no_registry(&fixture.registry.parent().unwrap().join("registry.json.tmp"));
}

#[tokio::test]
async fn l2_unavailable_sandbox_fails_without_host_fallback() {
    let fixture = new_fixture(Behavior::Unavailable, 60_000).await;
    let request_id = requested(&fixture, "req-unavailable").await;

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert_eq!(
        outcome,
        L2Outcome::Failed {
            reason: "sandbox unavailable".to_string()
        }
    );
    let state = fixture.sandbox.with_state();
    assert_eq!(
        (state.create_calls, state.start_calls, state.execute_calls),
        (1, 0, 0)
    );
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Failed
    );
    assert_no_registry(&fixture.registry);
}

#[tokio::test]
async fn l2_register_then_revoke_round_trip() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-roundtrip").await;
    let L2Outcome::Passed { digest } = validate(&fixture, &request_id).await.unwrap() else {
        panic!("validation must pass");
    };

    fixture
        .validator
        .register(&request_id, &digest)
        .await
        .unwrap();

    let body = std::fs::read_to_string(&fixture.registry).unwrap();
    assert!(
        body.starts_with(&format!(
            "[{{\"digest\":\"{digest}\",\"entry_point\":\"run.py\",\"request_id\":\"req-roundtrip\"}}]\n"
        )),
        "registry must be canonical JSON: {body}"
    );
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Applied
    );
    assert_eq!(
        fixture.repository.audit(&request_id).last(),
        Some(&EvolutionAuditEvent::Applied {
            digest_or_commit: digest.clone()
        })
    );

    fixture.validator.revoke(&request_id).await.unwrap();
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::RolledBack
    );
    assert_eq!(
        fixture.repository.audit(&request_id).last(),
        Some(&EvolutionAuditEvent::RolledBack {
            commit: digest.clone()
        })
    );
    assert_eq!(
        registry_entries(&fixture.registry),
        Vec::<serde_json::Value>::new()
    );
    assert_eq!(
        fixture.validator.revoke(&request_id).await,
        Err(L2Error::NotApplied)
    );
}

#[tokio::test]
async fn l2_rejects_directory_outside_data_dir_before_sandbox_create() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    // A real directory that exists but lies outside the data directory.
    let outside = fixture.data_dir.parent().unwrap().join("outside-tools");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join(ENTRY_POINT), "print('hello')\n").unwrap();
    let tool_dir = fixture.data_dir.join(TOOL_DIRECTORY);
    let relative = tool_dir
        .strip_prefix(fixture.data_dir.parent().unwrap())
        .unwrap();
    let outside_relative = format!("../{}", relative.to_string_lossy().replace('\\', "/"));

    for (id, directory) in [
        ("req-parent", outside_relative.as_str()),
        ("req-absolute", &outside.to_string_lossy()),
        ("req-dotdot", "tools/../tools/greeter"),
        ("req-data-dir", "."),
        ("req-colon", "tools:C/greeter"),
    ] {
        let mut request = l2_request(id);
        request.target = EvolutionTarget::Tool {
            directory: directory.to_string(),
            entry_point: ENTRY_POINT.to_string(),
        };
        let request_id = request.request_id.clone();
        fixture.repository.create(request).await.unwrap();

        let outcome = validate(&fixture, &request_id).await.unwrap();

        assert!(
            matches!(outcome, L2Outcome::Rejected { .. }),
            "{directory}: {outcome:?}"
        );
        assert_eq!(
            fixture.repository.status(&request_id),
            EvolutionStatus::Rejected
        );
    }
    assert_eq!(fixture.sandbox.with_state().create_calls, 0);
    assert!(
        std::fs::read_to_string(outside.join(ENTRY_POINT))
            .unwrap()
            .contains("hello")
    );
}

#[tokio::test]
async fn l2_register_rejects_directory_changed_after_validation() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-drift").await;
    let L2Outcome::Passed { digest } = validate(&fixture, &request_id).await.unwrap() else {
        panic!("validation must pass");
    };
    std::fs::write(
        fixture.data_dir.join(TOOL_DIRECTORY).join(ENTRY_POINT),
        "print('changed after validation')\n",
    )
    .unwrap();

    let error = fixture.validator.register(&request_id, &digest).await;

    assert_eq!(error, Err(L2Error::NotValidated));
    assert_no_registry(&fixture.registry);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Validating
    );
}

#[tokio::test]
async fn l2_register_refuses_digest_that_was_not_validated() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-stale").await;
    validate(&fixture, &request_id).await.unwrap();

    let error = fixture
        .validator
        .register(&request_id, &"a".repeat(64))
        .await;

    assert_eq!(error, Err(L2Error::NotValidated));
    assert_no_registry(&fixture.registry);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Validating
    );
}

#[tokio::test]
async fn l2_non_zero_exit_and_output_stay_out_of_the_audit() {
    let fixture = new_fixture(Behavior::ExitNonZero, 60_000).await;
    let request_id = requested(&fixture, "req-exit").await;

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert_eq!(
        outcome,
        L2Outcome::Failed {
            reason: "entry point exited with code 3".to_string()
        }
    );
    let audit = format!("{:?}", fixture.repository.audit(&request_id));
    assert!(!audit.contains("sensitive tool output"));
    assert_eq!(fixture.sandbox.with_state().cleanup_calls, 1);
}

fn started() -> EvolutionAuditEvent {
    EvolutionAuditEvent::ValidationStarted {
        gate: Some("l2_sandbox".to_string()),
    }
}

#[tokio::test]
async fn l2_nested_entry_point_validates_and_digest_ignores_creation_order() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let tool_dir = fixture.data_dir.join(TOOL_DIRECTORY);
    std::fs::remove_file(tool_dir.join(ENTRY_POINT)).unwrap();
    std::fs::create_dir_all(tool_dir.join("a").join("b")).unwrap();
    std::fs::write(tool_dir.join("a/b/run.py"), "print('nested')\n").unwrap();
    std::fs::write(tool_dir.join("a/lib.js"), "module.exports = 1;\n").unwrap();
    std::fs::write(tool_dir.join("z.ps1"), "Write-Output 1\n").unwrap();
    let digest = nature_core::runtime::evolution_l2::digest_directory(&tool_dir).unwrap();

    // Same content written in a different order into a second directory: identical digest.
    let other = tempfile::tempdir().unwrap();
    let other_dir = other.path().join("x");
    std::fs::create_dir_all(other_dir.join("a").join("b")).unwrap();
    std::fs::write(other_dir.join("z.ps1"), "Write-Output 1\n").unwrap();
    std::fs::write(other_dir.join("a/lib.js"), "module.exports = 1;\n").unwrap();
    std::fs::write(other_dir.join("a/b/run.py"), "print('nested')\n").unwrap();
    assert_eq!(
        nature_core::runtime::evolution_l2::digest_directory(&other_dir).unwrap(),
        digest
    );

    let mut request = l2_request("req-nested");
    request.target = EvolutionTarget::Tool {
        directory: TOOL_DIRECTORY.to_string(),
        entry_point: "a/b/run.py".to_string(),
    };
    let request_id = request.request_id.clone();
    fixture.repository.create(request).await.unwrap();

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert!(
        matches!(outcome, L2Outcome::Passed { digest: ref d } if *d == digest),
        "{outcome:?}"
    );
    assert_eq!(
        fixture.sandbox.with_state().configs[0].command,
        ["/usr/bin/python3", "/workspace/a/b/run.py"]
    );
    assert_eq!(
        fixture.sandbox.with_state().log,
        ["create", "start", "execute", "stop", "cleanup"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn l2_symlinked_subdirectory_is_rejected_before_create() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let tool_dir = fixture.data_dir.join(TOOL_DIRECTORY);
    let outside = fixture.data_dir.parent().unwrap().join("linked-target");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("innocent.py"), "print(1)\n").unwrap();
    std::os::unix::fs::symlink(&outside, tool_dir.join("linked")).unwrap();
    let request_id = requested(&fixture, "req-symlink-dir").await;

    let outcome = validate(&fixture, &request_id).await.unwrap();

    assert_eq!(
        outcome,
        L2Outcome::Rejected {
            reason: "disallowed file type: linked".to_string()
        }
    );
    assert_eq!(fixture.sandbox.with_state().create_calls, 0);
    assert!(outside.join("innocent.py").is_file());
}

#[tokio::test]
async fn l2_ledger_failure_after_registration_removes_the_entry_again() {
    let fixture = new_fixture(Behavior::Pass, 60_000).await;
    let request_id = requested(&fixture, "req-ledgerfail").await;
    let L2Outcome::Passed { digest } = validate(&fixture, &request_id).await.unwrap() else {
        panic!("validation must pass");
    };
    fixture.repository.fail_applied();

    let error = fixture.validator.register(&request_id, &digest).await;

    assert!(
        matches!(
            error,
            Err(L2Error::Storage(StorageError::Unavailable { .. }))
        ),
        "{error:?}"
    );
    assert_no_registry(&fixture.registry);
    // The request is back where it was: validated, not applied, nothing registered.
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Validating
    );
    assert!(
        !fixture
            .repository
            .audit(&request_id)
            .contains(&EvolutionAuditEvent::Applied {
                digest_or_commit: digest
            })
    );
}

#[tokio::test]
async fn l2_cancellation_fails_cleans_up_and_leaves_no_entry() {
    let fixture = new_fixture(Behavior::Hang, 60_000).await;
    let request_id = requested(&fixture, "req-cancel").await;
    let token = CancellationToken::new();
    let canceller = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        canceller.cancel();
    });

    let outcome = fixture
        .validator
        .validate(&request_id, &token)
        .await
        .unwrap();

    assert_eq!(
        outcome,
        L2Outcome::Failed {
            reason: "cancelled".to_string()
        }
    );
    let state = fixture.sandbox.with_state();
    assert_eq!((state.stop_calls, state.cleanup_calls), (1, 1));
    assert_eq!(state.log, ["create", "start", "execute", "stop", "cleanup"]);
    assert_eq!(
        fixture.repository.status(&request_id),
        EvolutionStatus::Failed
    );
    assert_eq!(
        fixture.repository.audit(&request_id).last(),
        Some(&EvolutionAuditEvent::Failed {
            reason: "cancelled".to_string()
        })
    );
    assert_no_registry(&fixture.registry);
}

#[tokio::test]
async fn composition_assembles_l2_only_when_evolution_is_configured() {
    let without = tempfile::tempdir().unwrap();
    let (composition, _publisher) = build_persistent(&Config::new(without.path()))
        .await
        .expect("composition without [evolution] boots");
    assert!(composition.evolution_l2().is_none());
    assert!(composition.evolution_repository().is_some());

    let with = tempfile::tempdir().unwrap();
    let stable_commit = "0123456789abcdef0123456789abcdef01234567";
    let toml = format!(
        "[[signal_sources]]\nid='docs'\nkind='feed'\nfeed_url='https://example.com/feed.json'\n\
         [evolution]\nskills_dir = \"skills\"\naudit_repo_dir = \"evolution-audit\"\n\
         tools_registry = \"tools/registry.json\"\nworktree_root = \"worktrees\"\n\
         [evolution.l2]\ncpu_count = 2\nmemory_bytes = 536870912\nprocess_limit = 64\n\
         timeout_millis = 30000\n\
         [evolution.l3]\nstable_commit = \"{stable_commit}\"\n\
         allowed_paths = [\"crates/nature-core/src/runtime/\"]\n\
         gate_timeout_millis = 1800000\nworktree_retention_millis = 604800000\n"
    );
    let config = Config::new(with.path())
        .with_signal_sources_toml(&toml)
        .expect("config");

    let (composition, _publisher) = build_persistent(&config)
        .await
        .expect("composition with [evolution] boots");

    let validator = composition.evolution_l2().expect("l2 validator");
    // The configured relative registry path resolved against `data_dir`, not the cwd.
    assert_eq!(
        validator.registry_path(),
        with.path().join("tools").join("registry.json")
    );
    assert!(!Path::new("tools").exists());
}

/// Source-level isolation test (spec section 17.6): across every product source file, the Docker
/// Sandbox adapter is constructed exactly once, inside the `[evolution]`-guarded L2 block of the
/// composition root, no public accessor hands out a `Sandbox`, and `main.rs` never touches it.
#[test]
fn composition_does_not_expose_sandbox_outside_l2() {
    fn rust_files(directory: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(directory).expect("read src directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                out.push(path);
            }
        }
    }

    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.len() > 10, "the scan must cover the whole crate");

    let mut constructions = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).expect("read source");
        // Only production code counts; a file's own `#[cfg(test)]` module may exercise it.
        let text = text
            .split("#[cfg(test)]")
            .next()
            .unwrap_or_default()
            .to_string();
        if file.ends_with("main.rs") {
            assert!(
                !text.contains("andbox"),
                "main.rs must not reference the Sandbox"
            );
        }
        for (index, line) in text.lines().enumerate() {
            if line.contains("DockerSandboxAdapter::new") {
                constructions.push((file.clone(), index, text.clone()));
            }
        }
    }
    assert_eq!(
        constructions.len(),
        1,
        "one assembly point only: {constructions:?}"
    );
    let (file, index, text) = constructions.pop().expect("construction");
    assert!(
        file.ends_with("bootstrap/composition_root.rs"),
        "{} must be the only assembly point",
        file.display()
    );

    let lines: Vec<&str> = text.lines().collect();
    // Walk upwards from the construction to the opening `config.evolution().map(` of the L2
    // block; crossing the block's closing `});` first means the adapter is built elsewhere.
    let mut guarded = false;
    for line in lines[..index].iter().rev() {
        if line.contains("DockerSandboxAdapter::new") {
            break;
        }
        if line.contains("config.evolution().map(") {
            guarded = true;
            break;
        }
        if line.trim() == "});" {
            break;
        }
    }
    assert!(
        guarded,
        "the adapter must be built inside the `[evolution]` guard"
    );

    for line in lines
        .iter()
        .filter(|line| line.trim_start().starts_with("pub fn"))
    {
        assert!(
            !line.contains("Sandbox"),
            "no public accessor may expose a Sandbox: {line}"
        );
    }
    for line in lines.iter().filter(|line| line.contains("pub ")) {
        assert!(
            !line.contains("DockerSandboxAdapter"),
            "the adapter type must not be part of the public surface: {line}"
        );
    }
}
