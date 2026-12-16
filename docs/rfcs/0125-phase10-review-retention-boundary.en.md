---
title: "RFC 0125: Phase 10 — Operation Review Retention and Erasure Boundary"
description: "RFC defines the Phase 10 trusted-host retention input, deterministic erasure plan, minimum audit retention, and failure semantics without adding storage schema, background work, or product implementation."
---

English | [简体中文](0125-phase10-review-retention-boundary.md)

- Proposal Name: `phase10_review_retention_boundary`
- Start Date: 2026-12-16
- RFC PR: [dubbogo/nature#125](https://github.com/dubbogo/nature/pull/125)

# Summary

Phase 10 defines a retention and erasure contract for reviewed Operations. A trusted host supplies
credential-free retention-policy input; the Runtime performs fail-closed validation before its Port
and produces a deterministic erasure plan. The host then authorizes, records, executes, and verifies
erasure. After referenced payloads are erased, the contract requires retention of the sanitized
reviewer, evidence type and digest reference, review outcome, and review time. This phase defines
only the contract and acceptance boundary: it implements no product code and adds no dependency,
storage migration, background cleanup, or default retention policy.

# Motivation

Phase 8 requires human review before an uncertain side effect can be closed. Phase 9 assigns
authentication, authorization, and identity sanitization to a trusted host while fixing pre-Port
validation and idempotent rejection semantics. Their audit records naturally retain a sanitized
identity and evidence reference and therefore have long-lived retention value. Erasing external
referenced payloads, however, is a new trust boundary. If the Runtime inferred a retention period,
scanned data, or performed background deletion itself, authorization and compliance responsibility
would separate from the host policy, and erasure failure could be mistaken for a signal to change
review facts.

Phase 10 fixes ownership in the host while fixing the Runtime-enforced portion as a pure contract:
policy input shape, time-safety validation, plan determinism, minimum audit retention, and failure
semantics. A host can choose targets and execution timing under its own compliance policy. The
Runtime does not automatically delete ledger data, replay `Unknown` Operations, or rewrite human
review outcomes because erasure fails.

# Guide-level explanation

The host first authenticates and authorizes the operator, then constructs retention-policy input.
That input carries only a retention period, the selection of a retention-window origin, and an
erasure action. Credentials, authorization context, evidence bodies, full prompts, model output, and
unsanitized paths remain inside the host. A validation failure must not enter a storage transaction
or create a plan, audit event, or side effect.

A valid input maps deterministically to an erasure plan. The plan describes categories of referenced
payloads and a retention window; it does not bypass a transaction to delete authoritative review
records. The host applies the plan to its controlled storage and records authorization, targets,
results, and failure evidence before and after execution. After successful erasure, the ledger can
still answer who made a decision, when, and using which evidence category. It does not require
retention of evidence bodies or reverse-mapable identities.

Erasure failure means a referenced payload remains or its state is uncertain. The host must retain
failure evidence and escalate to a human. The Runtime must not infer success or failure, retry an
uncertain side effect, or replay any `Unknown` Operation. The erasure boundary does not change a
review outcome, review status, or Task status.

# Reference-level explanation

## Trust boundary

The trusted host continues to own authentication, authorization, policy versioning, target
selection, execution, result verification, and failure escalation. The Runtime owns pre-Port
validation and contract invariants. Contract input is the minimum cross-boundary payload describing
retention rules for reviewed Operations only; it must not carry credentials, tokens, session records,
full prompts, model output, evidence bodies, unsanitized paths, or unsanitized reviewer identities.

This phase adds no identity store, permission model, HTTP API, CLI, SDK, background task, scheduler,
storage schema, migration, or deployment capability. It also defines no default retention period.
When a host supplies no policy, Phase 8/9 records remain unchanged; implicit erasure is forbidden.

## Time and plan validation

The retention period is a positive, representable duration in milliseconds, not an absolute timestamp.
The retention-window origin must be a representable epoch-millisecond timestamp and may come only from
an injected clock or an immutable persisted review time. Process-local formats, unvalidated strings,
and nondeterministic derivation are forbidden. The endpoint must be a representable epoch-millisecond
timestamp and must be calculated with checked addition and no implicit truncation. A zero-length or
negative window is invalid.

The action must be explicit. Implementations may constrain it to controlled erasure categories, but a
missing action must not mean “do nothing,” and a validation failure must not produce an empty plan.
The same policy input and origin must produce the same plan. The plan contains only sanitized
categories, windows, and target shapes—not authorization context or sensitive payloads.

## Minimum retention and erasure semantics

Erasure applies only to host-held referenced payloads of reviewed Operations. The authoritative
audit record must retain:

- the sanitized reviewer identity;
- the sanitized evidence type;
- the evidence digest or reference identifier;
- the review outcome; and
- the review time.

This set is sufficient to audit the actor, time, and evidence category of a decision. It does not
require retention of an evidence body or a reverse-mapable identity. Erasure must not rewrite those
fields in `operation_reviews`, erase an unreviewed `Unreviewed` record, treat an `Unknown` Operation
as replayable, or perform a Task state transition.

Erasure failure is a fact for the host to handle, not an automatic Runtime retry signal. Reviewed
facts remain unchanged after failure; the host must retain auditable failure evidence and escalate to
a human. The contract forbids interpreting failure as success, rewriting a review outcome, or
automatically replaying external side effects.

# Drawbacks

The contract provides no general compliance engine, storage-layer deletion, or background execution.
The host must correctly implement authorization, target selection, execution, and failure escalation.
This is deliberate: automatic deletion in the ledger would increase irreversible data risk and move
host compliance responsibility into the Runtime.

# Rationale and alternatives

- Runtime background scanning and deletion: rejected. It introduces scheduling, authorization,
  transaction scope, partial-failure, and crash-recovery questions and expands irreversible side
  effects before the spec defines a default retention policy.
- New storage migration or deletion API: rejected. The current need is a boundary contract; fix
  minimum retention and failure semantics first before considering any concrete persistence
  execution mechanism.
- Permitting erasure of sanitized audit fields: rejected. Review value depends on a traceable actor
  and outcome; removing those fields would break the Phase 8/9 fail-closed audit goal.
- Returning an empty plan after validation failure: rejected. A no-op would conceal configuration
  errors and could make a caller believe erasure was scheduled or performed.

# Prior art

This design follows RFC 0093's ledger principle: uncertain external results are not replayed
automatically, and human outcomes and state transitions remain auditable. It also follows RFC 0100's
trusted-host boundary: the host owns authentication, authorization, and sanitization, while the
Runtime enforces typed domain values, pre-Port validation, and transaction guards. The erasure plan
keeps pure-function semantics, consistent with the repository's explicit and auditable cleanup model.

# Unresolved questions

None.

# Future possibilities

If the Runtime later assists in executing retention policy, a new RFC must first define the default
policy, authorization model, target indexing, batching boundary, crash reconciliation, partial-failure
semantics, and irreversible-deletion guards. Background cleanup must not be enabled implicitly under
this contract.
