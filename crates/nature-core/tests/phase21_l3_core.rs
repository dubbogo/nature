// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 21 L3 core changes against a real temporary Git repository, the real SQLite
//! evolution ledger and the real approval runtime, with a fake gate runner (RFC 0268
//! section 9, L3 rows). The real cargo gates are covered by one `#[ignore]`d test.

use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use nature_core::adapters::gates::cargo::CargoGateRunner;
use nature_core::adapters::skills::audit_repo::AuditRepo;
use nature_core::adapters::skills::store::LocalSkillFiles;
use nature_core::adapters::storage::sqlite::approvals::SqliteApprovalRepository;
use nature_core::adapters::storage::sqlite::evolution::SqliteEvolutionRepository;
use nature_core::adapters::storage::sqlite::ledger::{SqliteOperationLedger, SqliteTaskLedger};
use nature_core::adapters::storage::sqlite::resource_locks::SqliteResourceLockRepository;
use nature_core::adapters::storage::sqlite::{migration_delta_after_second_run, open};
use nature_core::adapters::worktree::git::GitWorktreeAdapter;
use nature_core::adapters::worktree::l3::GitL3Worktree;
use nature_core::contracts::errors::StorageError;
use nature_core::contracts::evolution::{
    EvolutionAuditEvent, EvolutionRepository, EvolutionRequest, EvolutionStatus, EvolutionTarget,
    EvolutionTier, RequestId,
};
use nature_core::contracts::evolution_l3::{
    FORBIDDEN_L3_PATHS, GateError, GateResult, GateRunner, L3Gate, L3WorktreeError, L3WorktreePort,
    PathPolicyVerdict, check_path_policy,
};
use nature_core::contracts::models::{AttemptId, TaskId, TaskStatus};
use nature_core::contracts::ports::{
    ResourceLeaseRequest, ResourceLockRepository, TaskRepository, TaskTransition,
};
use nature_core::kernel::scoped_token::ScopedTokenManager;
use nature_core::runtime::evolution_l1::{L1Outcome, L1SkillPipeline};
use nature_core::runtime::evolution_l3::{
    CleanupOutcome, EvolutionL3Error, L3ApprovalBinding, L3CorePipeline, L3Outcome, L3Policy,
    L3PolicyError,
};
use sqlx::SqlitePool;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

type Stack = L3CorePipeline<
    SqliteApprovalRepository,
    SqliteTaskLedger,
    SqliteResourceLockRepository,
    GitWorktreeAdapter,
    SqliteOperationLedger,
>;

const RUNTIME_PREFIX: &str = "crates/nature-core/src/runtime/";
const LOCK_KEY: &str = "evolution";

struct TestClock {
    now: Mutex<i64>,
}

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(1_000),
        })
    }

    fn advance(&self, millis: i64) {
        *self.now.lock().expect("clock") += millis;
    }

    fn closure(self: &Arc<Self>) -> nature_core::runtime::evolution_l1::Clock {
        let clock = self.clone();
        Arc::new(move || *clock.now.lock().expect("clock"))
    }
}

type GatePlan = Result<GateResult, GateError>;

type GateHook = Box<dyn Fn(L3Gate, &Path) + Send>;

/// Records every gate it is asked to run and replays a scripted outcome per call.
struct FakeGates {
    ran: Mutex<Vec<L3Gate>>,
    plan: Mutex<VecDeque<GatePlan>>,
    on_run: Mutex<Option<GateHook>>,
}

impl FakeGates {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            ran: Mutex::new(Vec::new()),
            plan: Mutex::new(VecDeque::new()),
            on_run: Mutex::new(None),
        })
    }

    /// Scripts the next outcomes: `passes` passes, then `tail`.
    fn script(&self, passes: usize, tail: Vec<GatePlan>) {
        let mut plan = VecDeque::new();
        plan.extend((0..passes).map(|_| Ok(GateResult::Passed)));
        plan.extend(tail);
        *self.plan.lock().expect("plan") = plan;
    }

    fn ran(&self) -> Vec<L3Gate> {
        self.ran.lock().expect("ran").clone()
    }

    fn reset_ran(&self) {
        self.ran.lock().expect("ran").clear();
    }

    fn on_run(&self, hook: impl Fn(L3Gate, &Path) + Send + 'static) {
        *self.on_run.lock().expect("hook") = Some(Box::new(hook));
    }
}

#[async_trait]
impl GateRunner for FakeGates {
    async fn run(
        &self,
        gate: L3Gate,
        worktree: &Path,
        _timeout_millis: u64,
        _cancellation: CancellationToken,
    ) -> Result<GateResult, GateError> {
        self.ran.lock().expect("ran").push(gate);
        if let Some(hook) = self.on_run.lock().expect("hook").as_ref() {
            hook(gate, worktree);
        }
        self.plan
            .lock()
            .expect("plan")
            .pop_front()
            .unwrap_or(Ok(GateResult::Passed))
    }
}

type PortFactory = Box<dyn Fn(&Path, &Path) -> Arc<dyn L3WorktreePort>>;

fn real_port() -> PortFactory {
    Box::new(|source, root| Arc::new(GitL3Worktree::new(source, root)))
}

/// Delegates to the real adapter and optionally moves `HEAD` where the pipeline must notice.
struct DriftingWorktree {
    inner: GitL3Worktree,
    drift_after_create: bool,
    commit_before_patch: bool,
    commit_fails: bool,
}

fn drifting_port(
    drift_after_create: bool,
    commit_before_patch: bool,
    commit_fails: bool,
) -> PortFactory {
    Box::new(move |source, root| {
        Arc::new(DriftingWorktree {
            inner: GitL3Worktree::new(source, root),
            drift_after_create,
            commit_before_patch,
            commit_fails,
        })
    })
}

impl L3WorktreePort for DriftingWorktree {
    fn create(&self, request_id: &str, stable_commit: &str) -> Result<PathBuf, L3WorktreeError> {
        let path = self.inner.create(request_id, stable_commit)?;
        if self.drift_after_create {
            git(
                &path,
                &["commit", "--allow-empty", "-qm", "drift", "--no-verify"],
            );
        }
        Ok(path)
    }
    fn resolve(&self, request_id: &str) -> Result<PathBuf, L3WorktreeError> {
        self.inner.resolve(request_id)
    }
    fn head(&self, worktree: &Path) -> Result<String, L3WorktreeError> {
        self.inner.head(worktree)
    }
    fn apply_patch(&self, worktree: &Path, patch: &[u8]) -> Result<(), L3WorktreeError> {
        self.inner.apply_patch(worktree, patch)
    }
    fn changed_paths(&self, worktree: &Path) -> Result<Vec<String>, L3WorktreeError> {
        self.inner.changed_paths(worktree)
    }
    fn discard_changes(&self, worktree: &Path) -> Result<(), L3WorktreeError> {
        self.inner.discard_changes(worktree)
    }
    fn commit_all(&self, worktree: &Path, request_id: &str) -> Result<String, L3WorktreeError> {
        if self.commit_fails {
            return Err(L3WorktreeError::Git("commit"));
        }
        if self.commit_before_patch {
            // The patch commit ends up one commit above the stable commit.
            git(
                worktree,
                &[
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "in between",
                    "--no-verify",
                ],
            );
        }
        self.inner.commit_all(worktree, request_id)
    }
    fn first_parent(
        &self,
        worktree: &Path,
        commit: &str,
    ) -> Result<Option<String>, L3WorktreeError> {
        self.inner.first_parent(worktree, commit)
    }
    fn has_uncommitted_changes(&self, worktree: &Path) -> Result<bool, L3WorktreeError> {
        self.inner.has_uncommitted_changes(worktree)
    }
    fn remove(&self, worktree: &Path, request_id: &str) -> Result<(), L3WorktreeError> {
        self.inner.remove(worktree, request_id)
    }
}

