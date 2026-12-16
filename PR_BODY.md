# Which issue, spec section or RFC does this PR close?

Closes #65

# Rationale for this change

Phase 6 needs the Axum protocol boundary for task management after the task API and runtime service landed.

# What changes are included in this PR?

- Adds `/api/tasks`, `/api/tasks/{task_id}`, and `/api/tasks/{task_id}/cancel` routes.
- Adds request/response DTOs, stable JSON error bodies, and domain-error status mapping.
- Introduces the `TaskManagement` Port and implements it with the existing runtime `TaskManager`, keeping HTTP protocol translation separate from business rules.
- Adds `axum`, plus test-only `tower` and `http-body-util`, and updates the Phase 6 dependency scope.
- Adds HTTP API acceptance tests for valid operations, invalid input/JSON, domain errors, and unknown routes.

# Which Phase does this PR belong to?

Phase 6.

# Are there any user-facing changes?

Yes, this adds the Phase 6 task HTTP API surface. No persistence schema or configuration changes are included.

# Design contract check

- [x] State transitions only use legal edges from `domain/task_fsm.rs`; illegal transitions return domain errors.
- [x] Task status, `task_events` and `outbox` commit in one `BEGIN IMMEDIATE` transaction; no `pool.begin()` on a write path.
- [x] Side-effectful calls commit their `operations` row to `Executing` before the call; `Unknown` is never replayed automatically.
- [x] Approval path releases resource locks; post-approval re-acquire verifies Worktree `HEAD` and consumes the one-shot ticket atomically.
- [x] `contracts/` gained no infrastructure types (`sqlx`, `rusqlite`, `reqwest`, `rmcp`, `agent_client_protocol`) and no transaction handle.
- [x] Cancellation propagates through the flow and cleanup order is stated.
- [x] No credentials, tokens, prompts or model output in logs, events or traces.

# How was this change tested?

- `cargo fmt --all`
- `cargo test --locked -p nature-core --test phase6_http_task_api` (6 passed)
- `cargo clippy --locked --workspace --all-targets -- -D warnings`
- `cargo run --locked --quiet -p nature-archcheck`
- `cargo test --locked --workspace` (all suites passed except the known local `llm_effort` loopback timeouts; CI is authoritative)

# AI usage statement

OpenAI Codex assisted implementation and testing.
