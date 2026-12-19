// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 21 L1 Skill files and the Git audit repository (RFC 0268 section 2).
//!
//! Pure filesystem and Git logic with no database access. The orchestration against the
//! evolution ledger lives in `runtime::evolution_l1`.

pub mod audit_repo;
pub mod l1;
pub mod store;