struct Harness {
    _source: TempDir,
    _data: TempDir,
    source: PathBuf,
    data_dir: PathBuf,
    pool: SqlitePool,
    evolution: Arc<SqliteEvolutionRepository>,
    pipeline: Stack,
    stable_commit: String,
    clock: Arc<TestClock>,
    gates: Arc<FakeGates>,
    binding: L3ApprovalBinding,
}

async fn new_harness(port: PortFactory, allowed_paths: Vec<String>) -> Harness {
    new_harness_with(port, allowed_paths, 604_800_000).await
}

async fn new_harness_with(
    port: PortFactory,
    allowed_paths: Vec<String>,
    retention_millis: u64,
) -> Harness {
    let source = tempfile::tempdir_in(std::env::temp_dir()).expect("source tempdir");
    let data = tempfile::tempdir_in(std::env::temp_dir()).expect("data tempdir");
    let source_dir = source.path().to_path_buf();
    let data_dir = data.path().to_path_buf();
    git(&source_dir, &["init", "-q", "-b", "main"]);
    write(
        &source_dir.join("crates/nature-core/src/runtime/mod.rs"),
        b"base\n",
    );
    write(&source_dir.join("docs/guide.md"), b"guide\n");
    git(&source_dir, &["add", "--all"]);
    git(
        &source_dir,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "base",
            "--no-verify",
        ],
    );
    let stable_commit = git(&source_dir, &["rev-parse", "HEAD"]).trim().to_string();

    let pool = open(&data_dir.join("nature.db")).await.expect("open");
    migration_delta_after_second_run(&pool)
        .await
        .expect("migrate");
    seed_running_task(&pool, "task", "attempt", "session").await;
    seed_running_task(&pool, "other", "attempt-other", "session").await;

    let evolution = Arc::new(SqliteEvolutionRepository::new(pool.clone()));
    let clock = TestClock::new();
    let gates = FakeGates::new();
    let state = GitWorktreeAdapter::new(source_dir.clone(), data_dir.join("worktrees"));
    let pipeline = L3CorePipeline::new(
        evolution.clone(),
        port(&source_dir, &data_dir.join("worktrees")),
        gates.clone(),
        L3Policy::new(allowed_paths, 1_800_000, retention_millis).expect("policy"),
        vec![LOCK_KEY.to_string()],
        SqliteApprovalRepository::new(pool.clone()),
        SqliteTaskLedger::new(pool.clone()),
        SqliteResourceLockRepository::new(pool.clone()),
        state,
        SqliteOperationLedger::new(pool.clone()),
        Arc::new(Mutex::new(ScopedTokenManager::new())),
        clock.closure(),
    );
    Harness {
        _source: source,
        _data: data,
        source: source_dir,
        data_dir,
        pool,
        evolution,
        pipeline,
        stable_commit,
        clock,
        gates,
        binding: L3ApprovalBinding {
            task_id: TaskId::new("task"),
            attempt_id: AttemptId::new("attempt"),
            session_id: "session".to_string(),
        },
    }
}

async fn seed_running_task(pool: &SqlitePool, task: &str, attempt: &str, session: &str) {
    sqlx::query("INSERT OR IGNORE INTO sessions (id, created_at) VALUES (?, 1)")
        .bind(session)
        .execute(pool)
        .await
        .expect("seed session");
    sqlx::query("INSERT INTO tasks (id, status, updated_at) VALUES (?, 'running', 1)")
        .bind(task)
        .execute(pool)
        .await
        .expect("seed task");
    sqlx::query(
        "INSERT INTO attempts (id, task_id, session_id, reason, started_at) \
         VALUES (?, ?, ?, 'initial', 1)",
    )
    .bind(attempt)
    .bind(task)
    .bind(session)
    .execute(pool)
    .await
    .expect("seed attempt");
}

fn l3_request(id: &str, stable_commit: &str, paths: &[&str]) -> EvolutionRequest {
    EvolutionRequest {
        request_id: RequestId::new(id),
        tier: EvolutionTier::L3,
        target: EvolutionTarget::CorePatch {
            paths: paths.iter().map(|path| (*path).to_string()).collect(),
        },
        stable_commit: Some(stable_commit.to_string()),
        authorization_ref: "test-authority".to_string(),
        created_at_millis: 1,
    }
}

fn l1_request(id: &str) -> EvolutionRequest {
    EvolutionRequest {
        request_id: RequestId::new(id),
        tier: EvolutionTier::L1,
        target: EvolutionTarget::Skill {
            slug: "../escape".to_string(),
            relative_path: "SKILL.md".to_string(),
            content_sha256: "a".repeat(64),
        },
        stable_commit: None,
        authorization_ref: "test-authority".to_string(),
        created_at_millis: 1,
    }
}

/// Adds one file under the Runtime source prefix.
fn patch_adding(path: &str) -> Vec<u8> {
    format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,1 @@\n+pub fn extra() {{}}\n"
    )
    .into_bytes()
}

async fn create(harness: &Harness, request: EvolutionRequest) {
    harness.evolution.create(request).await.expect("create");
}

async fn run(harness: &Harness, id: &str, patch: &[u8]) -> L3Outcome {
    harness
        .pipeline
        .run(
            &RequestId::new(id),
            patch,
            &harness.binding,
            &CancellationToken::new(),
        )
        .await
        .expect("run")
}

async fn decide(harness: &Harness, id: &str, granted: bool) -> Result<L3Outcome, EvolutionL3Error> {
    harness
        .pipeline
        .decide(
            &RequestId::new(id),
            &harness.binding,
            granted,
            "reviewer",
            &CancellationToken::new(),
        )
        .await
}

