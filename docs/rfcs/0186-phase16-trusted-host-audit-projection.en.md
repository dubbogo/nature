---
title: "RFC 0186: Phase 16 — Trusted Host Audit Projection"
description: "RFC proposal: define a read-only, sanitized, paginated audit projection for trusted hosts."
---

English | [简体中文](0186-phase16-trusted-host-audit-projection.md)

- Proposal Name: `phase16_trusted_host_audit_projection`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#0186](https://github.com/dubbogo/nature/pull/0186)
- Tracking Issue: [dubbogo/nature#194](https://github.com/dubbogo/nature/issues/194)

# Summary

Phase 16 proposes a read-only, sanitized, paginated audit projection for authenticated and
authorized trusted hosts. It derives exclusively from Phase 13 durable reservation and first
outcome facts and introduces no write path.

# Motivation

Phase 15 exposes individual status and outcome operations, but hosts cannot yet review the
persisted retention orchestration record in a bounded, sanitized form. A projection is needed
so human review can inspect what already happened without exposing host-owned target paths,
credentials, or full failure evidence.

# Guide-level explanation

After the trusted host authenticates and authorizes a request, it receives an ordered page of
sanitized audit records. Each record identifies the attempt, binding digests, durable
reservation decision, first explicit outcome, timestamps, and schema version.

The projection is read-only. It does not create retries, re-authorizations, execution rights,
or state changes. A `next_page` cursor is optional; when present, it requests the next stable
page. Invalid cursors and invalid page sizes are rejected.

# Reference-level explanation

The projection contract should live with the existing trusted-host runtime domain contracts and
compose the Phase 13 repository read surface. It must not access the SQLite repository directly
from the HTTP layer.

The query must use a stable ordering key and an opaque, validated pagination cursor. The cursor
must not encode credentials, target paths, or evidence content. Page size must have an explicit
upper bound.

The projection may expose only:

- attempt id;
- sanitized plan digest and target-selection digest;
- durable reservation decision;
- first explicit outcome;
- persisted timestamps;
- schema version.

It must never expose raw targets, credentials, host authorization details, full failure
evidence, prompts, model output, or session records. Unauthorized requests must be rejected
uniformly and must not reveal whether an attempt exists.

# Drawbacks

Pagination adds cursor validation and stable-ordering requirements. A projection can also be
mistaken for a general audit system, even though it covers only retained orchestration facts.

# Rationale and alternatives

- Add a writeable audit API: rejected because this phase must preserve first-outcome and
  review-fact immutability.
- Persist a second audit table: rejected because it would duplicate Phase 13 facts and create
  consistency risks without a new requirement.
- Expose raw host evidence: rejected because the runtime is not the owner of that data and must
  not centralize sensitive material.

# Prior art

This follows the Phase 12–15 trusted-host boundary sequence and uses the same read-only
projection pattern as orchestration status.

# Unresolved questions

None for the charter. HTTP exposure, protocol-level authentication, authorization systems,
deployment, SDK generation, and observability integration require separate review and phases.

# Future possibilities

Later phases may expose the projection over HTTP, add signed cursor audit metadata, or integrate
it with observability systems after separate trust reviews.
