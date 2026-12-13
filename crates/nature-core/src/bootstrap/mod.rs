// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! Bootstrap and composition layer.
//!
//! Phase 0 has configuration loading only; `composition_root.rs` is the single place allowed
//! to wire concrete adapters, and it gains content once Phase 1 brings the first Engine
//! adapter (spec §3.2 item 6).

pub mod config;

pub use config::{Config, ConfigError, ENV_DATA_DIR, default_data_dir, default_data_dir_from};