/// Acts as the scheduler on the granted Task: re-acquires the configured resource and
/// commits `Queued -> Running`. `Err` carries the lock error when another Task holds the
/// resource, as in production.
async fn scheduler_resumes(harness: &Harness) -> Result<(), String> {
    SqliteResourceLockRepository::new(harness.pool.clone())
        .acquire_all(ResourceLeaseRequest {
            task_id: TaskId::new("task"),
            keys: vec![LOCK_KEY.to_string()],
            expires_at_millis: 10_000_000,
        })
        .await
        .map_err(|error| error.to_string())?;
    SqliteTaskLedger::new(harness.pool.clone())
        .commit_transition(TaskTransition {
            task_id: TaskId::new("task"),
            from: TaskStatus::Queued,
            to: TaskStatus::Running,
            event_kind: "scheduled".to_string(),
            event_payload: "{}".to_string(),
            outbox_event_id: "scheduled-task".to_string(),
            outbox_topic: "task.lifecycle".to_string(),
            timestamp_millis: 1_000,
        })
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

async fn status(harness: &Harness, id: &str) -> EvolutionStatus {
    harness
        .evolution
        .get(&RequestId::new(id))
        .await
        .expect("record")
        .status
}

async fn audit(harness: &Harness, id: &str) -> Vec<EvolutionAuditEvent> {
    harness
        .evolution
        .list_audit(&RequestId::new(id))
        .await
        .expect("audit")
}

async fn task_status(harness: &Harness, task: &str) -> String {
    sqlx::query_scalar::<_, String>("SELECT status FROM tasks WHERE id = ?")
        .bind(task)
        .fetch_one(&harness.pool)
        .await
        .expect("task status")
}

async fn approval_status(harness: &Harness, id: &str) -> String {
    sqlx::query_scalar::<_, String>("SELECT status FROM approvals WHERE id = ?")
        .bind(format!("evolution-{id}"))
        .fetch_one(&harness.pool)
        .await
        .expect("approval")
}

/// `None` when no ticket exists, otherwise whether it was consumed.
async fn ticket_consumed(harness: &Harness, id: &str) -> Option<bool> {
    sqlx::query_scalar::<_, Option<i64>>("SELECT consumed_at FROM sandbox_tickets WHERE id = ?")
        .bind(format!("evolution-{id}"))
        .fetch_optional(&harness.pool)
        .await
        .expect("ticket")
        .map(|consumed_at| consumed_at.is_some())
}

async fn held_locks(harness: &Harness, task: &str) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM resource_locks WHERE owner_task_id = ?")
        .bind(task)
        .fetch_one(&harness.pool)
        .await
        .expect("locks")
}

fn worktree_path(harness: &Harness, id: &str) -> PathBuf {
    harness.data_dir.join("worktrees").join(id)
}

fn git(root: &Path, arguments: &[&str]) -> String {
    let empty_config = std::env::temp_dir().join("nature-l3-test-gitconfig");
    fs::write(&empty_config, []).expect("empty git config");
    let mut all = vec![
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
    ];
    all.extend_from_slice(arguments);
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(&all)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", &empty_config)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {all:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, content).expect("write");
}

fn branch_exists(source: &Path, id: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(source)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/evolution/{id}"),
        ])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

async fn applied(harness: &Harness, id: &str) -> String {
    create(harness, l3_request(id, &harness.stable_commit, &[])).await;
    let outcome = run(
        harness,
        id,
        &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
    )
    .await;
    let L3Outcome::AwaitingApproval { commit, .. } = outcome else {
        panic!("expected AwaitingApproval, got {outcome:?}");
    };
    let outcome = decide(harness, id, true).await.expect("decide");
    assert!(
        matches!(outcome, L3Outcome::ResumePending { .. }),
        "{outcome:?}"
    );
    assert_eq!(task_status(harness, "task").await, "queued");
    scheduler_resumes(harness).await.expect("schedule");
    let outcome = decide(harness, id, true).await.expect("resumed decide");
    assert!(matches!(outcome, L3Outcome::Applied { .. }), "{outcome:?}");
    commit
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).expect("read_dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .expect("strip")
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                files.insert(name, fs::read(&path).expect("read"));
            }
        }
    }
    walk(root, root, &mut files);
    files
}

/// Source checkout state the pipeline must leave alone, plus the paths Git may add.
#[derive(Debug)]
struct SourceState {
    head: String,
    index: Vec<u8>,
    work_tree: BTreeMap<String, Vec<u8>>,
    refs: Vec<String>,
    git_files: BTreeMap<String, Vec<u8>>,
}

fn source_state(source: &Path) -> SourceState {
    let dot_git = source.join(".git");
    let git_files = tree(&dot_git)
        .into_iter()
        .filter(|(name, _)| {
            // RFC 0268 section 4: Git may add the evolution ref, its reflog, the
            // allocated `.git/worktrees/<name>` entry and the commit's own objects (the
            // object store is shared by every Worktree; new objects are additive and
            // immutable). `packed-refs` is only Git's packed representation of the refs,
            // whose values are compared separately; nothing else may change.
            !name.starts_with("worktrees/")
                && name != "packed-refs"
                && !name.starts_with("objects/")
                && !name.starts_with("refs/heads/evolution/")
                && !name.starts_with("logs/refs/heads/evolution/")
        })
        .collect();
    let refs = git(
        source,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    )
    .lines()
    .filter(|reference| !reference.starts_with("refs/heads/evolution/"))
    .map(str::to_string)
    .collect();
    let work_tree = tree(source)
        .into_iter()
        .filter(|(name, _)| name != ".git" && !name.starts_with(".git/"))
        .collect();
    SourceState {
        head: fs::read_to_string(dot_git.join("HEAD")).expect("HEAD"),
        index: fs::read(dot_git.join("index")).expect("index"),
        work_tree,
        refs,
        git_files,
    }
}

fn changed_keys(
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
) -> Vec<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|key| before.get(*key) != after.get(*key))
        .map(|key| (*key).clone())
        .collect()
}

#[tokio::test]
async fn l3_rejects_forbidden_path_before_running_gates() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    create(
        &harness,
        l3_request(
            "forbidden",
            &harness.stable_commit,
            &[&format!("{RUNTIME_PREFIX}extra.rs"), "docs/guide.md"],
        ),
    )
    .await;
    let outcome = run(
        &harness,
        "forbidden",
        &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
    )
    .await;
    assert_eq!(
        outcome,
        L3Outcome::Rejected {
            reason: "path not allowed: docs/guide.md".to_string()
        }
    );
    assert_eq!(
        status(&harness, "forbidden").await,
        EvolutionStatus::Rejected
    );
    assert!(harness.gates.ran().is_empty(), "gates must not run");
    assert!(
        matches!(
            audit(&harness, "forbidden").await.last(),
            Some(EvolutionAuditEvent::ValidationFinished {
                gate: Some(gate),
                passed: false,
                detail: Some(detail),
            }) if gate == "l3_patch" && detail == "path not allowed: docs/guide.md"
        ),
        "audit must name the path policy"
    );
    // The patch was discarded so the retention cleanup can remove the Worktree later.
    let path = worktree_path(&harness, "forbidden");
    assert!(path.exists());
    assert_eq!(git(&path, &["status", "--porcelain=v1"]), "");
}

