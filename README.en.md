# nature

English | [简体中文](README.md)

> A **native Rust Personal Agent Runtime**: it owns execution lifecycle, permissions, resources, approvals, state persistence and crash recovery, while agent capabilities come from pluggable Engines.

nature is not a model SDK, and not a wrapper around some coding agent. It treats "safety and recovery during agent execution" as a first-class problem: the state machine, resource locks, approval tickets, side-effect ledger and crash reconciliation must all be inspectable and testable, not promises that only exist in prose.

## Status

**Phases 0–18 are delivered; Phase 19 is next.** The repository contains the core contracts, dual
engines, MCP, dual lanes, SQLite recovery, Memory / Worktree, the Task HTTP API, Operation Review,
and trusted-host retention boundaries; Phase 18 wires the Outbox publisher, approval resume, ticket
binding, SSE/monitoring, and the trusted-host router into the main service. The Phase 0–17 reports
record the contract/library scope and validation boundary at each close-out; from Phase 18 on,
acceptance evidence is recorded in the closing comments of the corresponding issue. Phases 19–22
then add deterministic signal ingestion, quiet proactivity, controlled evolution, and an independent
process supervisor.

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
| Service lifecycle and release readiness | `docs/DEPLOYMENT.md`, `docs/PHASE7_REPORT.md` | Phase 7 delivered |
| Operation review and trusted-host retention boundaries | `crates/nature-core/src/runtime/`, `crates/nature-core/src/adapters/storage/` | Phases 8–17 delivered at contract/library scope |
| Production wiring closure | `bootstrap/composition_root.rs`, service lifecycle and end-to-end tests | Phase 18 delivered |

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
see the phase reports):

```
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo run --locked --quiet -p nature-archcheck
```

## Documentation

- [docs/PROJECT_SPEC.md](docs/PROJECT_SPEC.md): the specification. The authoritative definitions of the state machine, locking, approval, ledger and recovery live here.
- [docs/PHASE0_REPORT.md](docs/PHASE0_REPORT.md): Phase 0 delivery report — what shipped, the interfaces, the state machine, the verification results and what is not implemented yet.
- [docs/PHASE1_REPORT.md](docs/PHASE1_REPORT.md): Phase 1 delivery report — dual engines, cancellation propagation, the acceptance matrix, and real-engine/provider boundaries.
- [docs/PHASE2_REPORT.md](docs/PHASE2_REPORT.md): Phase 2 delivery report — MCP authorization, Scoped Token lifecycle, and verification boundaries.
- [docs/PHASE3_REPORT.md](docs/PHASE3_REPORT.md): Phase 3 delivery report — dual lanes, scheduling, and verification boundaries.
- [docs/PHASE4_REPORT.md](docs/PHASE4_REPORT.md): Phase 4 delivery report — persistence and safe recovery.
- [docs/PHASE5_REPORT.md](docs/PHASE5_REPORT.md): Phase 5 delivery report — Context, Memory, and Worktree.
- [docs/PHASE6_REPORT.md](docs/PHASE6_REPORT.md): Phase 6 delivery report — service mode and sandbox.
- [docs/PHASE7_REPORT.md](docs/PHASE7_REPORT.md): Phase 7 delivery report — deployment, observability, and release readiness.
- [docs/PHASE8_REPORT.md](docs/PHASE8_REPORT.md) through [docs/PHASE17_REPORT.md](docs/PHASE17_REPORT.md): historical close-out reports for Operation Review and trusted-host retention/audit boundaries.
- [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md): deployment, validation, and rollback steps.
- [AGENTS.md](AGENTS.md): repository collaboration rules, shared by AI hosts and human contributors.
- [docs/rfcs/](docs/rfcs/README.md): the process and template for substantial design proposals.

Project documentation is written in Chinese; this README and every RFC also ship an English version. See the language policy in [AGENTS.md](AGENTS.md).

## License and attribution

This project is released under the [Apache License 2.0](LICENSE).

Some repository-level files were adapted with reference to the OceanBase Mate project (Apache-2.0); see [NOTICE](NOTICE) for historical attribution.
