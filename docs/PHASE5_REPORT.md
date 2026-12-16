# Phase 5 交付报告

## 状态

Phase 5 已完成收口，可以进入 Phase 6。本报告只覆盖 Context、Memory 与 Worktree 验收，
不宣称 Phase 6 的 Axum HTTP/SSE、Watchdog、Docker Sandbox 或任务管理 API 已经存在。

- 验证基线 commit：`cbce31bed84a4fce59ad03437aca028399c97f44`
- 基线 CI run：[49655790343](https://github.com/dubbogo/nature/actions/runs/49655790343)（SUCCESS）
- PR CI：以合并前 exact Head 的最终 Checks 为准
- 收口 issue：[#60](https://github.com/dubbogo/nature/issues/60)
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- 4-slot Context Budget 与逐槽裁剪。
- Session Rotation 判定与 Artifact Offloading 摘要引用。
- Markdown Memory 契约与本地权威存储。
- Memory DLP、确认状态、Archive、Forget 与可重建派生索引。
- SQLite FTS5 持久化派生检索索引。
- Memory Git 审计提交。
- Task 隔离 Git Worktree、快照比对与未提交变更清理保护。

## 验收矩阵

| 项目 | 结果 | 证据 |
| --- | --- | --- |
| Markdown 为 Memory 权威存储 | PASS | `phase5_memory.rs` |
| 外部修改后可重新读取与重建索引 | PASS | `phase5_memory.rs` |
| SQLite FTS5 索引持久化 | PASS | `phase5_memory.rs` |
| 外部 Markdown 修改可通过 reindex 更新 FTS5 | PASS | `phase5_memory.rs` |
| Archive 与 Forget 从 FTS5 清理 | PASS | `phase5_memory.rs` |
| Memory Git 审计提交 | PASS | `phase5_memory.rs` |
| Agent 提案保持 Pending | PASS | `phase5_memory.rs` |
| DLP 拒绝敏感内容 | PASS | `phase5_memory.rs` |
| 4-slot 独立预算与溢出卸载 | PASS | `phase5_context.rs` |
| Session Rotation 基于预算与模型窗口 | PASS | `phase5_context.rs` |
| Worktree 任务隔离与漂移检测 | PASS | `phase5_worktree.rs` |
| 未提交变更拒绝清理 | PASS | `phase5_worktree.rs` |
| 架构门禁 Phase 5 依赖范围 | PASS | `nature-archcheck` |

## 验收命令

- `cargo fmt --all -- --check`：PASS（本地，合并前随 PR CI 复核）
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：PASS（本地，合并前随 PR CI 复核）
- `cargo test --locked --workspace`：PASS（合并前 exact-Head CI）
- `cargo run --locked --quiet -p nature-archcheck`：PASS（本地，合并前随 PR CI 复核）
- `cargo test --locked -p nature-core --test phase5_memory -- --test-threads=1`：PASS（本地，6 个测试）

## 已知验证边界

- Markdown 文件是权威存储；SQLite FTS5 是派生索引，损坏或漂移时可通过 `reindex` 重建。
- Worktree 测试使用本机 Git 与临时仓库，验证 L1 版本/工作区隔离，不验证 L3 Docker 沙箱。
- Context token 数由调用方提供，本阶段未接入真实模型 tokenizer。

## Phase 6 入口结论

Phase 5 的 Context、Memory 与 Worktree 能力已验收。可以开始 Phase 6，但仍不得在
未完成 Phase 6 计划与验收契约前提前引入 Axum HTTP/SSE、Watchdog、Docker Sandbox 或
任务管理 API。
