---
title: "RFC 0100: Phase 9 — Operation Review Trusted Host Boundary"
description: "RFC defines the Phase 9 trusted host integration: reviewer identity boundary, input validation, idempotent rejection semantics, and composition with Phase 8 atomic review."
---

English | [简体中文](0100-phase9-operation-review-host-boundary.md)

- Proposal Name: `phase9_operation_review_host_boundary`
- Start Date: 2026-12-16
- RFC PR: [dubbogo/nature#111](https://github.com/dubbogo/nature/pull/111)

# Summary

Phase 9 defines a trusted host boundary for the delivered Operation Review Repository: a host must
authenticate an operator, reduce an auditable identity into controlled domain fields, validate Port
input, and then invoke the atomic review transaction. Phase 9 defines the contract and acceptance
boundary only; this contract PR implements no product code and adds no HTTP API, CLI, or SDK.

# Motivation

Phase 8 delivered `OperationReviewRepository`, including review persistence, task closure, audit
events, and resource cleanup in one `BEGIN IMMEDIATE` transaction, but left "who may submit a
review" and "what makes input complete" to host integration. Relying only on an adapter's final
rejection would let identity sanitization, error quality, and failure attribution drift across
hosts. Phase 9 fixes these pre-Port rules so integrations reuse Phase 8 transaction, audit, and
cleanup semantics consistently.

# Guide-level explanation

Before invoking the Port, a trusted host must do three things:

1. Establish the operator with its own authentication mechanism and authorize that operator to
   review the target operation.
2. Reduce a stable user identifier, display name, and verifiable role into a controlled identity
   string; this mapping is not authentication itself.
3. Validate the field shape and non-empty constraints for `review_id`, `operation_id`, `task_id`,
   review outcome, evidence type, evidence reference, reviewer identity, and
   `reviewed_at_millis`.

The host must not pass raw credentials, tokens, session records, full prompts, model output,
external responses, or unsanitized system paths to the Port. `OperationReviewRequest` is the
minimum cross-boundary input; authentication context beyond that request remains in the host.

Success and rejection are observable outcomes, not implicit retry signals. `Ok(())` means the
transaction committed. Rejections split into two classes: a host-side validation failure never
enters the storage transaction, and a storage precondition failure is rolled back by the adapter.
The host may safely retry the same `review_id` after a failed transaction because the unique
review id, unique review index on `operation_id`, and conditional updates ensure the failed attempt
left no persisted result. Reusing the same `review_id` after success is rejected; submitting a new
`review_id` for an already-reviewed operation is also rejected without returning the first result.

# Reference-level explanation

## Trust boundary and reviewer identity sanitization

The trusted host owns authentication, authorization, and audit policy; this phase adds no identity
store, authentication protocol, or permission model to the runtime. The `reviewer` field is a
sanitized identity representation supplied by the fact owner (the host), not an authentication
credential or arbitrary free text that can be resolved back into a raw identity. The host must use
a deterministic mapping, such as an internal user id, stable role, or bounded display name, and
must not include uncontrolled organizational structure, notes, credentials, contact information,
or sensitive paths. Empty and whitespace-only values are invalid.

Phase 9 does not prescribe exact length limits; implementation fixes them with tests in the same
PR. The contract requires implementations to forbid silent truncation: either accept the value or
reject it through the existing storage error, while preserving observability and audit integrity.

## Pre-Port input validation

Host validation must cover:

- non-empty domain identifiers for `review_id`, `operation_id`, and `task_id`;
- a non-whitespace, controlled sanitized identity for `reviewer`;
- `reviewed_at_millis` from an injected clock, representable as epoch milliseconds;
- `outcome` of `ConfirmedSuccess`, `ConfirmedFailure`, or `ManuallyClosed`;
- `evidence_type` of `ReadOnlyExternalQuery`, `IdempotentResultQuery`, or `HumanVoucher`;
- a non-whitespace `evidence_ref` digest, controlled reference, or voucher digest that does not
  contain evidence bodies, credentials, model output, or sensitive paths.

Validation is fail-closed: missing required values, whitespace-only values, and invalid enums are
rejected with an explicit error before the Port is entered. This phase does not add a separate
validation type; hosts can use strongly typed domain values and their own input-mapping layer.

## Idempotency and rejection semantics

`review_id` is the host-generated idempotency key. The Port accepts only the first persisted result
for an unreviewed `Unknown` operation. The transaction rejects a request when the operation does
not exist or is not owned by `task_id`, the operation is not `Unknown`, its review status is not
`Unreviewed`, the task is not `NeedsHumanCheck`, the outcome does not match the target task state,
or a concurrent update does not affect exactly one row. Every storage rejection maps to the
existing `StorageError::OperationReviewRejected` or a storage transaction error.

Duplicate requests are rejected rather than returning the first result. This avoids adding query
semantics to the write Port and does not require the adapter to expose a review-record read API. A
failure or precondition rejection leaves the operation, task, audit, and resources unchanged.

## Composition with Phase 8

Phase 9 does not change the transaction order of
`OperationReviewRepository::submit`. A validated request continues to have the adapter load state,
append a review, conditionally update the operation, transition the task through the FSM, write
audit and optional outbox events, and release locks, tickets, and the approval in one transaction.
`ManuallyClosed` still leaves the operation status `Unknown` and forbids automatic replay. The
host owns only the pre-Port boundary and must not bypass the Port, FSM, or transaction guards to
perform state transitions or cleanup.

# Drawbacks

The contract itself provides no generic identity component or shared validation implementation, so
hosts must still implement authentication, authorization, and mapping correctly. This is a
deliberate tradeoff: introducing a new trust surface before a service-oriented identity model would
carry more risk than the current boundary.

# Rationale and alternatives

- Add an HTTP API: rejected. It expands the trust surface and prematurely fixes a host protocol;
  the existing service boundary is already an integration point.
- Add a CLI or SDK: rejected. The need is a contract boundary, not a new release artifact.
- Return the first review result from the Port: rejected. Write-side idempotency means producing
  no second persisted result, not querying history.
- Add an identity model to the runtime: rejected. Phase 8 explicitly avoids a new permission model;
  the host is the right owner of authentication and sanitization.

# Prior art

This design follows RFC 0093: an authenticated host can invoke the contract, but full review
evidence does not enter the ledger. It also follows the approval pattern of binding a decision to
validated evidence and recording state transition and cleanup in one transaction.

# Unresolved questions

None.

# Future possibilities

If a public review workflow is needed later, a new contract must reuse these boundary rules and the
Phase 8 Repository, enforce authentication, authorization, validation, and sanitization at the
service boundary, and must not perform state transitions in a handler.
