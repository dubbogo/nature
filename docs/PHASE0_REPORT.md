# Phase 0 交付报告

对应 [docs/PROJECT_SPEC.md](PROJECT_SPEC.md) §18.4。本报告只陈述**已实现并可复现**的事实；未实现的内容
列在最后一节，不用「后续会补」掩饰。

- 交付日期：2026-12-13（补记于 2026-12-14）
- 验证 commit：`fc0e90a`（main）
- 验证环境：Windows 11 + Git Bash，`rustc 1.95.0 (59807616e 2026-04-14)`

## 1. 交付物与文件

| §18.4 条目 | 落点 |
| --- | --- |
| Cargo Workspace | 根 `Cargo.toml`（`members = ["crates/nature-core", "tools/archcheck"]`，`exclude = ["reference"]`） |
| 产品 crate | `crates/nature-core`（lib `nature_core` + bin `nature`） |
| 架构门禁 | `tools/archcheck`（lib + bin `nature-archcheck`），语料在 `tools/archcheck/tests/fixtures/` |
| 工具链 | `rust-toolchain.toml`（根目录） |
| 规格 | `docs/PROJECT_SPEC.md`（位置未挪动） |
| 架构与实施文档 | `ARCHITECTURE.md`、`IMPLEMENTATION_PLAN.md` |
| 协作规则 | `AGENTS.md`（`CLAUDE.md` 只导入它） |
| 运行期目录占位 | `workspace/.gitkeep` + `.gitignore`（`/workspace/*` 只留占位文件） |
| 许可证与归属 | `LICENSE`（Apache-2.0）、`NOTICE`、`SECURITY.md`、`CONTRIBUTING.md`、`CODE_OF_CONDUCT.md` |
| 变更记录 | `CHANGELOG.md` |
| 外部快照规则 | `reference/README.md`、`docs/MIGRATION.md`、`docs/MATE_REUSE.md` |

新增 Rust 源文件（不含语料与快照）：

```
crates/nature-core/src/{lib.rs,main.rs}
crates/nature-core/src/contracts/{mod.rs,models.rs,events.rs,permissions.rs,ports.rs,errors.rs}
crates/nature-core/src/domain/{mod.rs,task_fsm.rs}
crates/nature-core/src/kernel/{mod.rs,effort_router.rs}
crates/nature-core/src/bootstrap/{mod.rs,config.rs}
crates/nature-core/tests/{task_fsm.rs,effort_router.rs,mock_engine_set_effort.rs,agent_event.rs,config.rs}
tools/archcheck/src/{lib.rs,main.rs}
tools/archcheck/tests/fixtures_corpus.rs
```

## 2. 落位确认

- 项目根目录就是本仓库根（`D:\test\github\nature`），没有 `nature/nature/` 之类的嵌套。
- 单个 workspace，`crates/` 下只有一个产品 crate，`tools/` 下只有工具 crate。
- `reference/` 被 `exclude`，不参与编译、格式化、lint 与架构检查。

## 3. 工具链

`rust-toolchain.toml` 固定 `1.95.0`（stable），组件 `rustfmt` + `clippy`；CI 用同一版本
（`.github/workflows/ci.yml` 的 `RUST_TOOLCHAIN: 1.95.0`）。所有验收命令都带 `--locked`，
`Cargo.lock` 入库。

## 4. 核心接口

| 接口 | 位置 | 说明 |
| --- | --- | --- |
| `Lane` / `EffortTier` / `TaskStatus` | `contracts/models.rs` | 领域枚举；`EffortTier` 的 `Ord` 就是强弱序，用于策略裁剪 |
| `TaskId` / `SessionId` / `OperationId` / `ApprovalId` | `contracts/models.rs` | `String` newtype，不引入 UUID 依赖 |
| `AgentEvent` / `DomainEvent` | `contracts/events.rs` | 内部标签（`type`）序列化，固定变体，不退化成语义不明的 JSON |
| `PermissionDecision` / `PermissionLevel` / `PermissionRequest` | `contracts/permissions.rs` | 判定只读归一化工具名 |
| `AgentSession` / `AgentEnginePort` / `PermissionHandler` | `contracts/ports.rs` | 与规格 §4.3 签名一致；不出现任何驱动/SDK 类型 |
| 7 个分层错误 | `contracts/errors.rs` | `AgentError`、`EngineError`、`PermissionError`、`TaskError`、`StorageError`、`LockError`、`ApprovalError` |
| `TaskStateMachine` | `domain/task_fsm.rs` | 唯一状态迁移入口 |
| `EffortRouter` / `EffortPolicy` | `kernel/effort_router.rs` | 纯函数路由，输出带原因 |
| `Config` | `bootstrap/config.rs` | 数据目录解析；不解析 TOML 配置文件（见 §9） |

## 5. Task 状态机

14 条合法边，与规格 §8.2 表逐条一致（`LEGAL_TRANSITIONS` 与 `is_allowed` 由测试逐项比对）：

| 当前 | 目标 | 条件 |
| --- | --- | --- |
| `Created` | `Queued` | 入队 |
| `Created` | `Cancelled` | 入队前取消 |
| `Queued` | `Running` | Scheduler 获取全部资源锁并完成启动校验 |
| `Queued` | `Cancelled` | 排队中被取消 |
| `Running` | `WaitingApproval` | 需要人工审批（此时释放资源锁） |
| `Running` | `Completed` | 执行成功 |
| `Running` | `Failed` | 执行失败 |
| `Running` | `Cancelled` | 取消流程完成 |
| `Running` | `NeedsHumanCheck` | 无法安全自动恢复 |
| `WaitingApproval` | `Queued` | 审批通过，等待 Scheduler 重新调度（锁等待超时同样回到 `Queued`） |
| `WaitingApproval` | `NeedsHumanCheck` | 工作区漂移或恢复条件不满足 |
| `WaitingApproval` | `Cancelled` | 审批期间取消 |
| `NeedsHumanCheck` | `Queued` | 人工决定恢复且重新校验通过 |
| `NeedsHumanCheck` | `Cancelled` | 人工决定取消 |

