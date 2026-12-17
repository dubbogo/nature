// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Phase 15 trusted-host HTTP transport placement contract.

use std::path::Path;

#[test]
fn phase15_transport_stays_in_runtime() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root");
    assert!(
        root.join("crates/nature-core/src/runtime/retention_orchestration_http.rs")
            .is_file()
    );
    assert!(
        !root
            .join("crates/nature-core/src/adapters/http/retention_orchestration_http.rs")
            .exists()
    );
}