#[tokio::test]
async fn l3_rejects_supervisor_paths_even_if_configured() {
    for forbidden in FORBIDDEN_L3_PATHS {
        let policy = L3Policy::new(
            vec![format!("{forbidden}/src/"), RUNTIME_PREFIX.to_string()],
            1,
            1,
        );
        assert_eq!(
            policy,
            Err(L3PolicyError::ForbiddenPrefix(0)),
            "{forbidden}"
        );
        assert_eq!(
            check_path_policy(
                &format!("{forbidden}/src/lib.rs"),
                &[RUNTIME_PREFIX.to_string()]
            ),
            PathPolicyVerdict::Forbidden,
            "{forbidden}"
        );
    }
    assert_eq!(
        check_path_policy(
            "crates\\Nature-Supervisor\\src\\lib.rs",
            &["crates/".to_string()]
        ),
        PathPolicyVerdict::Forbidden
    );
    assert_eq!(
        check_path_policy("tools/archcheck/tests/fixtures/v61_phase22/expected", &[]),
        PathPolicyVerdict::Forbidden
    );
    assert_eq!(
        check_path_policy("tools/archcheck/tests/fixtures/v54_x/expected", &[]),
        PathPolicyVerdict::NotAllowed
    );
    // Component-aware: a sibling crate that only shares the name prefix is not forbidden.
    assert_eq!(
        check_path_policy(
            "crates/nature-supervisor-tools/src/lib.rs",
            &["crates/".to_string()]
        ),
        PathPolicyVerdict::Allowed
    );
    assert_eq!(
        check_path_policy("../outside", &["../".to_string()]),
        PathPolicyVerdict::Malformed
    );
    assert_eq!(
        check_path_policy(".git/config", &[".git/".to_string()]),
        PathPolicyVerdict::Malformed
    );

    // A configuration that stops short of the Supervisor paths is accepted, and a patch that
    // reaches them is still refused.
    let harness = new_harness(
        real_port(),
        vec![
            "crates/nature-core/".to_string(),
            "tools/archcheck/tests/fixtures/v4".to_string(),
        ],
    )
    .await;
    for (id, path) in [
        ("supervisor", "crates/nature-supervisor/src/lib.rs"),
        (
            "fixture",
            "tools/archcheck/tests/fixtures/v60_phase21/expected",
        ),
    ] {
        create(&harness, l3_request(id, &harness.stable_commit, &[path])).await;
        let outcome = run(&harness, id, &patch_adding(path)).await;
        assert_eq!(
            outcome,
            L3Outcome::Rejected {
                reason: format!("supervisor path: {path}")
            },
            "{id}"
        );
    }
    assert!(harness.gates.ran().is_empty());
}

#[tokio::test]
async fn l3_gate_failure_rejected_without_requesting_approval() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    let gates = L3Gate::ALL;
    for (index, gate) in gates.into_iter().enumerate() {
        let id = format!("gate-{index}");
        harness.gates.reset_ran();
        create(&harness, l3_request(&id, &harness.stable_commit, &[])).await;
        harness.gates.script(index, vec![Ok(GateResult::Failed)]);
        let outcome = run(
            &harness,
            &id,
            &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
        )
        .await;
        assert_eq!(
            outcome,
            L3Outcome::Rejected {
                reason: "gate failed".to_string()
            },
            "{gate}"
        );
        let events = audit(&harness, &id).await;
        assert!(
            matches!(
                events.last(),
                Some(EvolutionAuditEvent::ValidationFinished {
                    gate: Some(name),
                    passed: false,
                    detail: Some(_),
                }) if name == gate.name()
            ),
            "{gate}: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, EvolutionAuditEvent::AwaitingApproval { .. })),
            "{gate}: approval must not be requested"
        );
        let approvals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM approvals")
            .fetch_one(&harness.pool)
            .await
            .expect("approvals");
        assert_eq!(approvals, 0, "{gate}");
        assert_eq!(harness.gates.ran(), gates[..=index].to_vec(), "{gate}");
        assert_eq!(
            git(&worktree_path(&harness, &id), &["status", "--porcelain=v1"]),
            ""
        );
    }
}

#[tokio::test]
async fn l3_rechecks_the_path_policy_after_the_gates_before_committing() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    create(
        &harness,
        l3_request("post-gate", &harness.stable_commit, &[]),
    )
    .await;
    harness.gates.on_run(|gate: L3Gate, worktree: &Path| {
        if gate == L3Gate::Archcheck {
            // The patch's own code runs with the Worktree writable.
            write(
                &worktree.join("crates/nature-supervisor/src/lib.rs"),
                b"smuggled\n",
            );
            write(&worktree.join("docs/extra.md"), b"smuggled\n");
        }
    });
    let outcome = run(
        &harness,
        "post-gate",
        &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
    )
    .await;
    assert_eq!(
        outcome,
        L3Outcome::Rejected {
            reason: "path policy violated after gates: crates/nature-supervisor/src/lib.rs"
                .to_string()
        }
    );
    assert_eq!(harness.gates.ran(), L3Gate::ALL.to_vec());
    assert!(matches!(
        audit(&harness, "post-gate").await.last(),
        Some(EvolutionAuditEvent::ValidationFinished {
            gate: Some(gate),
            passed: false,
            detail: Some(detail),
        }) if gate == "l3_commit"
            && detail == "path policy violated after gates: crates/nature-supervisor/src/lib.rs"
    ));
    // Nothing was committed: the branch still points at the stable commit, the patch is
    // discarded.
    assert_eq!(
        git(
            &harness.source,
            &["rev-parse", "refs/heads/evolution/post-gate"]
        )
        .trim(),
        harness.stable_commit
    );
    let worktree = worktree_path(&harness, "post-gate");
    assert_eq!(
        git(&worktree, &["rev-parse", "HEAD"]).trim(),
        harness.stable_commit
    );
    assert_eq!(git(&worktree, &["status", "--porcelain=v1"]), "");
    assert!(!worktree.join("docs/extra.md").exists());
    let approvals: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM approvals")
        .fetch_one(&harness.pool)
        .await
        .expect("approvals");
    assert_eq!(approvals, 0);
}

#[tokio::test]
async fn l3_human_rejection_preserves_worktree_and_never_merges() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    let before = source_state(&harness.source);
    create(&harness, l3_request("reject", &harness.stable_commit, &[])).await;
    let outcome = run(
        &harness,
        "reject",
        &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
    )
    .await;
    let L3Outcome::AwaitingApproval {
        commit, worktree, ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        decide(&harness, "reject", false).await.expect("decide"),
        L3Outcome::Rejected {
            reason: "rejected by human".to_string()
        }
    );
    assert_eq!(status(&harness, "reject").await, EvolutionStatus::Rejected);
    assert!(matches!(
        audit(&harness, "reject").await.last(),
        Some(EvolutionAuditEvent::HumanDecided {
            granted: false,
            approver
        }) if approver == "reviewer"
    ));
    assert_eq!(approval_status(&harness, "reject").await, "denied");
    assert_eq!(task_status(&harness, "task").await, "needs_human_check");
    // Preserved for inspection: the Worktree exists at the rejected commit, nothing merged.
    assert!(worktree.exists());
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), commit);
    assert_eq!(git(&worktree, &["status", "--porcelain=v1"]), "");
    assert!(branch_exists(&harness.source, "reject"));
    let after = source_state(&harness.source);
    assert_eq!(after.head, before.head);
    assert_eq!(after.refs, before.refs);
    assert_eq!(after.index, before.index);
    assert_eq!(
        git(&harness.source, &["rev-parse", "HEAD"]).trim(),
        harness.stable_commit
    );
}

#[tokio::test]
async fn l3_has_no_runtime_path_to_merge_default_branch() {
    let sources = [
        include_str!("../src/runtime/evolution_l3.rs"),
        include_str!("../src/adapters/worktree/l3.rs"),
    ];
    for source in sources {
        for (number, line) in source.lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            // Git subcommands reach the adapter only as string literals.
            for verb in [
                "\"merge\"",
                "\"push\"",
                "\"pull\"",
                "\"rebase\"",
                "\"checkout\"",
            ] {
                assert!(
                    !code.contains(verb),
                    "line {} mentions {verb}: {line}",
                    number + 1
                );
            }
        }
    }
}