> 更正记录（2026-12-14）：本报告初版按当时的实现记录为 15 条边，多出的一条是
> `WaitingApproval -> Running`。它与规格 §8.1「审批通过后只能回到 `Queued`，不能直接转为
> `Running`」冲突，已从状态机移除并补回归测试
> `tests/task_fsm.rs::waiting_approval_cannot_jump_to_running`；上表为修正后的 14 条。

终态 `Completed` / `Failed` / `Cancelled` 没有出边；非法迁移返回 `TaskError::IllegalTransition`
且**不改变内部状态**；`Running -> Queued`、`WaitingApproval -> Running` 与自迁移 `X -> X` 均不合法（各有回归测试）。
`NeedsHumanCheck` 是挂起态而非终态，且没有直达 `Running` 的边。

## 6. EffortRouter

优先级：显式指令 → 轨道 + 复杂度 → 策略默认 → 策略上限裁剪；结果附带原因。

| 轨道 | Trivial | Routine | Complex |
| --- | --- | --- | --- |
| Chat | Low | Low | Medium |
| Task | Low | Medium | High |

Chat 不默认升到 `High`（交互优先首字延迟；重推理应派发到 Task Lane）。

## 7. `set_effort` 降级

- `AgentEnginePort::supports_dynamic_effort()` 默认 `false`，Adapter 确认能力后才覆盖为 `true`。
- 不支持时 `set_effort` 返回 `Ok(())` 并忽略请求，只记 `tracing::debug!`（Engine / Session / 档位）；
  **不中断会话**，后续 `prompt` 仍可用。
- `Ok(())` 只表示 Runtime 接受了请求，不代表模型真的按该档位推理。

测试：`tests/mock_engine_set_effort.rs`（4 个用例）——不支持时接受但不生效、不破坏会话、
支持时记录档位、`close` 后 `prompt` 被拒。

## 8. 依赖与边界

Phase 0 当时的产品 crate 依赖（`cargo tree -p nature-core --depth 1`，统计于验证 commit；Phase 1 已按规格 §16 追加
`agent-client-protocol`、`tokio-util`、`reqwest` 等，当前清单以 `Cargo.toml` 与 [CHANGELOG.md](../CHANGELOG.md) 为准）：

| 依赖 | 用途 |
| --- | --- |
| `serde` | 事件与模型序列化（内部标签） |
| `thiserror` | 分层领域错误 |
| `anyhow` | 只在 `main.rs` 边界补充上下文 |
| `async-trait` | Ports 的异步 trait 方法 |
| `tokio`（仅 `sync`） | `prompt` 的 `mpsc::Sender<AgentEvent>` |
| `tracing` | 启动与降级日志 |
| `serde_json`、`tempfile`、`tokio`（dev：`macros` + `rt`） | 仅测试 |

未引入：`uuid`（ID 用 `String` newtype 即可）、`sha2`（属 Phase 4）、`agent-client-protocol`、
`rmcp`、`sqlx`、`reqwest`、`axum`（各自阶段再引入）。工具 crate 用 `regex` 1.13.2 与 `toml` 1.2.3
（MIT OR Apache-2.0），只服务构建与门禁，不被 `crates/` 引用。

架构检查边界：分层依赖方向（§3.2 第 1～4、6、7 条）、`contracts/` 纯度（§4.6）、存储驱动位置
（第 5 条）、每 crate 的依赖允许清单（§15.2；本报告写作时尚未相位化，现由 `PHASE_SCOPES` 按根
`Cargo.toml` 的 `phase` 选择）、workspace `exclude`。第 8 条（权限强制点）与第 9 条（协作式取消 /
`CancellationToken` 传播）是运行期语义，静态路径检查证明不了：前者随 Phase 2 的权限拦截器验证，
后者自 Phase 1 引入 `tokio-util` 起随 Engine 与 Session 生命周期实现并测试。

## 9. 测试与验收结果

```
cargo fmt --all -- --check                                        # 通过
cargo clippy --locked --workspace --all-targets -- -D warnings     # 通过
cargo test --locked --workspace                                    # 81 passed, 0 failed
cargo run --locked --quiet -p nature-archcheck                     # 14 source files, 6 layer dependency edges
```

测试分布：`nature-core` 集成测试 37（`task_fsm` 8、`effort_router` 8、`mock_engine_set_effort` 4、
`agent_event` 8、`config` 9）；`nature-archcheck` 单测 41；语料 3（29 组用例，26 条负控）。
CI 四个 job（fmt / clippy / test / architecture）与上述命令一一对应。

> 以上数字对应验证 commit `fc0e90a`。2026-12-14 为修复 `WaitingApproval -> Running` 非法边补了
> 1 个 `task_fsm` 回归用例，该文件现为 9 个用例；其余测试未改动。

## 10. 尚未实现（按规格排除）

ACP Adapter、MCP Server、SQLite Repository、Scheduler、ResourceLockManager、ApprovalGate，
以及任何 Phase 1～6 的依赖与机制。`runtime/`、`adapters/` 目录尚不存在，只在文档中定义其位置。
配置文件解析（TOML）等到确实需要时再引入，Phase 0 只从环境变量与默认值解析数据目录。
