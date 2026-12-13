// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 运行配置（规格 §3.3）。
//!
//! 必须严格区分**程序目录**与**运行数据目录**：程序可以回滚、可以清理，
//! 用户长期数据不能跟着没。Phase 0 只解析数据目录，且只来自环境变量与默认值——
//! 配置文件解析要等 `serde` 的 TOML 支持按阶段引入，不在本阶段提前加依赖。

use std::path::{Path, PathBuf};

use thiserror::Error;

/// 显式指定数据目录的环境变量。
pub const ENV_DATA_DIR: &str = "NATURE_DATA_DIR";

/// 运行期配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    data_dir: PathBuf,
}

impl Config {
    /// 用给定数据目录构造配置。
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    /// 从环境变量加载配置。
    ///
    /// `NATURE_DATA_DIR` 非空时使用它，否则回退到 [`default_data_dir`]。
    pub fn from_env() -> Result<Self, ConfigError> {
        match std::env::var(ENV_DATA_DIR) {
            Ok(value) if !value.trim().is_empty() => Ok(Self::new(value)),
            _ => Ok(Self::new(default_data_dir()?)),
        }
    }

    /// 数据目录（Memory、Artifacts、Worktree、数据库都位于其下）。
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// SQLite 数据库路径：`${data_dir}/nature.db`。
    pub fn database_path(&self) -> PathBuf {
        self.data_dir.join("nature.db")
    }
}

/// 默认数据目录：`~/.nature/workspace`。
///
/// 注意仓库内的 `workspace/` 只是本地开发占位目录，**不是**生产默认值。
pub fn default_data_dir() -> Result<PathBuf, ConfigError> {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
        .ok_or(ConfigError::NoHome { env: "HOME" })?;

    Ok(PathBuf::from(home).join(".nature").join("workspace"))
}

/// 配置加载错误。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    /// 无法确定用户主目录。
    #[error("cannot determine home directory: neither {env} nor USERPROFILE is set")]
    NoHome {
        /// 缺失的首选环境变量名。
        env: &'static str,
    },
}
