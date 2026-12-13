// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 启动装配层。
//!
//! Phase 0 只有配置加载；`composition_root.rs` 是唯一允许装配具体 Adapter 的地方，
//! 它要等 Phase 1 出现第一个 Engine 适配器后才有内容（规格 §3.2 第 6 条）。

pub mod config;

pub use config::{Config, ConfigError, ENV_DATA_DIR, default_data_dir};
