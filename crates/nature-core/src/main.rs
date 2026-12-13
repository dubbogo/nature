// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! nature 可执行入口。
//!
//! 只负责加载配置并启动（规格 §3.2 第 7 条）：不承载业务逻辑、不做 Adapter 装配。
//! Phase 0 没有可运行的 Engine，所以启动后只输出骨架状态。

#![forbid(unsafe_code)]

use anyhow::Context;

use nature_core::VERSION;
use nature_core::bootstrap::Config;

fn main() -> anyhow::Result<()> {
    let config = Config::from_env().context("无法加载运行配置")?;

    tracing::info!(
        version = VERSION,
        data_dir = %config.data_dir().display(),
        database = %config.database_path().display(),
        "nature 启动（Phase 0：骨架与契约，无 Engine）"
    );

    println!(
        "nature {VERSION} — Phase 0 骨架；data_dir={}",
        config.data_dir().display()
    );

    Ok(())
}
