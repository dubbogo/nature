---
title: "RFC 0185: Phase 15 — Trusted Host HTTP Transport"
description: "RFC proposal: define a minimal HTTP transport for the trusted-host API."
---

English | [简体中文](0185-phase15-trusted-host-http-transport.md)

- Proposal Name: `phase15_trusted_host_http_transport`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#185](https://github.com/dubbogo/nature/pull/185)
- Tracking Issue: [dubbogo/nature#181](https://github.com/dubbogo/nature/issues/181)

# Summary

Phase 15 proposes an Axum HTTP transport for the Phase 14 trusted-host API. It exposes only
orchestration status reads and explicit outcome submission after the trusted host has
authenticated and authorized the request.

# Motivation

The domain API is accepted, but hosts still need a standard transport to call it. Without a
defined HTTP boundary, each host may invent request validation, authorization placement, and
error mapping, increasing the risk that authorization is bypassed or sensitive data is leaked.

# Guide-level explanation

The trusted host authenticates and authorizes before the HTTP boundary calls the Phase 14 API.
The authorization proof is `TrustedHostAuthorization`. Unauthorized requests receive one
uniform rejection response and do not reveal whether an attempt exists.

Only two operations are exposed:

- read orchestration status;
- submit an explicit outcome.

The transport preserves Phase 13/14 repository semantics and does not add retry, execution
authority, target selection, deletion, or side effects.

# Reference-level explanation

The transport should live in `runtime/` and use the existing Axum dependency. It composes the
Phase 14 runtime API and domain request/response contracts, not directly on the SQLite
repository. Keeping it out of `adapters/http/` prevents an adapters-to-runtime dependency.

Authentication and authorization are host-owned. A host supplies an extractor or middleware
that validates its own trust mechanism and constructs `TrustedHostAuthorization` only on
success. Malformed requests must be rejected before API access and must not partially write
persistence.

Responses and logs must not contain credentials, full failure evidence, model output, or
unselected target paths.

# Drawbacks

HTTP introduces transport-specific parsing, status-code mapping, and testing. It also risks
being mistaken for a public API even though it remains trusted-host-only.

# Rationale and alternatives

- Use a CLI first: rejected because HTTP is the requested host integration surface and keeps
  machine-to-machine behavior testable.
- Add authentication protocol design in this phase: rejected because the existing trusted-host
  boundary must remain independent of a specific protocol.
- Expose the repository directly: rejected because it bypasses Phase 14 authorization and
  domain validation.

# Unresolved questions

None for the transport boundary. TLS, production deployment, protocol-level authentication,
rate limiting, and public SDK generation remain future work.

# Future possibilities

Later phases may add deployment, observability, authentication protocol integration, and SDK
generation after separate trust reviews.