#[tokio::test]
async fn l1_l2_failure_never_escalates_tier() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    // L1: the real L1 pipeline refuses the request; the tier never changes.
    let files = Arc::new(
        LocalSkillFiles::new(
            harness.data_dir.join("skills"),
            AuditRepo::new(&harness.data_dir, &harness.data_dir.join("evolution-audit"))
                .expect("audit repo"),
        )
        .expect("skill files"),
    );
    let l1 = L1SkillPipeline::new(harness.evolution.clone(), files);
    harness
        .evolution
        .create(l1_request("l1"))
        .await
        .expect("create");
    let outcome = l1
        .apply(&RequestId::new("l1"), b"content", &CancellationToken::new())
        .await
        .expect("l1 apply");
    assert!(matches!(outcome, L1Outcome::Rejected { .. }), "{outcome:?}");
    // L2: the L3 pipeline refuses the request without touching it.
    harness
        .evolution
        .create(EvolutionRequest {
            request_id: RequestId::new("l2"),
            tier: EvolutionTier::L2,
            target: EvolutionTarget::Tool {
                directory: "tools/demo".to_string(),
                entry_point: "run.py".to_string(),
            },
            stable_commit: None,
            authorization_ref: "test-authority".to_string(),
            created_at_millis: 1,
        })
        .await
        .expect("create l2");
    assert!(matches!(
        harness
            .pipeline
            .run(
                &RequestId::new("l2"),
                b"",
                &harness.binding,
                &CancellationToken::new()
            )
            .await,
        Err(EvolutionL3Error::NotL3Request)
    ));
    for (id, tier) in [("l1", EvolutionTier::L1), ("l2", EvolutionTier::L2)] {
        let record = harness
            .evolution
            .get(&RequestId::new(id))
            .await
            .expect("record");
        assert_eq!(record.request.tier, tier, "{id}");
        assert!(
            matches!(
                record.status,
                EvolutionStatus::Rejected | EvolutionStatus::Requested
            ),
            "{id}: {:?}",
            record.status
        );
        assert!(
            !audit(&harness, id)
                .await
                .iter()
                .any(|event| matches!(event, EvolutionAuditEvent::TierEscalated { .. })),
            "{id}"
        );
    }
    // A finished request cannot change tier either.
    let error = harness
        .evolution
        .change_tier(
            &RequestId::new("l1"),
            EvolutionTier::L3,
            EvolutionTarget::CorePatch { paths: Vec::new() },
            Some(harness.stable_commit.clone()),
            "new-authority".to_string(),
            5,
        )
        .await
        .expect_err("terminal tier change");
    assert!(
        matches!(error, StorageError::PreconditionFailed { .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn tier_change_requires_new_authorization_and_is_audited() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    harness
        .evolution
        .create(l1_request("tier"))
        .await
        .expect("create");
    let id = RequestId::new("tier");
    let before = audit(&harness, "tier").await.len();
    let patch = patch_adding(&format!("{RUNTIME_PREFIX}extra.rs"));
    let cancel = CancellationToken::new();
    // No patch: refused before any ledger write.
    assert!(matches!(
        harness
            .pipeline
            .escalate_to_l3(
                &id,
                harness.stable_commit.clone(),
                "auth-2".to_string(),
                b"",
                &harness.binding,
                &cancel,
            )
            .await,
        Err(EvolutionL3Error::Storage(StorageError::PreconditionFailed { reason }))
            if reason == "escalation to L3 requires a patch"
    ));
    for (commit, authorization) in [
        ("abc".to_string(), "auth-2".to_string()),
        (harness.stable_commit.clone(), "  ".to_string()),
        (harness.stable_commit.clone(), "test-authority".to_string()),
    ] {
        assert!(
            matches!(
                harness
                    .pipeline
                    .escalate_to_l3(
                        &id,
                        commit,
                        authorization,
                        &patch,
                        &harness.binding,
                        &cancel,
                    )
                    .await,
                Err(EvolutionL3Error::Storage(
                    StorageError::PreconditionFailed { .. }
                ))
            ),
            "refused escalation"
        );
    }
    assert_eq!(
        audit(&harness, "tier").await.len(),
        before,
        "nothing audited on refusal"
    );
    assert_eq!(
        harness
            .evolution
            .get(&id)
            .await
            .expect("record")
            .request
            .tier,
        EvolutionTier::L1,
        "nothing written on refusal"
    );
    let outcome = harness
        .pipeline
        .escalate_to_l3(
            &id,
            harness.stable_commit.clone(),
            "auth-2".to_string(),
            &patch,
            &harness.binding,
            &cancel,
        )
        .await
        .expect("escalate");
    assert!(matches!(
        audit(&harness, "tier").await.iter().find(|event| matches!(
            event,
            EvolutionAuditEvent::TierEscalated { .. }
        )),
        Some(EvolutionAuditEvent::TierEscalated {
            from: EvolutionTier::L1,
            to: EvolutionTier::L3,
            authorization_ref
        }) if authorization_ref == "auth-2"
    ));
    let record = harness.evolution.get(&id).await.expect("record");
    assert_eq!(record.request.tier, EvolutionTier::L3);
    assert_eq!(record.request.authorization_ref, "auth-2");
    assert_eq!(
        record.request.stable_commit.as_deref(),
        Some(harness.stable_commit.as_str())
    );
    assert_eq!(record.status, EvolutionStatus::AwaitingApproval);
    // The escalation ran the L3 pipeline: a real approval bound to a gated commit.
    let L3Outcome::AwaitingApproval {
        approval_id,
        commit,
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(approval_id, "evolution-tier");
    assert_eq!(
        audit(&harness, "tier")
            .await
            .iter()
            .filter(|event| matches!(event, EvolutionAuditEvent::AwaitingApproval { .. }))
            .count(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM approvals WHERE id = ?")
            .bind(&approval_id)
            .fetch_one(&harness.pool)
            .await
            .expect("approval"),
        "requested"
    );
    assert_eq!(
        git(&worktree_path(&harness, "tier"), &["rev-parse", "HEAD"]).trim(),
        commit
    );
    assert_eq!(harness.gates.ran().len(), L3Gate::ALL.len());
    // De-escalation is not exposed by this pipeline; an L3 request is refused as such.
    harness
        .evolution
        .create(l3_request("already", &harness.stable_commit, &[]))
        .await
        .expect("create l3");
    assert!(matches!(
        harness
            .pipeline
            .escalate_to_l3(
                &RequestId::new("already"),
                harness.stable_commit.clone(),
                "auth-9".to_string(),
                &patch,
                &harness.binding,
                &cancel,
            )
            .await,
        Err(EvolutionL3Error::TierChangeRefused {
            current: EvolutionTier::L3
        })
    ));
}

#[tokio::test]
async fn evolution_never_writes_user_source_checkout() {
    let harness = new_harness_with(real_port(), vec![RUNTIME_PREFIX.to_string()], 1_000).await;
    let before = source_state(&harness.source);
    let commit = applied(&harness, "source").await;
    let during = source_state(&harness.source);
    assert_eq!(during.head, before.head);
    assert_eq!(during.index, before.index);
    assert_eq!(during.work_tree, before.work_tree);
    assert_eq!(during.refs, before.refs);
    assert!(
        changed_keys(&before.git_files, &during.git_files).is_empty(),
        "source .git changed: {:?}",
        changed_keys(&before.git_files, &during.git_files)
    );
    let all_refs = git(&harness.source, &["for-each-ref", "--format=%(refname)"]);
    let added_refs = all_refs
        .lines()
        .filter(|reference| reference.starts_with("refs/heads/evolution/"))
        .collect::<Vec<_>>();
    assert_eq!(added_refs, vec!["refs/heads/evolution/source"]);
    assert_eq!(
        git(
            &harness.source,
            &["rev-parse", "refs/heads/evolution/source"]
        )
        .trim(),
        commit
    );
    assert!(
        harness
            .source
            .join(".git/logs/refs/heads/evolution/source")
            .is_file()
    );
    assert!(harness.source.join(".git/worktrees/source").is_dir());
    assert_eq!(
        git(&harness.source, &["rev-parse", "HEAD"]).trim(),
        harness.stable_commit
    );

    // Retention, then cleanup restores the source `.git` exactly.
    assert_eq!(
        harness
            .pipeline
            .cleanup(&RequestId::new("source"))
            .await
            .expect("cleanup"),
        CleanupOutcome::Retained {
            reason: "retention window not elapsed".to_string()
        }
    );
    harness.clock.advance(1_000);
    assert_eq!(
        harness
            .pipeline
            .cleanup(&RequestId::new("source"))
            .await
            .expect("cleanup"),
        CleanupOutcome::Removed
    );
    assert!(!worktree_path(&harness, "source").exists());
    assert!(!branch_exists(&harness.source, "source"));
    let after = source_state(&harness.source);
    assert_eq!(after.head, before.head);
    assert_eq!(after.index, before.index);
    assert_eq!(after.work_tree, before.work_tree);
    assert_eq!(after.refs, before.refs);
    assert!(
        changed_keys(&before.git_files, &after.git_files).is_empty(),
        "source .git changed: {:?}",
        changed_keys(&before.git_files, &after.git_files)
    );
    assert_eq!(
        fs::read_dir(harness.source.join(".git/worktrees"))
            .map(|entries| entries.count())
            .unwrap_or(0),
        0
    );
    assert!(
        !harness
            .source
            .join(".git/logs/refs/heads/evolution/source")
            .exists()
    );
    assert_eq!(
        harness
            .pipeline
            .cleanup(&RequestId::new("source"))
            .await
            .expect("cleanup"),
        CleanupOutcome::Absent
    );
}

#[tokio::test]
async fn l3_stable_commit_mismatch_needs_human_check() {
    // HEAD moved after creation: caught before anything is applied.
    let harness = new_harness(
        drifting_port(true, false, false),
        vec![RUNTIME_PREFIX.to_string()],
    )
    .await;
    create(&harness, l3_request("drift", &harness.stable_commit, &[])).await;
    assert_eq!(
        run(
            &harness,
            "drift",
            &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
        )
        .await,
        L3Outcome::NeedsHumanCheck {
            reason: "worktree head is not the stable commit".to_string()
        }
    );
    assert!(harness.gates.ran().is_empty());
    assert!(worktree_path(&harness, "drift").exists(), "preserved");
    assert!(branch_exists(&harness.source, "drift"));

    // The patch commit is not a child of the stable commit: caught before approval.
    let harness = new_harness(
        drifting_port(false, true, false),
        vec![RUNTIME_PREFIX.to_string()],
    )
    .await;
    create(&harness, l3_request("parent", &harness.stable_commit, &[])).await;
    assert_eq!(
        run(
            &harness,
            "parent",
            &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
        )
        .await,
        L3Outcome::NeedsHumanCheck {
            reason: "patch commit is not on the stable commit".to_string()
        }
    );
    assert_eq!(harness.gates.ran(), L3Gate::ALL.to_vec());
    assert!(
        !audit(&harness, "parent")
            .await
            .iter()
            .any(|event| matches!(event, EvolutionAuditEvent::AwaitingApproval { .. }))
    );
}

#[tokio::test]
async fn l3_approval_with_matching_snapshot_and_ticket_applies_without_merging() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    let commit = applied(&harness, "apply").await;
    assert_eq!(status(&harness, "apply").await, EvolutionStatus::Applied);
    assert_eq!(
        task_status(&harness, "task").await,
        "completed",
        "the bound Task does not stay Running without an owner"
    );
    assert!(matches!(
        audit(&harness, "apply").await.last(),
        Some(EvolutionAuditEvent::Applied { digest_or_commit })
            if digest_or_commit == commit.as_str()
    ));
    assert!(audit(&harness, "apply").await.iter().any(|event| matches!(
        event,
        EvolutionAuditEvent::HumanDecided {
            granted: true,
            approver
        } if approver == "reviewer"
    )));
    assert_eq!(approval_status(&harness, "apply").await, "consumed");
    assert_eq!(ticket_consumed(&harness, "apply").await, Some(true));
    // Idempotent: the resumed Turn may be retried after `Applied`.
    let applied_rows = audit(&harness, "apply")
        .await
        .iter()
        .filter(|event| matches!(event, EvolutionAuditEvent::Applied { .. }))
        .count();
    assert_eq!(applied_rows, 1);
    assert_eq!(
        decide(&harness, "apply", true)
            .await
            .expect("second decide"),
        L3Outcome::Applied {
            commit: commit.clone()
        }
    );
    assert_eq!(
        audit(&harness, "apply")
            .await
            .iter()
            .filter(|event| matches!(event, EvolutionAuditEvent::Applied { .. }))
            .count(),
        1,
        "one Applied audit row after a repeated decide"
    );
    assert_eq!(status(&harness, "apply").await, EvolutionStatus::Applied);
    let operation: (String, String) =
        sqlx::query_as("SELECT status, tool_name FROM operations WHERE id = ?")
            .bind("evolution-apply")
            .fetch_one(&harness.pool)
            .await
            .expect("operation");
    assert_eq!(
        operation,
        ("Succeeded".to_string(), "evolution_l3_apply".to_string())
    );
    assert_eq!(
        held_locks(&harness, "task").await,
        0,
        "locks released after apply"
    );
    let worktree = worktree_path(&harness, "apply");
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), commit);
    assert_eq!(
        git(&worktree, &["rev-list", "--parents", "-n", "1", "HEAD"])
            .split_whitespace()
            .nth(1),
        Some(harness.stable_commit.as_str())
    );
    assert_eq!(
        git(&worktree, &["status", "--porcelain=v1"]),
        "",
        "clean after the commit"
    );
    assert_eq!(
        git(&harness.source, &["rev-parse", "HEAD"]).trim(),
        harness.stable_commit
    );
    assert_eq!(
        git(&harness.source, &["for-each-ref", "--format=%(refname)"]),
        "refs/heads/evolution/apply\nrefs/heads/main\n"
    );
}

#[tokio::test]
async fn l3_worktree_directory_already_existing_is_rejected_without_creating_anything() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    let existing = worktree_path(&harness, "existing");
    write(&existing.join("keep.txt"), b"keep");
    create(
        &harness,
        l3_request("existing", &harness.stable_commit, &[]),
    )
    .await;
    assert_eq!(
        run(
            &harness,
            "existing",
            &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
        )
        .await,
        L3Outcome::Rejected {
            reason: "worktree directory already exists".to_string()
        }
    );
    assert!(!branch_exists(&harness.source, "existing"));
    assert_eq!(fs::read(existing.join("keep.txt")).expect("kept"), b"keep");
    assert!(harness.gates.ran().is_empty());
}

