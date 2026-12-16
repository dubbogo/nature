# RFC 0127: Phase 12 — Host Integration Boundary

简体中文 | [English](0127-phase12-host-integration-boundary.en.md)

- Proposal Name: `phase12_host_integration_boundary`
- Start Date: 2026-12-17
- Target Phase: Phase 12
- Status: Draft

## Summary

Phase 12 defines how a trusted host integrates the Phase 9–11 Operation review, retention
planning, and execution outcome boundaries. It introduces an orchestration-only contract:
the host authenticates and authorizes the operator, selects the retention plan, creates a
durable attempt reservation, submits an explicit outcome, and observes domain state. The
Runtime does not gain a deletion executor, target selector, scheduler, credential store, or
default retention policy.

## Motivation

Phases 9–11 delivered isolated, fail-closed contracts:

- Phase 9 validates human review submissions and preserves authoritative review facts.
- Phase 10 validates retention policy inputs and emits a deterministic, sanitized plan.
- Phase 11 validates explicit execution outcomes and in-process atomic attempt authority.

There is still no contract that describes how a host combines these boundaries into a
stable workflow. Without that boundary, future host integrations risk mixing authorization,
target selection, irreversible deletion, and domain state mutation into Runtime code.

## Proposal

Define a trusted-host orchestration service that:

1. accepts only a trusted, already-authenticated request;
2. validates the retention plan and attempt binding before execution authority is requested;
3. delegates durable reservation and outcome storage to a host-owned repository Port;
4. exposes a read-only status projection for reservation and outcome state;
5. never initiates deletion, retries `Unknown`, mutates Task state, or rewrites review facts.

The contract uses existing domain types and adds no dependency.

## Non-goals

- No HTTP API, CLI, SDK, background scheduler, or cron semantics.
- No credential, identity, or authorization implementation.
- No target enumeration, deletion adapter, or external side effect.
- No storage schema or migration in Phase 12.
- No default retention policy.
- No automatic retry or success inference.

## Dependencies

Phase 12 adds no dependency. It composes existing Phase 9–11 contracts.

## Test matrix

1. Valid trusted request creates an `Executing` reservation through the repository before
   returning execution authority.
2. Repository rejection returns a domain error and does not grant authority.
3. Duplicate attempt id returns the persisted reservation decision and does not create a
   second repository record.
4. Binding conflict is rejected without repository mutation.
5. `Unknown` outcome never reacquires execution authority.
6. `Succeeded` and `Failed` outcomes are persisted exactly once.
7. Read-only status does not mutate reservation or review facts.
8. Host authentication/authorization, target selection, and irreversible deletion remain
   `NOT_RUN`.

## Alternatives considered

- Directly implementing a retention executor: rejected because it would move irreversible
  deletion and target selection into the Runtime.
- Adding persistence in Phase 11: rejected because Phase 11 intentionally isolated the
  outcome contract and in-process authority semantics.
- Defining only an HTTP API: rejected because the trust boundary and domain workflow must be
  stable before protocol exposure.

## Consequences

Future storage or protocol phases can implement Ports against a stable orchestration
contract while preserving the Phase 9–11 safety invariants.
