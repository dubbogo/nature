# nature

简体中文 | [English](README.en.md)

> Rust 原生的 **Personal Agent Runtime**：管执行生命周期、权限、资源、审批、状态持久化与崩溃恢复，Agent 能力由可插拔 Engine 提供。

nature 不是模型 SDK，也不是某个 Coding Agent 的包装器。它把「Agent 执行过程中的安全与恢复」当成第一等问题：状态机、资源锁、审批票据、副作用账本、崩溃对账都必须能被检查和测试，而不是只写在文档里的承诺。

## 当前状态

**Phase 0～18 已完成，Phase 19 待实施**。仓库已有核心契约、双引擎、MCP、双 Lane、
SQLite 安全恢复、Memory / Worktree、Task HTTP API、Operation Review 与可信宿主保留边界；
Phase 18 已把 Outbox、审批恢复、票据绑定、SSE/监控和 trusted-host Router 接入主服务。
Phase 0～17 的阶段报告记录的是各阶段当时的 contract/library 交付与验证边界；自 Phase 18 起，
验收证据记录在对应 Issue 的关闭评论。Phase 19～22 再按顺序实现确定性信号感知、安静主动性、
受控能力进化与独立进程监督。

| 内容 | 位置 | 状态 |
| --- | --- | --- |
| 项目规格（唯一需求事实源） | [docs/PROJECT_SPEC.md](docs/PROJECT_SPEC.md) | 已定稿 |
| 架构与强制规则 | [ARCHITECTURE.md](ARCHITECTURE.md) | 已定稿 |
| 阶段拆解 | [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) | 已定稿 |
| 协作与执行规则 | [AGENTS.md](AGENTS.md) | 已定稿 |
| 契约层与领域逻辑 | `crates/nature-core/src/` | Phase 0 已交付 |
| Engine 注册表与路由器 | `crates/nature-core/src/adapters/engines/` | Phase 1 已交付 |
| 架构检查 | `tools/archcheck`（二进制 `nature-archcheck`） | Phase 0 已交付 |
| ACP Engine（Claude Code / Codex CLI） | `crates/nature-core/src/adapters/engines/acp/` | Phase 1 已交付 |
| ModelProviderEngine | `crates/nature-core/src/adapters/engines/llm/` | Phase 1 已交付（需配置供应商） |
| MCP Server 与 Scoped Token | `crates/nature-core/src/adapters/mcp/`、`crates/nature-core/src/kernel/` | Phase 2 已交付 |
| 双 Lane 与调度 | `crates/nature-core/src/runtime/` | Phase 3 已交付 |
| 持久化 / 安全恢复 | `crates/nature-core/src/adapters/storage/` | Phase 4 已交付 |
| Context / Memory / Worktree | `crates/nature-core/src/` | Phase 5 已交付 |
| HTTP / SSE / Watchdog / Sandbox | `crates/nature-core/src/` | Phase 6 已交付 |
| 服务生命周期与发布准备 | `docs/DEPLOYMENT.md`、`docs/PHASE7_REPORT.md` | Phase 7 已交付 |
| Operation Review 与可信宿主保留边界 | `crates/nature-core/src/runtime/`、`crates/nature-core/src/adapters/storage/` | Phase 8～17 已交付 contract/library 范围 |
| 生产装配收口 | `bootstrap/composition_root.rs`、服务生命周期与端到端测试 | Phase 18 已交付 |

## 设计要点

- **双引擎**：ACP Engine（外部 Agent 进程，官方 `agent-client-protocol` SDK）与 ModelProviderEngine（直接调用模型）。两者对上层暴露同一组 Ports。
- **双轨道**：Chat Lane 承载交互式短会话，Task Lane 承载长任务；两者的锁、审批、恢复语义不同，不能混用。
- **确定性资源锁**：资源键排序后批量获取，单事务内 `BEGIN IMMEDIATE` 完成；冲突整体回滚，不留部分锁。
- **人工审批与安全恢复**：进入 `WaitingApproval` 释放锁；批准后重新抢锁、校验 Worktree `HEAD`、原子消费 30 秒一次性票据；`HEAD` 漂移转 `NeedsHumanCheck`。
- **副作用账本**：外部调用前先提交 `Executing`；重启发现 `Executing` 一律置 `Unknown` 并**禁止自动重放**。
- **事件与 Outbox**：Task 状态、`task_events`、`outbox` 同事务提交，至少一次投递 + 消费侧按 `event_id` 幂等。
- **协议契约**：Task API 请求/响应集中在单一强类型协议模块，并通过 `/api/schema/tasks` 提供版本化 JSON Schema。

## 架构

