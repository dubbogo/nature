---
title: "RFC 0268: Phase 21 — Controlled Evolution L1 / L2 / L3"
description: "Phase 21 proposal: capability-evolution contracts that cannot grant themselves authority — atomic Skill writes in the data directory, offline restricted tool validation, Worktree-isolated core changes with human approval."
---

[简体中文](0268-phase21-controlled-evolution.md) | English

- Proposal Name: `phase21_controlled_evolution`
- Start Date: 2026-12-19
- RFC PR: [dubbogo/nature#268](https://github.com/dubbogo/nature/pull/268)
- Tracking Issue: [dubbogo/nature#221](https://github.com/dubbogo/nature/issues/221)

# Summary

Phase 21 classifies every capability change into three risk tiers and fixes one path per tier
that **cannot grant itself authority**:

- **L1 Skill**: writes only Skill files inside the data directory; strict slug and path
  validation, symlink rejection, temp file + atomic rename, a dedicated Git audit repository
  inside the data directory records every change, rollback is a revert.
- **L2 Tool**: tool files pass a file-type and entry-point allow-list, then are validated in the
  existing Sandbox with **network off by default** and bounded resources and time; the content
  digest before and after validation must match; registration and revocation are explicit.
- **L3 Core**: core changes happen only inside a Runtime-created Worktree; a fixed stable
  commit, a path policy, the fmt/clippy/test/archcheck gates and human approval;
  **the Runtime has no authority to merge the default branch**.

The tier of a request is fixed at creation. A tier change is an explicit audit event and needs
**new** human authorization; failures and uncertain outcomes never silently escalate a tier.
Every request, validation result, human decision and final state goes into an append-only
audit ledger.

This RFC introduces no new dependency and does not change the dependency set allowed by the root
`Cargo.toml` (it only raises `phase` to 21 so that archcheck's implemented phase range covers
Phase 21); it does not implement Phase 22.

# Motivation

Spec §16 Phase 21 requires "prefer auditable L1/L2 changes inside the data directory; only
enter L3 Worktree and human approval when the Runtime core must change". Without a contract,
three risks stay open:

1. A model may read "write a Skill" as "edit product source" and bypass approval.
2. A tool file can be swapped after validation (TOCTOU), so the registered content is not the
   validated content.
3. A failing retry may "escalate" to a higher tier to try its luck.

This RFC fixes every row of spec §17.21 as a testable boundary, so implementation PRs only have
to follow this document.

# Guide-level explanation

1. The caller submits an `EvolutionRequest` with a `tier` (L1/L2/L3) and a target description.
   The Runtime validates that the target matches the tier (an L1 target must be inside
   `skills_dir`; an L2 target must be a directory to validate; an L3 target must be a patch and
   a path list). A mismatch is `Rejected` without writing anything.
2. Each tier has one fixed pipeline: **validate → execute/validate → record audit → final
   state**. A failure stops at that step's failure state, never proceeds and never changes the
   tier.
3. L3 enters `AwaitingApproval` after all gates pass, releases resource locks and waits for a
   human decision. On approval it re-acquires locks, validates the Worktree snapshot and
   atomically consumes a one-shot ticket, then marks `Applied`. `Applied` means "approved and
   gated", **not** "merged".
4. Only a human can change the tier: the request carries a new authorization reference, the
   Runtime records a `TierEscalated` / `TierDeescalated` audit event and moves the request back
   to `AwaitingApproval` at the new tier.

# Reference-level explanation

## 1. Tiers and states

```rust
pub enum EvolutionTier { L1, L2, L3 }

pub enum EvolutionStatus {
    Requested,
    Validating,
    AwaitingApproval,
    Applied,
    Rejected,
    RolledBack,
    NeedsHumanCheck,
    Failed,
}

pub struct EvolutionRequest {
    pub request_id: RequestId,
    pub tier: EvolutionTier,
    pub target: EvolutionTarget,     // tier-specific payload, validated against tier
    pub stable_commit: Option<String>, // L3 only, 40-hex, captured at creation
    pub authorization_ref: String,    // non-empty; the authority that allowed this tier
    pub created_at_millis: i64,
}
```

- A `target` that does not match `tier` (for example an L1 request carrying a patch) is
  `Rejected` at creation.
- An empty `authorization_ref` rejects creation; nothing is audited.
- `stable_commit` is allowed and required for L3 only; an L1/L2 request carrying
  `stable_commit` is `Rejected`.

## 2. L1: atomic Skill writes inside the data directory

- **slug**: `^[a-z0-9][a-z0-9-]{0,62}$`. No path separators, no `..`, not empty.
- **relative path**: every segment of the target path `skills_dir/<slug>/...` must not be `..`,
  must not be absolute and must not contain NUL; after normalization it must still be inside
  `skills_dir` (compared segment by segment, not by string prefix).
- **symlink rejection**: run `symlink_metadata` on every existing component of the target path;
  if any component is a symbolic link (Unix) or carries the reparse-point attribute (Windows,
  read from `file_attributes()` of `std::fs::metadata`, no `unsafe`) → `Rejected` without
  touching the target.
- **atomic write**: create a temp file with the same prefix in the target's directory
  (`.<name>.tmp-<request_id>`), write the content, `sync_all`, `rename` to the target. On any
  failure: remove the temp file, leave the target unchanged, audit `Failed`.
- **digest**: compute the content digest (SHA-256, the same crate as the spec §10 Canonical JSON
  digest) before writing and re-read the target after writing; a mismatch → `NeedsHumanCheck`.
- **Git audit**: `audit_repo_dir` is a dedicated Git repository inside the data directory,
  `git init`-ed on first use. Every successful L1 write commits `l1: <slug>` with the
  request_id and digest in the body. The audit repository contains **only** audit commits,
  never product source; the product repository's `src/` is never a write target.
- **rollback**: `git revert --no-edit <commit>`, applied only to the audit repository; the Skill
  content is then restored from the previous commit in the audit repository. The rollback itself
  is a second audit event `RolledBack`.

## 3. L2: offline restricted tool validation

- **file-type allow-list**: only `.py`, `.sh`, `.ps1`, `.js`. Any other extension (including no
  extension, `.exe`, `.dll`, `.so`, `.rs`, symbolic links) → `Rejected`, no process is spawned.
- **entry-point allow-list**: the request declares one entry relative path; that file must exist
  inside the directory to validate and must be in the type allow-list; a missing or
  out-of-bounds entry → `Rejected`.
- **validation**: executed through the existing `Sandbox` Port;
  `SandboxConfig.allow_network = false`, `cpu_count` / `memory_bytes` / `process_limit` come
  from `[evolution.l2]`, wrapped in `tokio::time::timeout(timeout_millis)`. A timeout →
  `Failed` and the container is cleaned up (the case where `create` has not returned a
  container ID is defined in §7).
  - Container parameters: the image is the `SandboxConfig` default `nature-sandbox-image` (no
    config key); the directory under validation is mounted read-write at `/workspace`, with a
    read-only root filesystem, `no-new-privileges` and `--network none`; the entry point runs
    under a fixed interpreter chosen by extension (`.py` → `/usr/bin/python3`, `.sh` → `/bin/sh`,
    `.ps1` → `/usr/bin/pwsh`, `.js` → `/usr/bin/node`). The writable mount is an existing Port
    capability; the post-validation digest consistency check is its compensating control.
    The image is operator-supplied, must contain the four interpreters above and must support
    the existing Adapter's startup command `/bin/sh -c "sleep infinity"`; a missing interpreter
    surfaces as a non-zero exit code and the request is `Failed`.
  - Mount boundary: the directory under validation must be located inside `data_dir`; the
    Runtime normalizes and checks the request-supplied path before `create`, and a path
    outside `data_dir` → `Rejected` with no container created. The threat model is accidental
    damage and out-of-bounds writes by non-malicious scripts, not adversarial code; the
    writable mount is covered by the before/after digest check, and a mismatch means the tool
    is never registered.
  - Audit: `ValidationStarted.gate = "l2_sandbox"`; on success `ValidationFinished.detail` records
    the digest that passed, and registration recomputes the current directory digest and compares it.
- **unavailable**: `SandboxError::Unavailable` → `Failed`; there is **no** host fallback.
- **digest consistency**: compute a canonical digest of the directory before validation
  (sorted relative paths + per-file content digest) and again after; a mismatch → `ValidationFinished` records `detail = "tampered"`, the
  request enters `NeedsHumanCheck`, no registration.
- **registration and revocation**: the registry entry is written to `tools/registry.json`
  inside the data directory (canonical JSON), **only** after a successful validation with a
  matching digest. Revocation deletes the entry. A failed registration (for example a disk
  error) leaves no entry.
  Revocation removes the registry entry and records `Applied → RolledBack`
  (`RolledBack{commit}`; `commit` carries the revoked entry's digest).

## 4. L3: Worktree-isolated core changes

- **Worktree**: created by the existing `GitWorktreeAdapter`, branch `evolution/<request_id>`,
  based on `stable_commit`. The Worktree directory is `worktree_root/<request_id>` (under the data directory), never
  inside the user's source checkout.
  If `worktree_root/<request_id>` already exists the request is `Rejected` and nothing is created. Creating the Worktree necessarily writes two kinds of metadata into the source repository's
  `.git`: `refs/heads/evolution/<request_id>` and `.git/worktrees/<allocated>` — that directory name is allocated by Git and may carry a suffix on a basename collision (for example `request11`), so the Runtime must not assume it equals `<request_id>`; after creation it reads the actual path with `git worktree list --porcelain` and records it on the request, and every later check and cleanup uses that recorded path; the Runtime may
  write **only** those two (plus Git's own reflog for the new ref under `.git/logs/refs/heads/evolution/`) and never touches the source repository's index, working files or `HEAD`.
- **stable commit**: captured at request creation, 40 hex characters. Until the patch is committed (Worktree creation, patch application, gates) the Worktree
  `HEAD` must equal `stable_commit`, otherwise `NeedsHumanCheck`; after the patch is committed, the approval binds to the `evolution/<request_id>` commit and requires its first parent to still equal `stable_commit`.
- **patch application**: the patch is applied only inside that Worktree; a failure → `Failed`.
- **path policy**: every path touched by the patch must match one of
  `[evolution.l3] allowed_paths`; any mismatch → `Rejected` and **gates do not run**. The
  Phase 22 Supervisor paths (the Supervisor crate path — to be fixed by the Phase 22 RFC,
  currently reserved as `crates/nature-supervisor/**`, `tools/archcheck/tests/fixtures/v5[5-9]_*`,
  `tools/archcheck/tests/fixtures/v6*_*`) are
  always forbidden at the policy layer, even if configured.
- **gates**: run inside the Worktree in order `cargo fmt --all -- --check`,
  `cargo clippy --locked --workspace --all-targets -- -D warnings`,
  `cargo test --locked --workspace`, `cargo run --locked --quiet -p nature-archcheck`, each
  with `gate_timeout_millis`. Any failure → `Rejected`; the audit records the failing gate.
- **commit the patch**: after every gate passes, commit the patch as a single commit on `evolution/<request_id>` (author = the Runtime identity) so the Worktree stays clean and a later `git worktree remove` cannot fail on uncommitted changes; the approval targets exactly that commit. A commit failure (for example a git identity or hook rejection) → `Failed`, audited as `ValidationFinished` { passed: false, detail: "commit_failed" }.
- **human approval**: after the patch is committed, go through the existing
  `ApprovalRepository::enter_waiting` (resource locks released); on approval re-acquire locks,
  validate the snapshot with `WorktreeStateValidator` and atomically consume a one-shot ticket
  (30-second TTL). Human rejection → `Rejected`; snapshot drift → `NeedsHumanCheck`; in both cases
  the Worktree is preserved for inspection.
- **no automatic merge**: the Runtime has no path that merges into the default branch. After
  `Applied` a human decides whether to open a PR / merge.

## 5. Audit

The audit ledger is append-only (the adapter has no UPDATE/DELETE path). Event types:

| Event | Trigger | Required fields |
|---|---|---|
| `RequestCreated` | request passes validation | request_id, tier, authorization_ref |
| `TierEscalated` / `TierDeescalated` | human-initiated tier change | old/new tier, the **new** authorization_ref |
| `ValidationStarted` / `ValidationFinished` | L1 write, L2 validation, L3 gates and the patch commit | result (including the failed gate name); L2 additionally records `gate = "l2_sandbox"` and, on pass, the directory digest |
| `AwaitingApproval` / `HumanDecided` | L3 approval | decision, approver |
| `Applied` | successful final state | digest / commit |
| `RolledBack` | rollback complete | commit rolled back to; for L2 revocation, the revoked entry's digest |
| `Failed` / `NeedsHumanCheck` | failure or uncertainty | sanitized reason |

Audit content contains no prompt, model output, credential or full path; paths are recorded
only as data-directory-relative paths.

## 6. Configuration

```toml
[evolution]
skills_dir = "skills"          # relative to data_dir; must resolve inside data_dir
audit_repo_dir = "evolution-audit"
tools_registry = "tools/registry.json"
worktree_root = "worktrees"          # root of L3 Worktrees; must resolve inside `data_dir` with no `.git` found walking up

[evolution.l2]
cpu_count = 1.0
memory_bytes = 268435456
process_limit = 128
timeout_millis = 120000

[evolution.l3]
stable_commit = "<40-hex>"      # format checked at startup; existence is bound by the request
allowed_paths = ["crates/nature-core/src/runtime/"]
gate_timeout_millis = 1800000
worktree_retention_millis = 604800000   # how long a final-state Worktree is kept (default 7 days)
```

- `worktree_root` must satisfy two conditions at once: it is inside `data_dir`, and walking up from it must find no `.git` at all (so it is not inside any Git work tree). When `data_dir` itself lives inside a source checkout (for example a local development setup pointing `data_dir` at `workspace/` inside the repository), the two conditions cannot both hold and startup fails with `InvalidConfig` before the service loop is entered; this is a deliberate fail-fast — the §4 Worktree isolation promise outranks local convenience, so `data_dir` must live outside the repository.
- Unknown keys, missing keys, paths that resolve outside `data_dir`, or an invalid
  `stable_commit` → `InvalidConfig` at startup; the service loop is not entered.
- `allowed_paths` must not be empty; containing Supervisor paths → `InvalidConfig`.

## 7. Artifact ownership and cleanup

| Artifact | Owner | Cleanup |
|---|---|---|
| L1 temp file | L1 pipeline | removed on failure; does not exist after success |
| L1 target file | data directory | restored by rollback; never deleted automatically |
| audit repository commits | data directory | never deleted; rollback appends a revert commit |
| L2 directory under validation | caller (inside data directory) | cleaned by the caller after the final state |
| L2 Sandbox container | Sandbox Port | `stop` then `cleanup` on timeout/failure/completion; when the Runtime crashes during validation or `create` times out without returning a container ID, the leftover container is not reconciled automatically and the request stays in `Validating` for a human to handle (see "Manual identification and recovery of leftover containers") |
| L2 registry entry | data directory | deleted on revocation |
| L3 Worktree | Runtime | kept after the final state until `worktree_retention_millis` expires, then removed by `GitWorktreeAdapter`; the patch is committed on the branch so the Worktree is clean; **never** deletes uncommitted content — if the Worktree still has uncommitted changes, cleanup is skipped and `NeedsHumanCheck` is recorded |
| L3 branch ref `refs/heads/evolution/<request_id>` and the Git-allocated `.git/worktrees/<allocated>` | Runtime | removed together with the Worktree (after `worktree_retention_millis`): `git worktree remove` (removes `.git/worktrees/<allocated>`) then `git branch -D evolution/<request_id>` (removes the ref and its reflog); no other ref is touched |
| audit rows | data directory | never deleted |

## 8. Observability

- Counters `evolution_requests_total{tier,status}` and `evolution_gate_failures_total{gate}`.
- Logs contain only request_id, tier, status and a sanitized reason.

## 9. Test mapping (spec §17.21)

| §17.21 row | Test |
|---|---|
| L1 path traversal | `l1_rejects_parent_traversal_and_absolute_paths` |
| L1 symlink | `l1_rejects_symlinked_component_without_touching_target` |
| L1 atomic replace failure | `l1_rename_failure_removes_temp_and_leaves_target_untouched` |
| L1 Git audit and rollback | `l1_apply_commits_audit_and_rollback_reverts_content` |
| L1 never writes product `src/` | `l1_never_writes_outside_skills_dir` |
| L2 network off by default | `l2_passes_allow_network_false_to_sandbox` |
| L2 timeout | `l2_timeout_fails_and_cleans_up_without_registering` |
| L2 resource limits | `l2_passes_configured_limits_to_sandbox` |
| L2 disallowed file type / entry | `l2_rejects_disallowed_file_type_or_missing_entry_before_spawn` |
| L2 tampering after validation | `l2_tampered_after_validation_needs_human_check_and_does_not_register` |
| L2 failed registration rollback | `l2_failed_registration_leaves_no_registry_entry` |
| L3 stable commit | `l3_stable_commit_mismatch_needs_human_check` (also asserts that after the commit a first parent other than `stable_commit` → `NeedsHumanCheck`) |
| L3 Worktree isolation | `l3_patch_applies_only_inside_runtime_worktree` |
| L3 forbidden path | `l3_rejects_forbidden_path_before_running_gates` |
| L3 gate failure | `l3_gate_failure_rejected_without_requesting_approval` |
| L3 human rejection | `l3_human_rejection_preserves_worktree_and_never_merges` |
| L3 unapproved merge | `l3_has_no_runtime_path_to_merge_default_branch` |
| L1/L2 never escalate | `l1_l2_failure_never_escalates_tier` |
| tier change audit and re-authorization | `tier_change_requires_new_authorization_and_is_audited` |
| L2 mount boundary | `l2_rejects_directory_outside_data_dir_before_sandbox_create` |
| digest recomputed at registration | `l2_register_rejects_directory_changed_after_validation` |
| Docker Sandbox Adapter assembled only when `[evolution]` is configured, unreachable elsewhere | `composition_assembles_l2_only_when_evolution_is_configured`, `composition_does_not_expose_sandbox_outside_l2` |
| user source checkout untouched | `evolution_never_writes_user_source_checkout` (asserts: apart from `refs/heads/evolution/*`, their reflog and `.git/worktrees/*`, the source repository's index, working tree and `HEAD` are unchanged); `evolution_config_rejects_worktree_root_inside_any_git_worktree` (the §6 fail-fast rule) |
| immutable Phase 22 boundary | `l3_rejects_supervisor_paths_even_if_configured`; archcheck fixtures `v55_phase21_allowlist` / `v56_phase21_denied` pin the gate phase |

# Drawbacks

- L3 still needs a human to merge; this is deliberate, since automatic merging would erase the
  meaning of "human approval".
- The audit repository and the registry are new persistent artifacts in the data directory and
  must be covered by the backup policy.
- `worktree_root` must not sit inside any Git work tree, so a local development deployment that keeps `data_dir` inside the source checkout (such as `workspace/`) will not start; this is the deliberate fail-fast described in §6.
- On Windows the reparse-point check relies on `file_attributes()` without `unsafe` and cannot
  distinguish every reparse kind; this RFC chooses "reject all" over precise classification.

# Rationale and alternatives

- **Fixed tier vs runtime-adaptive tier**: adaptive lets the model "try another tier" after a
  failure, which is exactly what this RFC forbids; a fixed tier with explicit audited changes is
  simpler and more auditable.
- **L2 host fallback vs failure**: a host fallback would turn validation into "run arbitrary
  scripts on the user's machine"; failure is safer.
- **L3 automatic merge vs human merge**: automatic merge requires the Runtime to hold write
  authority over the default branch, which conflicts with the spec §9 permission enforcement point;
  human merge keeps the final enforcement point.

# Prior art

- Spec §10 Worktree snapshots and approval tickets; the human-verification model of the §12
  Operations Ledger; the Phase 6 `Sandbox` Port (Docker CLI, no host fallback).

# Unresolved questions

- The backup/export format of the audit repository is left to a deployment RFC; this document
  only fixes "inside the data directory, append-only".

# Future possibilities

- Skill discovery and hot-reload for L1 (needs alignment with the Phase 13 memory directory
  layout, separate RFC).
- Multi-entry signature verification for L2.
- Read-only mount and naming / startup reconciliation of leftover containers for L2 (needs a `Sandbox` Port extension).

# Manual identification and recovery of leftover containers

The existing Adapter neither names nor labels containers, and when `create` times out the Runtime never receives a container ID, so a leftover container can only be handled by the operator:

1. Confirm that no L2 validation is running (no L2 request in `Validating` with an active validation in the ledger, no validation in progress in the service log).
2. `docker ps -a --filter ancestor=nature-sandbox-image` lists every container of that image. In production the image is used only by L2, so once step 1 holds every listed container is a leftover.
3. Read the mount source with `docker inspect <id> --format '{{json .Mounts}}'` and compare it with the target directory of the L2 requests left in `Validating`, only to narrow down the "potentially affected" requests; when several requests share a directory, the owning request of a container cannot be asserted, so do not guess by the closest time.
4. Treat every container listed under step 1 as a leftover: remove it with `docker rm -f <id>`; then record all potentially affected requests as `NeedsHumanCheck` (detail = `"interrupted"`) so a human inspects the directory and decides between requesting again and `Rejected`.

# Manual reconciliation of a registry/ledger disagreement

The registry entry and the audit ledger can disagree after an interrupted registration or
revocation (the Runtime returns `RecoveryRequired` when its compensation fails; a process that
stops between the rename and the ledger commit returns nothing at all). The Runtime never
replays automatically and never executes an orphaned entry; a human reconciles as follows, and
every step is audited:

1. Entry present while the request is not `Applied`: delete the entry from `tools/registry.json`
   and record the request as `Rejected`.
2. Request `Applied` while the entry is absent: record the request as `NeedsHumanCheck`; a human
   then either registers it again (after a fresh validation) or revokes it.

# Amendments

- v1 (2026-12-19): initial proposal.
- v2 (2026-12-19): the amendment required by spec §14.1 / §17.6: L2 validation is the only sanctioned production assembly of the Docker Sandbox Adapter, and only when `[evolution]` is configured; adds the container parameters, the mount boundary and threat model, the fixed interpreters, the audit `gate` and digest binding, and the human-handling semantics for leftover containers and requests left in `Validating`.
- v3 (2026-12-19): L2 revocation is an audited transition: it removes the registry entry and records `Applied → RolledBack`, with `RolledBack{commit}` carrying the revoked entry's digest.
- v4 (2026-12-19): adds the appendix on manual reconciliation of a registry/ledger disagreement: entry without `Applied` → delete the entry and record `Rejected`; `Applied` without the entry → record `NeedsHumanCheck`, then re-register or revoke; no automatic replay.
