// Copyright (c) 2026 nature Authors.
// SPDX-License-Identifier: Apache-2.0

//! 核心契约层。
//!
//! 这里是核心与基础设施之间**唯一**的边界：Ports 的签名只允许出现领域类型、
//! 基础类型与领域错误，不得出现驱动类型或事务句柄（规格 §4.6）。

pub mod errors;
pub mod events;
pub mod models;
pub mod permissions;
pub mod ports;