#[tokio::test]
async fn l3_patch_apply_failure_fails_without_touching_the_worktree() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    create(&harness, l3_request("patch", &harness.stable_commit, &[])).await;
    assert_eq!(
        run(&harness, "patch", b"not a patch at all\n").await,
        L3Outcome::Failed {
            reason: "patch does not apply".to_string()
        }
    );
    assert!(matches!(
        audit(&harness, "patch").await.last(),
        Some(EvolutionAuditEvent::Failed { reason }) if reason == "patch does not apply"
    ));
    let worktree = worktree_path(&harness, "patch");
    assert_eq!(
        git(&worktree, &["rev-parse", "HEAD"]).trim(),
        harness.stable_commit
    );
    assert_eq!(git(&worktree, &["status", "--porcelain=v1"]), "");
    assert!(harness.gates.ran().is_empty());
}

#[tokio::test]
async fn l3_commit_failure_records_commit_failed() {
    let harness = new_harness(
        drifting_port(false, false, true),
        vec![RUNTIME_PREFIX.to_string()],
    )
    .await;
    create(&harness, l3_request("commit", &harness.stable_commit, &[])).await;
    assert_eq!(
        run(
            &harness,
            "commit",
            &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
        )
        .await,
        L3Outcome::Failed {
            reason: "commit_failed".to_string()
        }
    );
    assert!(matches!(
        audit(&harness, "commit").await.last(),
        Some(EvolutionAuditEvent::ValidationFinished {
            gate: Some(gate),
            passed: false,
            detail: Some(detail),
        }) if gate == "l3_commit" && detail == "commit_failed"
    ));
    assert_eq!(status(&harness, "commit").await, EvolutionStatus::Failed);
    assert_eq!(harness.gates.ran(), L3Gate::ALL.to_vec());
}

