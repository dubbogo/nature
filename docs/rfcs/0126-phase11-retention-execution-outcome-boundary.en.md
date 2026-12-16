---
title: "RFC 0126: Phase 11 — Retention Execution Outcome Boundary"
description: "This RFC defines the Phase 11 trusted-host erasure execution, stable attempt binding, sanitized outcome record, and fail-closed unknown semantics without adding an executor, storage schema, or product implementation."
---

English | [简体中文](0126-phase11-retention-execution-outcome-boundary.md)

- Proposal Name: `phase11_retention_execution_outcome_boundary`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#133](https://github.com/dubbogo/nature/pull/133)

# Summary

Phase 11 defines the execution-outcome contract for the Phase 10 erasure plan. A trusted host
authenticates and authorizes the operator, independently selects concrete targets, performs
irreversible deletion, and verifies the result. Runtime accepts only a credential-free sanitized
plan, a stable attempt id, a sanitized target-selection digest, injected-clock time, and an
explicit outcome. The contract enforces `Succeeded`, `Failed`, and `Unknown`: uncertain or partial
results remain `Unknown`, one attempt cannot trigger a second external deletion, and outcomes
never rewrite the authoritative review facts from Phase 8/9.

# Motivation

Phase 10 delivers a validated policy and a deterministic sanitized plan, but intentionally leaves
target selection, execution, result verification, and failure escalation to the trusted host. Its
closeout report therefore marks erasure execution, failure injection, result verification, and
external deletion as `NOT_RUN`. Without an execution-outcome contract, a host could treat a timeout
as failure and retry an irreversible deletion, count a partial success as complete, or overwrite
the minimum review record with an execution outcome.

This proposal does not turn Runtime into an executor or compliance engine. It fixes only the
minimum cross-boundary execution facts and fail-closed classification rules. A host can retain its
own target storage, authorization model, and failure evidence while preserving the project's
existing invariant that uncertain side effects must not be replayed.

# Guide-level explanation

The host first completes authentication, authorization, and policy checks, then selects concrete
payload references from its controlled storage. It generates a stable attempt id for one execution,
computes a sanitized digest that describes only the target set, and records the Phase 10 sanitized
plan to which that attempt is bound. The host then performs deletion and verifies the result.

The outcome is `Succeeded` only when the host confirms that every selected target was erased. It is
`Failed` when the host confirms that execution did not start or definitely failed. Crash,
cancellation, timeout, partial failure, or an unverifiable final state must remain `Unknown`.
`Unknown` is not a retry signal; the host must retain failure evidence and escalate to a human.
Runtime does not initiate deletion, scan targets, or choose a default retention policy on behalf of
the host.

# Reference-level explanation

## Trust boundary

The host owns authentication, authorization, policy versioning, target selection, target indexes,
credentials, execution, irreversible deletion, result verification, failure evidence, and human
escalation. The Runtime domain owns only the Phase 10 plan input, pre-Port outcome validation, and
the classification invariants for execution outcomes.

An execution-contract payload contains only:

- a stable host-generated attempt id;
- the already-validated sanitized plan and its deterministic representation;
- a sanitized target-selection digest describing only the shape or commitment of the target set;
- injected-clock time representable as epoch milliseconds;
- an explicit `Succeeded`, `Failed`, or `Unknown` outcome;
- optional non-negative aggregate counts such as planned targets, processed targets, or
  unconfirmed targets.

The payload must not contain concrete target paths or ids, credentials, tokens, session records,
full prompts, model output, evidence bodies, unsanitized paths, or unsanitized reviewer identity.
Phase 11 adds no storage schema, migration, Runtime executor, scheduler, background task, HTTP API,
CLI, SDK, permission model, external side effect, or deployment capability.

## Attempt binding and idempotency

