// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 运行配置测试（规格 §3.3、§18.2 第 13 条）。
//!
//! 测试只用 `tempfile::TempDir`，不读写用户默认数据目录。

use tempfile::TempDir;

use nature_core::bootstrap::{Config, default_data_dir};

#[test]
fn database_path_lives_under_data_dir() {
    let dir = TempDir::new().expect("创建临时目录");
    let config = Config::new(dir.path());

    assert_eq!(config.data_dir(), dir.path());
    assert_eq!(config.database_path(), dir.path().join("nature.db"));
    assert!(!config.database_path().exists(), "配置加载不应创建任何文件");
}

#[test]
fn explicit_data_dir_is_not_rewritten() {
    let dir = TempDir::new().expect("创建临时目录");
    let nested = dir.path().join("custom").join("workspace");

    let config = Config::new(&nested);
    assert_eq!(config.data_dir(), nested.as_path());
    assert_eq!(config.database_path(), nested.join("nature.db"));
}

#[test]
fn default_data_dir_ends_with_nature_workspace() {
    match default_data_dir() {
        Ok(path) => {
            assert!(
                path.ends_with(".nature/workspace"),
                "默认数据目录应为 ~/.nature/workspace，实际 {}",
                path.display()
            );
            assert!(path.is_absolute(), "默认数据目录应为绝对路径");
        }
        Err(_) => {
            // 无 HOME / USERPROFILE 的环境（极少见）下不构造默认值，属预期降级。
        }
    }
}
