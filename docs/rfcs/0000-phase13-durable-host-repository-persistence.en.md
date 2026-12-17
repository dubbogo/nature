---
title: "RFC 0000: Phase 13 — Durable Host Repository Persistence"
description: "RFC proposal: define the SQLite persistence boundary for host orchestration contracts."
---

English | [简体中文](0000-phase13-durable-host-repository-persistence.md)

- Proposal Name: `phase13_durable_host_repository_persistence`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#0000](https://github.com/dubbogo/nature/pull/0000)
- Tracking Issue: [dubbogo/nature#157](https://github.com/dubbogo/nature/issues/157)

# Summary

Phase 13 proposes a SQLite Adapter for the Phase 12 retention orchestration repository
contracts. It persists reservations and explicit outcomes durably while retaining host
ownership of authentication, authorization, target selection, irreversible deletion, and
failure evidence.

# Motivation

Phase 12 delivered the orchestration contracts but deliberately left durable persistence as
`NOT_RUN`. Without an adapter, hosts cannot recover reservation or outcome state after restart
and cannot preserve the exactly-once authority boundary required for irreversible deletion.

# Guide-level explanation

The host composes `RetentionOrchestrationHostService` with a SQLite-backed implementation of:

- `RetentionOrchestrationRepository`
- `RetentionOrchestrationOutcomeRepository`

Reservations are written before execution authority is returned. Repeated calls with the same
attempt id and binding return the persisted state. A different binding returns
`StorageError::RetentionBindingConflict`. Outcomes are recorded once; later submissions return
the first outcome. Status reads are read-only.

Runtime still does not authenticate, authorize, select targets, execute deletion, retry
`Unknown`, mutate Task state, or rewrite review facts.

# Reference-level explanation

The adapter should live in `adapters/storage/` and use the existing SQLite stack. It must use
`BEGIN IMMEDIATE` for reserve and submit write transactions. The schema should be normalized
around the existing `RetentionExecutionAttemptId`, sanitized plan, target selection digest,
state, and first outcome. It must not store full evidence, credentials, model output, or
unselected target paths.

Reserve semantics:

1. begin `BEGIN IMMEDIATE`;
2. look up the attempt id;
3. if absent, insert `Reserved` and return `Granted`;
4. if present with the same binding, return `Existing { state }`;
5. if present with a different binding, roll back and return `RetentionBindingConflict`.

Submit semantics:

1. begin `BEGIN IMMEDIATE`;
2. validate that the stored binding matches the submitted binding;
3. if no outcome exists, insert it and return `Recorded`;
4. if an outcome exists, return `AlreadyCompleted { outcome }`;
5. never overwrite the first outcome.

Read transactions never mutate rows. Migration and schema design remain implementation tasks,
but they must preserve Phase 12 error semantics and offline sqlx metadata.

# Drawbacks

This adds another storage schema and migration, increasing maintenance and migration surface.
It also delays protocol integration work until the domain state is recoverable.

# Rationale and alternatives

- Keep host persistence fully external: rejected because Runtime cannot then provide a stable,
  testable repository contract for recovery.
- Add an executor in the same phase: rejected because persistence must be recoverable before
  execution authority is expanded.
- Use a new database driver: rejected because the project already standardizes on SQLite and
  no new dependency is justified.

# Prior art

Phase 4 already established `BEGIN IMMEDIATE`, crash recovery, and audit transaction patterns.
Phase 8–12 established fail-closed review, retention, and orchestration boundaries.

# Unresolved questions

None for this RFC. Exact table names, columns, and migration SQL are implementation details to
be defined in the storage implementation issue and reviewed against the spec.

# Future possibilities

A later phase may expose these repositories through an HTTP or CLI boundary after persistence
and recovery behavior are accepted. Such exposure would require its own trust-boundary review.