An attempt id must be non-empty, non-blank, and length-bounded; the host must make it unique within
its execution records. The same attempt id can bind to only one deterministic sanitized-plan
representation and one sanitized target-selection digest. A conflicting binding must be rejected
with a typed error, must not replay the first result, and must not trigger a new external deletion.

Before any irreversible deletion, the host must atomically create an attempt reservation. Concurrent
first submissions for the same attempt id must have exactly one winner; losers may only read the
existing state or request human inspection, never execute deletion. The reservation must be persisted
before deletion. If a crash makes it impossible to prove that deletion did not occur, the result must
remain `Unknown` and execution authority must not be reacquired.

Re-submitting the same attempt can only return the outcome already recorded by the host or request
human inspection; the contract forbids interpreting it as another execution. If the host needs to
change the target set or erasure plan, it must create a new attempt and repeat authentication,
authorization, and record creation.

The sanitized target-selection digest is a sanitized commitment to a target set, not a target
index. It must be deterministically derived from the host-selected target set. Runtime neither
parses it nor uses it to locate data. The host must be able to map the digest back to controlled
target descriptions in its own execution records for verification, audit, and failure escalation.

## Outcome validation and minimum facts

The outcome must be validated before it reaches the result boundary. Empty or blank attempt ids or
digests, excess length, non-injected-clock time, unrepresentable epoch milliseconds, negative
counts, and a missing outcome must be rejected with typed errors. A missing outcome must not default
to success or create an empty success record.

An execution outcome must not rewrite the sanitized reviewer identity, evidence type, evidence
summary or reference, review conclusion, or review time in `operation_reviews`. It also must not
rewrite Operation Review, Task FSM, lock, ticket, or approval state. `Succeeded` and `Failed`
represent facts actually verified by the host; the host must retain failure evidence for `Failed`.
`Unknown` must remain uncertain, and neither Runtime nor automated host logic may infer an outcome,
retry automatically, or replay an `Unknown` Operation.

The minimum review facts continue to follow Phase 10: sanitized reviewer identity, sanitized
evidence type, evidence summary or reference identifier, review conclusion, and review time must be
retained. An execution record may add execution-dimension information, but it cannot overwrite or
delete those authoritative facts.

# Drawbacks

Leaving deletion and result verification to the host does not solve incorrect host implementations,
missed targets, or inconsistent host storage. It also provides no centralized cross-host audit; the
host must persist its own attempt records, target mappings, and failure evidence. That cost buys a
clear ownership boundary and avoids giving Runtime irreversible deletion capability, a target index,
or default retention policy.

# Rationale and alternatives

- Having Runtime scan the ledger and execute deletion was rejected because it would move
  authorization, compliance-driven target selection, irreversible side effects, and failure
  recovery into Runtime and require a new target index, scheduler, and storage schema beyond the
  approved boundary.
- A two-state `Success` / `Failure` model was rejected because timeout, crash, and partial failure
  cannot safely fit either state and can induce retries of irreversible deletions.
- Reusing the generic external-side-effect Operation state machine was rejected because erasure
  concerns host-held referenced payloads for already-reviewed Operations and must not rewrite the
  original review facts or turn erasure failure into automatic replay of the original side effect.

An explicit `Unknown` state and host-owned target selection are the smallest contract that closes
the sequenced Phase 10 follow-up while preserving the fail-closed principles of Phases 8 through 10.

# Prior art

RFC 0093 defines human review and fail-closed closure for the Operations Ledger; RFC 0100 fixes
authentication, authorization, and identity sanitization in the trusted host; RFC 0125 defines the
validated retention policy, deterministic erasure plan, and minimum audit retention. This proposal
closes only the execution and result-verification boundary left explicit by those contracts.

# Unresolved questions

None.

# Future possibilities

If Runtime later provides batch coordination, default retention policy, cross-host audit export, or
distributed execution reconciliation, a new RFC must first define the target model, authorization
model, batching boundary, crash recovery, and irreversible-deletion guardrails. Those capabilities
cannot be added implicitly under this contract.
