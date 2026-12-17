---
title: "RFC 0205: Phase 17 — Trusted Host Audit HTTP Transport"
description: "RFC proposal: define a minimal HTTP transport for the trusted-host audit projection."
---

English | [简体中文](0205-phase17-trusted-host-audit-http-transport.md)

- Proposal Name: `phase17_trusted_host_audit_http_transport`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#205](https://github.com/dubbogo/nature/pull/205)
- Tracking Issue: [dubbogo/nature#202](https://github.com/dubbogo/nature/issues/202)

# Summary

Phase 17 proposes a minimal trusted-host HTTP transport for the Phase 16 read-only,
sanitized, paginated audit projection. The transport adds no domain authority; the host
remains responsible for authentication and authorization.

# Motivation

Phase 16 defines the projection, but trusted hosts still lack one consistent HTTP calling
boundary. If every host wraps the call independently, authorization placement, error
mapping, and sensitive-data handling can diverge. A minimal transport boundary fixes those
behaviors.

# Guide-level explanation

After the trusted host authenticates and authorizes a request, it requests an audit page
through one read-only GET endpoint. The request carries an explicit page size and optional
cursor. The response contains only Phase 16 sanitized records and the optional opaque
`next_page`.

Unauthorized requests are rejected uniformly and do not reveal whether an attempt exists.
Invalid page size, invalid cursor format, and unknown cursor values return explicit errors;
there is no first-page fallback.

# Reference-level explanation

The HTTP transport should live in `runtime/`, reuse the existing Axum dependency and Phase 15
authorization extractor, and compose the Phase 16 `RetentionAuditProjection`. It must not
access the SQLite repository directly. Keeping it in `runtime/` avoids an adapters-to-runtime
dependency.

Routes and DTOs perform protocol conversion and error mapping only. Error responses and logs
must not contain credentials, raw target paths, raw plans, host authorization details, full
failure evidence, prompts, model output, or session records.

Authentication and authorization remain host-owned. A host constructs
`TrustedHostAuthorization` only after both succeed.

# Drawbacks

HTTP adds query parsing, status-code mapping, and transport tests. The endpoint can also be
mistaken for a public audit API, but it is only for authenticated and authorized trusted hosts.

# Rationale and alternatives

- Use a CLI first: rejected because HTTP is the current host integration surface and keeps
  machine-to-machine behavior testable.
- Design an authentication protocol in this phase: rejected because the trusted-host boundary
  must remain protocol independent.
- Expose the repository directly: rejected because it bypasses Phase 16 projection validation
  and authorization.

# Prior art

This proposal reuses the Phase 15 trusted-host HTTP boundary and the Phase 16 read-only
projection contract.

# Unresolved questions

None for this boundary. TLS, production deployment, protocol-level authentication, rate
limiting, SDK generation, signed cursors, and observability integration require separate review.

# Future possibilities

Later phases may add signed cursor audit metadata, observability integration, or SDK generation
after separate trust reviews.

