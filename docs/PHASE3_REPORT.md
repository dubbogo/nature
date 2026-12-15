# Phase 3 交付报告

## 状态

Phase 3 实现与测试交付完成。本报告不把 mock Engine / TaskRunner 表述为真实外部工具或
生产宿主验证。

- 验证 commit：`37cb4d96f8856ecb61defdacd5a9446446430967`
- 收口 PR：[#36](https://github.com/dubbogo/nature/pull/36)
- 合并 commit：`23781310bf45fe59366ad90d01aaa83083f05230`
- CI run：[49468715513](https://github.com/dubbogo/nature/actions/runs/49468715513)（fmt / clippy / test / architecture 全部 SUCCESS）
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- `ChatSessionPool`：复用既有 Chat Session；同一 Session 的第二个活动 Prompt 立即返回
  `SessionBusy`，不排队；不同 Session 可并发。
- `ChatLane`：执行层拒绝 Task-only 或有副作用的工具；允许派发 Task 到 Task Lane。
- `TaskLane`：Fast / Workspace / Heavy 三级队列，默认并发上限 4 / 2 / 1；FIFO +
  资源冲突跳过；后续非冲突任务不被阻塞；`CancellationToken` 支持。
- 调度清理：任务完成释放资源与并发名额；取消任务出队并返回 `Cancelled`；Scheduler
  不 abort 已运行任务，取消由 Runner 协作传播。

## 验收矩阵

| 项目 | 结果 | 证据 | 边界 |
| --- | --- | --- | --- |
| Chat 写操作执行层拒绝 | PASS | `phase3_lanes.rs` | Mock ToolExecutor |
| Chat 到 Task 派单 | PASS | `phase3_lanes.rs` | Mock TaskRunner |
| 同 Session 第二个 Prompt 立即 SessionBusy | PASS | `phase3_lanes.rs` | Mock Engine |
| SessionBusy 不排队 | PASS | `phase3_lanes.rs` | Mock Engine |
| 前一个 Prompt 结束后可继续 | PASS | `phase3_lanes.rs` | Mock Engine |
| 不同 Session 并发 | PASS | `phase3_lanes.rs` | Mock Engine |
| Chat / Task 取消 | PASS | `phase3_lanes.rs` | Mock Engine / Runner |
| 三类队列并发上限 | PASS | `phase3_lanes.rs`（可配置上限 1 验证同路径） | Mock Runner |
| 冲突任务跳过 | PASS | `phase3_lanes.rs` | Mock Runner |
| 防饥饿 | PASS | `phase3_lanes.rs` | Mock Runner |
| 四条静态验收命令 | PASS | CI 49468715513 | Linux CI |

## 验收命令

- `cargo fmt --all -- --check`：PASS（CI）
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：PASS（CI）
- `cargo test --locked --workspace`：PASS（CI）
- `cargo run --locked --quiet -p nature-archcheck`：PASS（CI）

本地 Windows 全量测试中既有 `llm_effort` 回环测试仍超时；Phase 3 聚焦测试、clippy 与
架构门禁本地通过。全量验收以 CI 为准。

## Phase 4 入口结论

Phase 3 的完整验收命令已在合并 Head 对应 CI 中通过，可以进入 Phase 4 规划与实现。Phase 4
仍不得提前实现 Phase 5+ 的 Context、Memory 或 Worktree 管理模块。