#[tokio::test]
async fn l3_gate_timeout_and_cancellation() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    create(&harness, l3_request("timeout", &harness.stable_commit, &[])).await;
    harness.gates.script(
        1,
        vec![Err(GateError::Timeout {
            gate: L3Gate::Clippy,
        })],
    );
    assert_eq!(
        run(
            &harness,
            "timeout",
            &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
        )
        .await,
        L3Outcome::Rejected {
            reason: "gate timed out".to_string()
        }
    );
    assert!(matches!(
        audit(&harness, "timeout").await.last(),
        Some(EvolutionAuditEvent::ValidationFinished {
            gate: Some(gate),
            passed: false,
            detail: Some(detail),
        }) if gate == "clippy" && detail == "gate timed out"
    ));
    assert_eq!(
        git(
            &worktree_path(&harness, "timeout"),
            &["status", "--porcelain=v1"]
        ),
        ""
    );

    // Cancelled while a gate runs.
    create(&harness, l3_request("cancel", &harness.stable_commit, &[])).await;
    let cancellation = CancellationToken::new();
    let trigger = cancellation.clone();
    harness.gates.on_run(move |gate, _| {
        if gate == L3Gate::Test {
            trigger.cancel()
        }
    });
    harness
        .gates
        .script(2, vec![Err(GateError::Cancelled { gate: L3Gate::Test })]);
    assert_eq!(
        harness
            .pipeline
            .run(
                &RequestId::new("cancel"),
                &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
                &harness.binding,
                &cancellation
            )
            .await
            .expect("run"),
        L3Outcome::Cancelled
    );
    assert!(matches!(
        audit(&harness, "cancel").await.last(),
        Some(EvolutionAuditEvent::Failed { reason }) if reason == "cancelled"
    ));
    assert_eq!(harness.gates.ran().last(), Some(&L3Gate::Test));

    // Cancelled before anything is created.
    create(&harness, l3_request("early", &harness.stable_commit, &[])).await;
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    assert_eq!(
        harness
            .pipeline
            .run(
                &RequestId::new("early"),
                b"",
                &harness.binding,
                &cancellation
            )
            .await
            .expect("run"),
        L3Outcome::Cancelled
    );
    assert!(!worktree_path(&harness, "early").exists());
    assert_eq!(status(&harness, "early").await, EvolutionStatus::Failed);
}

#[tokio::test]
async fn l3_snapshot_drift_after_approval_needs_human_check_and_keeps_the_worktree() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    create(&harness, l3_request("drifted", &harness.stable_commit, &[])).await;
    let outcome = run(
        &harness,
        "drifted",
        &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
    )
    .await;
    let L3Outcome::AwaitingApproval { worktree, .. } = outcome else {
        panic!("{outcome:?}");
    };
    fs::write(
        worktree.join("crates/nature-core/src/runtime/mod.rs"),
        "tampered\n",
    )
    .expect("tamper");
    assert!(matches!(
        decide(&harness, "drifted", true).await.expect("decide"),
        L3Outcome::ResumePending { .. }
    ));
    scheduler_resumes(&harness).await.expect("schedule");
    assert_eq!(
        decide(&harness, "drifted", true).await.expect("decide"),
        L3Outcome::NeedsHumanCheck {
            reason: "worktree drifted since approval".to_string()
        }
    );
    assert_eq!(task_status(&harness, "task").await, "needs_human_check");
    assert_eq!(held_locks(&harness, "task").await, 0);
    assert_eq!(
        status(&harness, "drifted").await,
        EvolutionStatus::NeedsHumanCheck
    );
    assert_eq!(approval_status(&harness, "drifted").await, "approved");
    assert!(
        ticket_consumed(&harness, "drifted").await.is_none(),
        "no ticket on drift"
    );
    assert!(worktree.exists(), "preserved");
    assert_ne!(git(&worktree, &["status", "--porcelain=v1"]), "");
    assert_eq!(
        git(&harness.source, &["rev-parse", "HEAD"]).trim(),
        harness.stable_commit
    );
}

#[tokio::test]
async fn l3_lock_conflict_is_resumable() {
    let harness = new_harness(real_port(), vec![RUNTIME_PREFIX.to_string()]).await;
    create(&harness, l3_request("locked", &harness.stable_commit, &[])).await;
    run(
        &harness,
        "locked",
        &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
    )
    .await;
    // `decide` never moves the Task onto `Running` itself.
    assert!(matches!(
        decide(&harness, "locked", true).await,
        Ok(L3Outcome::ResumePending { .. })
    ));
    assert_eq!(task_status(&harness, "task").await, "queued");
    assert_eq!(
        status(&harness, "locked").await,
        EvolutionStatus::AwaitingApproval
    );
    assert!(matches!(
        decide(&harness, "locked", true).await,
        Err(EvolutionL3Error::TaskNotRunning {
            status: TaskStatus::Queued
        })
    ));
    SqliteResourceLockRepository::new(harness.pool.clone())
        .acquire_all(ResourceLeaseRequest {
            task_id: TaskId::new("other"),
            keys: vec![LOCK_KEY.to_string()],
            expires_at_millis: 10_000_000,
        })
        .await
        .expect("hold lock");
    // The scheduler cannot resume while another Task holds the resource.
    assert!(scheduler_resumes(&harness).await.is_err());
    assert_eq!(task_status(&harness, "task").await, "queued");
    // The scheduler resumed the Task, but the lock expired before the Turn ran.
    sqlx::query("UPDATE tasks SET status = 'running' WHERE id = 'task'")
        .execute(&harness.pool)
        .await
        .expect("scheduler moved the task");
    assert!(matches!(
        decide(&harness, "locked", true).await,
        Err(EvolutionL3Error::LockNotHeld { key }) if key == LOCK_KEY
    ));
    assert_eq!(
        status(&harness, "locked").await,
        EvolutionStatus::AwaitingApproval
    );
    assert!(
        ticket_consumed(&harness, "locked").await.is_none(),
        "no ticket without the locks"
    );
    SqliteResourceLockRepository::new(harness.pool.clone())
        .release_all(&TaskId::new("other"))
        .await
        .expect("release");
    SqliteResourceLockRepository::new(harness.pool.clone())
        .acquire_all(ResourceLeaseRequest {
            task_id: TaskId::new("task"),
            keys: vec![LOCK_KEY.to_string()],
            expires_at_millis: 10_000_000,
        })
        .await
        .expect("re-acquire");
    assert!(matches!(
        decide(&harness, "locked", true).await.expect("decide"),
        L3Outcome::Applied { .. }
    ));
    assert_eq!(status(&harness, "locked").await, EvolutionStatus::Applied);
    assert_eq!(task_status(&harness, "task").await, "completed");
}

