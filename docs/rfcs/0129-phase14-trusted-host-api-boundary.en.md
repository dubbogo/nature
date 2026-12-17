---
title: "RFC 0129: Phase 14 — Trusted Host API Boundary"
description: "RFC proposal: define a trusted API boundary for durable host orchestration persistence."
---

English | [简体中文](0129-phase14-trusted-host-api-boundary.md)

- Proposal Name: `phase14_trusted_host_api_boundary`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#PLACEHOLDER](https://github.com/dubbogo/nature/pull/PLACEHOLDER)
- Tracking Issue: [dubbogo/nature#172](https://github.com/dubbogo/nature/issues/172)

# Summary

Phase 14 proposes a minimal trusted-host API boundary over the Phase 13 durable retention
orchestration repository. The API exposes authorization-checked status reads and explicit
outcome submission while leaving authentication, authorization, target selection, irreversible
deletion, and failure evidence with the trusted host.

# Motivation

Phase 13 makes reservation and outcome state recoverable, but there is still no explicit
boundary for a trusted host to call that persistence safely. Without a defined API, callers
may couple directly to the repository, skip authorization checks, or accidentally turn the
repository into a general execution interface.

# Guide-level explanation

The host authenticates and authorizes requests before the API reaches the orchestration
repository. Authorized status reads are read-only projections of persisted state. Authorized
outcome submissions preserve Phase 13 binding validation, first-outcome idempotency, and
permanent `Unknown` behavior.

Runtime does not select targets, delete data, retry `Unknown`, mutate Task state, rewrite
review facts, or expose an unauthenticated public API.

# Reference-level explanation

The API boundary should live in `runtime/` and depend only on domain contracts and repository
ports. Authentication and authorization must be represented by an already trusted request
context supplied by the host. The boundary must reject requests without that context before
calling any repository method.

The API must not store credentials, full failure evidence, model output, or unselected target
paths. Error responses must not reveal whether an attempt exists when authorization fails.

# Drawbacks

An extra boundary adds another request/response and authorization model. It also delays a
public HTTP or CLI surface until trust semantics are accepted.

# Rationale and alternatives

- Expose the repository directly: rejected because authorization becomes caller-specific and
  easy to omit.
- Add HTTP transport in this phase: rejected because transport and deployment trust review
  should not be mixed with the domain boundary.
- Add an executor: rejected because persistence and explicit outcome authority must remain
  separate from external side effects.

# Unresolved questions

None for the domain boundary. Transport, deployment, authentication protocol, and public CLI
integration remain future phases and require their own trust reviews.

# Future possibilities

A later phase may expose this boundary through Axum HTTP or a CLI after reviewing transport
authentication, authorization, auditing, and deployment.
