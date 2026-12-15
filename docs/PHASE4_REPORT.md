# Phase 4 交付报告

## 状态

Phase 4 已完成收口，可以进入 Phase 5。本报告只覆盖持久化与安全恢复验收，不宣称
Phase 5 的 Context、Memory、Session Rotation 或 Worktree 管理已经存在。

- 验证 commit：`b2928ded7d96406d2202703845a422befcf781c6`
- CI run：[49603632994](https://github.com/dubbogo/nature/actions/runs/49603632994)（SUCCESS）
- 收口 issue：[#50](https://github.com/dubbogo/nature/issues/50)
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- SQLite WAL 存储基座与编号迁移。
- Task Repository、Task Events、Attempt 生命周期与 Outbox。
- Operations Ledger、幂等键与启动对账。
- ResourceLockManager、ApprovalGate、30 秒一次性执行票据。
- Worktree 状态校验接口。
- 100 Task 锁竞争与崩溃注入测试。

## 验收矩阵

| 项目 | 结果 | 证据 |
| --- | --- | --- |
| Phase 4 存储基座与迁移幂等 | PASS | `adapters/storage/sqlite/tests` |
| 批量锁、续期、释放与 100 Task 压测 | PASS | `phase4_locks_approval.rs` |
| 审批释锁与一次性票据 | PASS | `phase4_locks_approval.rs` |
| Attempt 绑定与 Operations Ledger | PASS | `phase4_locks_approval.rs` |
| Outbox 与幂等投递 | PASS | `phase4_recovery_crash.rs` |
| 启动对账与崩溃注入 | PASS | `phase4_recovery_crash.rs` |
| SQLite 离线元数据 | PASS | `SQLX_OFFLINE=true` 专项测试 |
| 架构门禁 Phase 4 依赖范围 | PASS | `nature-archcheck` |
| 全量静态验收 | PASS | CI 49603632994 |

## 验收命令

- `cargo fmt --all -- --check`：PASS（本地与 CI）
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：PASS（本地与 CI）
- `cargo test --locked --workspace`：PASS（CI）；本地 Windows 的 `llm_effort` 回环测试存在既有环境超时
- `cargo run --locked --quiet -p nature-archcheck`：PASS（本地与 CI）
- `cargo run --locked --quiet -p nature-archcheck`（Phase 5 收口 PR）：PASS（本地与 CI）
- `SQLX_OFFLINE=true cargo test --locked -p nature-core --test phase4_recovery_crash -- --test-threads=1`：PASS（本地）

本地 `llm_effort` 超时不作为行为失败解释；全量验收以同一 commit 的 CI 为准。

## Phase 5 入口结论

Phase 4 的持久化、安全恢复与架构门禁已验收。可以开始 Phase 5，但仍不得提前实现
Phase 6 的 Axum HTTP 入口、Watchdog、Docker Sandbox 或任务管理 API。