```
bootstrap/      配置加载、composition root（唯一装配点）
  ├─ adapters/  engines(acp, llm) · mcp · storage · sandbox · channels
  ├─ runtime/   chat_lane · task_lane · resource_lock · approval_gate · recovery
  ├─ kernel/    effort_router · tool_registry · event_bus
  ├─ domain/    task_fsm · policy
  └─ contracts/ ports · models · events · permissions · errors
```

依赖方向单向内聚：`contracts/` 不依赖任何基础设施 crate，`kernel/`、`domain/` 不依赖 `runtime/`、`adapters/`，SQLite 只出现在 `adapters/storage/`。这条规则由 `tools/archcheck` 强制（Phase 0 交付，`cargo run --locked --quiet -p nature-archcheck`）。

## 阶段路线

| 阶段 | 内容 |
| --- | --- |
| Phase 0 | 骨架、contracts、Task FSM、EffortRouter、架构门禁 |
| Phase 1 | 双引擎（ACP + ModelProvider）与统一取消机制 |
| Phase 2 | MCP 与 Scoped Token 权限 |
| Phase 3 | 双 Lane 与调度 |
| Phase 4 | 持久化与安全恢复（**第一个 MVP 到此为止**） |
| Phase 5 | Context、Memory、Worktree |
| Phase 6 | 服务化与 Sandbox |
| Phase 7 | 部署、观测与端到端发布 |
| Phase 8 | Operation Ledger 人工核验与 fail-closed 收口 |
| Phase 9～17 | 可信宿主核验、保留/清除结果边界、持久化、HTTP 与审计投影 |
| Phase 18 | 生产装配与安全闭环收口 |
| Phase 19 | 0-Token 外部信号感知 |
| Phase 20 | 安静优先主动触达与崩溃安全通知 |
| Phase 21 | L1/L2/L3 受控能力进化 |
| Phase 22 | 独立进程监督与单次受控回退 |

必须按顺序实施：前一阶段验收通过才能进入下一阶段（详见规格 §16）。

## 验收命令

在根目录执行（Phase 1 收口时 CI 与 WSL 本地均通过；见各阶段收口报告）：

```
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo run --locked --quiet -p nature-archcheck
```

## 文档

- [docs/PROJECT_SPEC.md](docs/PROJECT_SPEC.md)：规格。状态机、锁、审批、账本、恢复的权威定义都在这里。
- [docs/PHASE0_REPORT.md](docs/PHASE0_REPORT.md)：Phase 0 交付报告——已交付内容、接口、状态机、验收结果与尚未实现项。
- [docs/PHASE1_REPORT.md](docs/PHASE1_REPORT.md)：Phase 1 交付报告——双引擎、取消传播、验收矩阵与真实 Engine/供应商边界。
- [docs/PHASE2_REPORT.md](docs/PHASE2_REPORT.md)：Phase 2 交付报告——MCP 授权、Scoped Token 生命周期与验收边界。
- [docs/PHASE3_REPORT.md](docs/PHASE3_REPORT.md)：Phase 3 交付报告——双 Lane、调度与验收边界。
- [docs/PHASE4_REPORT.md](docs/PHASE4_REPORT.md)：Phase 4 交付报告——持久化与安全恢复。
- [docs/PHASE5_REPORT.md](docs/PHASE5_REPORT.md)：Phase 5 交付报告——Context、Memory 与 Worktree。
- [docs/PHASE6_REPORT.md](docs/PHASE6_REPORT.md)：Phase 6 交付报告——服务化与 Sandbox。
- [docs/PHASE7_REPORT.md](docs/PHASE7_REPORT.md)：Phase 7 交付报告——部署、观测与发布准备。
- [docs/PHASE8_REPORT.md](docs/PHASE8_REPORT.md)～[docs/PHASE17_REPORT.md](docs/PHASE17_REPORT.md)：Operation Review 与可信宿主保留/审计边界的历史收口报告。
- [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md)：部署、验证与回滚步骤。
- [AGENTS.md](AGENTS.md)：仓库协作规则，AI 宿主与人类贡献者共用。
- [docs/rfcs/](docs/rfcs/README.md)：重大设计提案的流程与模板。
- [README.en.md](README.en.md)：英文版 README，与本文同步维护。

文档语言规则（详见 [AGENTS.md](AGENTS.md)「语言规则」）：代码与代码注释一律英文；README 中英文各一份；RFC 中英文各一份；PR 标题与正文一律英文。

## 许可与归属

本项目以 [Apache License 2.0](LICENSE) 发布。

部分仓库级文件曾参考 OceanBase Mate 项目（Apache-2.0）改写；历史归属声明见 [NOTICE](NOTICE)。
