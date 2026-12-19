# nature

English | [简体中文](README.md)

> A **native Rust Personal Agent Runtime**: it owns execution lifecycle, permissions, resources, approvals, state persistence and crash recovery, while agent capabilities come from pluggable Engines.

nature is not a model SDK, and not a wrapper around some coding agent. It treats "safety and recovery during agent execution" as a first-class problem: the state machine, resource locks, approval tickets, side-effect ledger and crash reconciliation must all be inspectable and testable, not promises that only exist in prose.

## Status

**Phases 0–19 are delivered; Phase 20 is implemented and accepted.** The repository
contains the core contracts, dual engines, MCP, dual lanes, SQLite recovery, Memory / Worktree, the
Task HTTP API, Operation Review, and trusted-host retention boundaries; Phase 18 wires the Outbox
publisher, approval resume, ticket binding, SSE/monitoring, and the trusted-host router into the main
service. The contract/library scope and validation boundary of Phases 0–17 are recorded in the closing
comments of the
corresponding issues; the repository no longer keeps phase report files. Phase 19 delivers the
SignalWatcher, SQLite cursor, Feed Adapter, Unix/Windows directory Adapters, and service wiring.
See the closing comment on [#239](https://github.com/dubbogo/nature/issues/239) for Linux, Windows and macOS acceptance scope and results.
Phase 20 delivers the Quiet Gate, notice ledger/dispatcher, Inbox API and notice DLP; see the closing
comment on [#249](https://github.com/dubbogo/nature/issues/249) for acceptance. Phase 21 (controlled
L1/L2/L3 capability evolution) is in progress under [#221](https://github.com/dubbgo/nature/issues/221);
Phase 22 has not started.

| Item | Location | Status |
| --- | --- | --- |
| Project specification (single source of requirements) | [docs/PROJECT_SPEC.md](docs/PROJECT_SPEC.md) | Final |
| Architecture and mandatory rules | [ARCHITECTURE.md](ARCHITECTURE.md) | Final |
| Phase breakdown | [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) | Final |
| Collaboration and execution rules | [AGENTS.md](AGENTS.md) | Final |
| Contracts and domain logic | `crates/nature-core/src/` | Delivered in Phase 0 |
| Engine registry and router | `crates/nature-core/src/adapters/engines/` | Delivered in Phase 1 |
| Architecture checker | `tools/archcheck` (binary `nature-archcheck`) | Delivered in Phase 0 |
| ACP engine (Claude Code / Codex CLI) | `crates/nature-core/src/adapters/engines/acp/` | Delivered in Phase 1 |
| Model-provider engine | `crates/nature-core/src/adapters/engines/llm/` | Delivered in Phase 1 (needs a configured provider) |
| MCP Server and Scoped Tokens | `crates/nature-core/src/adapters/mcp/`, `crates/nature-core/src/kernel/` | Delivered in Phase 2 |
| Dual lanes and scheduling | `crates/nature-core/src/runtime/` | Delivered in Phase 3 |
| Persistence / safe recovery | `crates/nature-core/src/adapters/storage/` | Delivered in Phase 4 |
| Context / Memory / Worktree | `crates/nature-core/src/` | Delivered in Phase 5 |
| HTTP / SSE / Watchdog / Sandbox | `crates/nature-core/src/` | Delivered in Phase 6 |
| Service lifecycle and release readiness | `docs/DEPLOYMENT.md` | Phase 7 delivered |
| Operation review and trusted-host retention boundaries | `crates/nature-core/src/runtime/`, `crates/nature-core/src/adapters/storage/` | Phases 8–17 delivered at contract/library scope |
| Production wiring closure | `bootstrap/composition_root.rs`, service lifecycle and end-to-end tests | Phase 18 delivered |
| Zero-token external signal ingestion | `crates/nature-core/src/runtime/signal_watcher.rs`, `crates/nature-core/src/adapters/signals/` | Phase 19 Unix/Windows scope delivered; see #239 for platform evidence |
| Quiet gating, notice ledger and Inbox | `crates/nature-core/src/runtime/`, `crates/nature-core/src/adapters/` | Phase 20 delivered; no external notice channel by default, see #249 for acceptance |

## Design highlights

- **Two engines**: an ACP Engine (external agent process, official `agent-client-protocol` SDK) and a ModelProviderEngine (calls the model directly). Both expose the same set of Ports to the layers above.
- **Two lanes**: the Chat Lane carries interactive short sessions, the Task Lane carries long-running work. Their locking, approval and recovery semantics differ and must not be mixed.
- **Deterministic resource locks**: resource keys are sorted and acquired as a batch inside a single `BEGIN IMMEDIATE` transaction; a conflict rolls the whole batch back and leaves no partial locks.
- **Human approval with safe recovery**: entering `WaitingApproval` releases locks; on grant the Task re-acquires them, verifies the Worktree `HEAD`, and atomically consumes a 30-second one-shot ticket; `HEAD` drift moves the Task to `NeedsHumanCheck`.
- **Side-effect ledger**: `Executing` is committed before the external call; on restart any `Executing` row becomes `Unknown` and is **never replayed automatically**.
- **Events and outbox**: Task status, `task_events` and `outbox` commit in one transaction, with at-least-once delivery and consumer-side idempotency by `event_id`.
- **Protocol contract**: Task API requests and responses share one strongly typed protocol module, with versioned JSON Schema at `/api/schema/tasks`.

## Architecture

```
bootstrap/      config loading, composition root (the only wiring point)
  ├─ adapters/  engines(acp, llm) · mcp · storage · sandbox · channels
  ├─ runtime/   chat_lane · task_lane · resource_lock · approval_gate · recovery
  ├─ kernel/    effort_router · tool_registry · event_bus
  ├─ domain/    task_fsm · policy
  └─ contracts/ ports · models · events · permissions · errors
```

Dependencies point inward only: `contracts/` depends on no infrastructure crate, `kernel/` and `domain/` do not depend on `runtime/` or `adapters/`, and SQLite appears only in `adapters/storage/`. This rule is enforced by `tools/archcheck` (delivered in Phase 0, `cargo run --locked --quiet -p nature-archcheck`).

## Roadmap

| Phase | Content |
| --- | --- |
| Phase 0 | Skeleton, contracts, Task FSM, EffortRouter, architecture checker |
| Phase 1 | Dual engines (ACP + ModelProvider) and unified cancellation |
| Phase 2 | MCP and scoped-token permissions |
| Phase 3 | Dual lanes and scheduling |
| Phase 4 | Persistence and safe recovery (**the first MVP ends here**) |
| Phase 5 | Context, Memory, Worktree |
| Phase 6 | Service mode and sandbox |
| Phase 7 | Deployment, observability, and end-to-end release |
| Phase 8 | Operation Ledger human review and fail-closed closure |
| Phases 9–17 | Trusted-host review, retention/outcome boundaries, persistence, HTTP, and audit projection |
| Phase 18 | Production wiring and safety closure |
| Phase 19 | Zero-token external signal ingestion |
| Phase 20 | Quiet proactivity and crash-safe notice delivery |
| Phase 21 | Controlled L1/L2/L3 capability evolution |
| Phase 22 | Independent process supervision and one bounded rollback |

Phases must be implemented in order: the next phase starts only after the previous one passes acceptance (see spec §16).

## Acceptance commands

Run from the repository root (CI and the local WSL environment passed them at Phase 1 close-out;
see the closing comments of the corresponding issues):

```
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo run --locked --quiet -p nature-archcheck
```

## Documentation

- [docs/PROJECT_SPEC.md](docs/PROJECT_SPEC.md): the specification. The authoritative definitions of the state machine, locking, approval, ledger and recovery live here.
- [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md): deployment, validation, and rollback steps.
- [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md): per-phase scope and current status; phase acceptance evidence is recorded in the closing comments of the corresponding GitHub issues.
- [AGENTS.md](AGENTS.md): repository collaboration rules, shared by AI hosts and human contributors.
- [docs/rfcs/](docs/rfcs/README.md): the process and template for substantial design proposals.

Project documentation is written in Chinese; this README and every RFC also ship an English version. See the language policy in [AGENTS.md](AGENTS.md).

## License and attribution

This project is released under the [Apache License 2.0](LICENSE).

Some repository-level files were adapted with reference to the OceanBase Mate project (Apache-2.0); see [NOTICE](NOTICE) for historical attribution.