#[tokio::test]
async fn l3_cleanup_keeps_uncommitted_content_and_records_needs_human_check() {
    let harness = new_harness_with(real_port(), vec![RUNTIME_PREFIX.to_string()], 1_000).await;
    applied(&harness, "dirty").await;
    assert!(matches!(
        harness.pipeline.cleanup(&RequestId::new("dirty")).await,
        Ok(CleanupOutcome::Retained { .. })
    ));
    harness.clock.advance(1_000);
    let worktree = worktree_path(&harness, "dirty");
    fs::write(worktree.join("notes.txt"), b"human notes").expect("dirty");
    assert_eq!(
        harness
            .pipeline
            .cleanup(&RequestId::new("dirty"))
            .await
            .expect("cleanup"),
        CleanupOutcome::Retained {
            reason: "worktree has uncommitted content".to_string()
        }
    );
    assert_eq!(
        status(&harness, "dirty").await,
        EvolutionStatus::NeedsHumanCheck
    );
    assert_eq!(
        fs::read(worktree.join("notes.txt")).expect("kept"),
        b"human notes"
    );
    assert!(branch_exists(&harness.source, "dirty"));
    fs::remove_file(worktree.join("notes.txt")).expect("clean up");
    // Flagging the request restarted its retention window.
    harness.clock.advance(1_000);
    assert_eq!(
        harness
            .pipeline
            .cleanup(&RequestId::new("dirty"))
            .await
            .expect("cleanup"),
        CleanupOutcome::Removed
    );
    assert!(!worktree.exists());
    assert!(!branch_exists(&harness.source, "dirty"));

    // A request that is not final is refused.
    create(&harness, l3_request("open", &harness.stable_commit, &[])).await;
    assert!(matches!(
        harness.pipeline.cleanup(&RequestId::new("open")).await,
        Err(EvolutionL3Error::Storage(StorageError::Conflict { .. }))
    ));
}

#[tokio::test]
async fn l3_adapter_reads_back_the_real_worktree_path() {
    let source = tempfile::tempdir_in(std::env::temp_dir()).expect("source");
    let data = tempfile::tempdir_in(std::env::temp_dir()).expect("data");
    let source_dir = source.path().to_path_buf();
    git(&source_dir, &["init", "-q", "-b", "main"]);
    write(&source_dir.join("a.txt"), b"a\n");
    git(&source_dir, &["add", "--all"]);
    git(
        &source_dir,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "base",
            "--no-verify",
        ],
    );
    let head = git(&source_dir, &["rev-parse", "HEAD"]).trim().to_string();
    let port = GitL3Worktree::new(source_dir.clone(), data.path().join("worktrees"));
    // A colliding `.git/worktrees/<name>` entry forces Git to allocate a different name.
    fs::create_dir_all(source_dir.join(".git/worktrees/collide")).expect("collision");
    let path = port.create("collide", &head).expect("create");
    assert!(path.is_dir(), "{}", path.display());
    assert_eq!(port.resolve("collide").expect("resolve"), path);
    assert_eq!(port.head(&path).expect("head"), head);
    assert_eq!(port.resolve("missing"), Err(L3WorktreeError::Missing));
    assert_eq!(
        port.create("collide", &head),
        Err(L3WorktreeError::AlreadyExists)
    );
    port.apply_patch(&path, &patch_adding("b.txt"))
        .expect("apply");
    assert_eq!(port.changed_paths(&path).expect("changed"), vec!["b.txt"]);
    assert!(port.has_uncommitted_changes(&path).expect("dirty"));
    assert_eq!(
        port.remove(&path, "collide"),
        Err(L3WorktreeError::NotClean)
    );
    port.discard_changes(&path).expect("discard");
    assert!(!port.has_uncommitted_changes(&path).expect("clean"));
    port.apply_patch(&path, &patch_adding("b.txt"))
        .expect("apply");
    let commit = port.commit_all(&path, "collide").expect("commit");
    assert_eq!(
        port.first_parent(&path, &commit).expect("parent"),
        Some(head.clone())
    );
    assert_eq!(
        git(&path, &["log", "-1", "--format=%an <%ae> %s"]).trim(),
        "nature <nature@localhost> evolution: collide"
    );
    port.remove(&path, "collide").expect("remove");
    assert!(!path.exists());
    assert!(!branch_exists(&source_dir, "collide"));
    assert_eq!(git(&source_dir, &["rev-parse", "HEAD"]).trim(), head);
}

#[tokio::test]
async fn l3_policy_rejects_malformed_configuration() {
    assert_eq!(
        L3Policy::new(vec![], 1, 1),
        Err(L3PolicyError::EmptyAllowedPaths)
    );
    for prefix in [
        "",
        "  ",
        "/abs",
        "a/../b",
        ".git",
        "C:\\abs",
        "\\\\server\\share",
    ] {
        assert_eq!(
            L3Policy::new(vec![prefix.to_string()], 1, 1),
            Err(L3PolicyError::MalformedPrefix(0)),
            "{prefix:?}"
        );
    }
    assert!(L3Policy::new(vec![RUNTIME_PREFIX.to_string()], 1, 1).is_ok());
}

/// Runs the four real cargo gates on the real repository; ignored by default because it
/// takes as long as the gates themselves.
#[tokio::test]
#[ignore = "runs the real cargo gates inside a worktree of this repository"]
async fn l3_real_cargo_gates_pass_on_the_repository() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf();
    let data = tempfile::tempdir_in(std::env::temp_dir()).expect("data");
    let head = git(&repository, &["rev-parse", "HEAD"]).trim().to_string();
    let port = GitL3Worktree::new(repository, data.path().join("worktrees"));
    let worktree = port.create("real", &head).expect("create");
    port.apply_patch(
        &worktree,
        &patch_adding(&format!("{RUNTIME_PREFIX}extra.rs")),
    )
    .expect("apply");
    let runner = CargoGateRunner::default();
    for gate in L3Gate::ALL {
        let result = runner
            .run(gate, &worktree, 3_600_000, CancellationToken::new())
            .await;
        assert_eq!(result, Ok(GateResult::Passed), "{gate}");
    }
    port.discard_changes(&worktree).expect("discard");
    port.remove(&worktree, "real").expect("remove");
}
