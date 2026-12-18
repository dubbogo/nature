# 架构

本文描述 nature 的实际分层与强制规则。需求与语义以 [`docs/PROJECT_SPEC.md`](docs/PROJECT_SPEC.md) 为准；
本文只回答「代码怎么组织、边界怎么被强制」。

## 1. 分层

```text
crates/nature-core/src/
├── contracts/   Ports（AgentEnginePort / AgentSession / PermissionHandler / ToolExecutor）、
│                模型（Lane / EffortTier / TaskStatus / *Id）、
│                事件（AgentEvent / DomainEvent）、权限、分层错误
├── domain/      确定性领域逻辑：Task 状态机
├── kernel/      本地规则与策略：EffortRouter、Engine 路由策略、工具名归一化、fail-closed 权限策略
├── runtime/     （Phase 3+）Chat Lane / Task Lane / 调度 / 锁 / 审批 / 恢复
├── adapters/    （Phase 1+）Engine（ACP / ModelProvider）、MCP、storage、sandbox、channels
└── bootstrap/   配置加载；composition_root.rs（Phase 1+）是唯一装配点
```

依赖方向单向向内：

| 层 | 允许依赖 | 理由 |
| --- | --- | --- |
| `contracts` | 仅自身 | 核心与基础设施之间唯一的边界 |
| `domain` | `contracts` | 领域逻辑必须无 IO，才能被穷尽测试 |
| `kernel` | `contracts`、`domain` | 只做规则计算，不碰执行 |
| `runtime` | `contracts`、`domain`、`kernel` | 通过 Ports 使用基础设施 |
| `adapters` | `contracts`、`domain`、`kernel` | 实现 Ports，不反向依赖 runtime |
| `bootstrap` | `contracts`、`domain`、`kernel`、`runtime`；**仅 `composition_root.rs` 可再用 `adapters`** | 除装配点外，bootstrap 不得命名具体 Adapter |
| `main.rs` | `contracts`、`bootstrap` | 只加载配置并启动 |

这些规则不是约定，而是由 `tools/archcheck`（二进制 `nature-archcheck`，
`cargo run --locked --quiet -p nature-archcheck`）校验。门禁按代码判定，不按 `use` 语句判定：
它读取剥离注释与字面量之后的整份代码，表达式里的
`crate::adapters::storage::SqliteRepo::new()`、`super::super::adapters` 与
`use crate::adapters::storage;` 被同等对待（`super` 按**书写位置**的模块路径解析，
内联 `mod name { … }` 块算作一个层级，所以块内的 `super` 从块出发计数，模块名按 Unicode
标识符读取）；raw identifier 先归一再判定（`crate::r#adapters` 就是 `crate::adapters`）；
根别名同样归一：`use crate as k;` / `extern crate self as k;` / `use crate::{self as k}` 之后，
`k::adapters::…` 就是 `crate::adapters::…`（`k::*` 按所有已注册层展开），指向 `self` / `super` 的
别名按书写处的模块解析——否则换个写法就能绕过依赖方向。
宏 token tree 是例外：`macro_rules!` 定义体与 `name!( … )` 调用体里的 `mod` 只在展开处成立，
其中的 `super` 因展开点未定而不判定（门禁不展开宏，属已知覆盖缺口），但 `crate::` 路径仍判定。
门禁同时检查：

- `contracts/` 中不出现 `sqlx` / `rusqlite` / `reqwest` / `rmcp` / `agent_client_protocol`、
  `SqlitePool` / `SqliteConnection` / `Transaction<` / `Row`——注释与字符串里的同名词不算，
  代码里以任何路径形式出现的都算；
- `contracts/` 只引用 §4.6 允许的外部 crate（`use` 与内联路径都检查）；
- 存储驱动只出现在 `adapters/storage/`；
- `bootstrap/` 中只有 `composition_root.rs` 可以依赖 `adapters/`；
- `crates/` 下**每个**产品 crate 的直接依赖都落在**当前阶段**的允许清单内（阶段取自根
  `Cargo.toml` 的 `[workspace.metadata.nature] phase`，清单见 `tools/archcheck` 的
  `PHASE_SCOPES`，与规格 §15.2、§16 一一对应）；
- 扫描范围按目录发现：`crates/` 下每个声明了 `Cargo.toml` 的目录都逐个扫描，不硬编码 crate 名；
  缺 `src/` 的 crate 目录直接失败，不会退化成「扫描 0 个文件」；`tools/` 是工具 crate，不扫描；

**如何验证门禁本身有效**：在临时副本里注入一条违规，门禁必须 `exit 1`。只跑一次绿是不够的
——门禁失效时它照样是绿的。`tools/archcheck/FIXTURES.md` 记录了每条检查对应的语料用例，
以及「把该项检查改坏后，哪个用例会失败」的负控矩阵。

## 2. Ports 纯度

`contracts/ports.rs` 的签名只允许：基础类型、领域枚举/newtype（`TaskId`、`SessionId`、
`EffortTier`、`TaskStatus` …）、领域错误与 `Result`。

禁止项与理由见规格 §4.6：一旦签名里出现 `sqlx::Pool` 或事务句柄，换驱动就要动核心，
分层规则形同虚设。需要「同一事务」语义时，由 Adapter 提供语义明确的高层方法
（例如 `commit_transition`），而不是把 `Transaction` 交给调用方。

## 3. Task 状态机

实现：`domain/task_fsm.rs`。状态变更只能经过 `TaskStateMachine::transition`，
非法迁移返回 `TaskError::IllegalTransition`，且**不改变内部状态**。

| 当前 | 目标 | 条件 |
| --- | --- | --- |
| `Created` | `Queued` | Task 入队 |
| `Created` | `Cancelled` | 入队前被取消 |
| `Queued` | `Running` | Scheduler 成功获取全部资源锁并完成启动校验 |
| `Queued` | `Cancelled` | 排队中被取消 |
| `Running` | `WaitingApproval` | 需要人工审批（此时释放资源锁） |
| `Running` | `Completed` | 执行成功 |
| `Running` | `Failed` | 执行失败 |
| `Running` | `Cancelled` | 取消流程完成 |
| `Running` | `NeedsHumanCheck` | 无法安全自动恢复 |
| `WaitingApproval` | `Queued` | 审批通过，等待 Scheduler 重新调度（锁等待超时同样回到 `Queued`） |
| `WaitingApproval` | `NeedsHumanCheck` | 工作区漂移或恢复条件不满足 |
| `WaitingApproval` | `Cancelled` | 审批期间被取消 |
| `NeedsHumanCheck` | `Queued` | 人工决定恢复且重新校验通过 |
| `NeedsHumanCheck` | `Cancelled` | 人工决定取消 |

共 14 条合法边，与规格 §8.2 的表逐条对应。终态（`Completed` / `Failed` / `Cancelled`）没有任何出边。
`WaitingApproval` **没有**到 `Running` 的边：审批通过只能回到 `Queued`，由 Scheduler 重新抢锁并重新校验，
Approval Handler 不得直接启动 Task（规格 §8.1、§10.3）。
`NeedsHumanCheck` **不是**终态，但没有到 `Running` 的直接边：人工恢复必须先回到 `Queued`，
重新走资源获取与工作区校验，不允许从挂起点盲目续跑。

三个容易写错的点，都有专门的回归测试：

- `Running -> Queued` 不合法（只能经 `WaitingApproval` / `NeedsHumanCheck` 回到队列）；
- `WaitingApproval -> Running` 不合法（见上）；
- 自迁移（`X -> X`）一律不合法。

## 4. EffortRouter

实现：`kernel/effort_router.rs`。纯函数，无 IO，输出附「得出该档位的原因」。

优先级：

1. **显式指令**（用户指定档位）→ 受策略上限裁剪，原因记为 `Explicit` 或 `ExplicitClamped`；
2. **轨道 + 复杂度**：

   | 轨道 | Trivial | Routine | Complex |
   | --- | --- | --- | --- |
   | Chat | Low | Low | Medium |
   | Task | Low | Medium | High |

3. **无复杂度信号** → `EffortPolicy::default_tier`；
4. **策略上限** → 任何结果都裁到 `max_tier`，原因记为 `PolicyClamped`。

Chat 轨道默认不升到 `High`：交互式会话优先首字延迟，重推理场景应派发到 Task Lane。

### set_effort 的降级语义

路由只决定**请求**哪一档，真正下发由 `AgentSession::set_effort` 完成：

- Engine 支持动态档位时，Adapter 执行对应适配逻辑；
- Engine 不支持时，`set_effort` 返回 `Ok(())` 并忽略本次设置，只记 `tracing::debug!`
  （Engine、Session、档位）；
- **不得**因为底层不支持而中断会话；
- `Ok(())` 只表示 Runtime 接受了请求，**不代表**模型真的按该档位推理。

`AgentEnginePort::supports_dynamic_effort()` 默认 `false`，Adapter 在确认能力后才覆盖为
`true`。降级语义由 `tests/mock_engine_set_effort.rs` 用 Mock Engine 验证：不支持时返回
`Ok(())`、档位不生效、后续 `prompt` 仍然可用。

## 5. 配置与数据目录

`bootstrap/config.rs` 只做环境变量到纯值配置的映射（规格 §3.3），不命名任何适配器类型：

- 数据目录：优先 `NATURE_DATA_DIR`，否则 `~/.nature/workspace`；数据库路径 `${data_dir}/nature.db`；
- Engine 路由：`NATURE_ENGINE_CHAT` / `NATURE_ENGINE_TASK`（以及可选的 `*_FALLBACK_*`），非法 id 在加载期报错；
- 模型供应商：`NATURE_LLM_BASE_URL` / `NATURE_LLM_MODEL` / `NATURE_LLM_API_KEY_ENV` / `NATURE_LLM_PROVIDER`，端点与模型必须成对出现；
- 本地开发显式指定的 `workspace/` 可作为数据目录，但运行数据不入库；
- 测试一律用 `tempfile::TempDir`，不碰用户默认目录。

配置文件（TOML/JSON）的解析等到确实需要时再引入；当前阶段不为此添加依赖，引入时按规格 §15.2 走依赖相位化。

## 6. 阶段落点

| 内容 | 阶段 | 位置 |
| --- | --- | --- |
| 契约、Task FSM、EffortRouter、架构检查 | Phase 0 | 已实现 |
| ACP / ModelProvider 双引擎 | Phase 1 | `adapters/engines/` |
| 统一取消机制（`CancellationToken` 传播） | Phase 1 | `adapters/engines/{acp,llm}/`、Session 生命周期 |
| MCP 与 Scoped Token | Phase 2 | `adapters/mcp/`、`runtime/` 权限强制点 |
| 双 Lane 与调度 | Phase 3 | `runtime/{chat_lane,task_lane,chat_pool}` |
| 持久化、锁、审批、账本、恢复 | Phase 4 | `adapters/storage/`、`runtime/{resource_lock,approval_gate,recovery}` |
| Context、Memory、Worktree | Phase 5 | `kernel/context_budget`、`adapters/` |
| 服务化与 Sandbox | Phase 6 | `adapters/sandbox`、HTTP 入口 |
| Operation Review 与可信宿主边界 | Phase 8～17 | `runtime/retention_*`、`adapters/storage/sqlite/retention_*` |
| 生产装配与安全闭环 | Phase 18 | `bootstrap/composition_root.rs`、`runtime/`、HTTP Router |
| 0-Token 信号感知 | Phase 19 | `runtime/signal_watcher.rs`、`adapters/signals/`、`adapters/storage/sqlite/signals.rs`；Unix 范围已实现，Windows 目录源与 macOS 运行证据待完成 |
| 安静主动性 | Phase 20 | 规划中；必须保持 contracts/runtime/adapters 分层 |
| 受控能力进化与进程监督 | Phase 21～22 | 规划中；Supervisor 不得依赖业务 Runtime |

## 7. 交付状态与生产可达性

架构文档区分四种状态：

1. **Contract**：领域类型与 Port 已定义。
2. **Library**：实现与专项测试存在。
3. **Production-wired**：由 `bootstrap/composition_root.rs` 接入服务生命周期，公开入口真实可达。
4. **Real integration**：在声明的真实 Engine、宿主、网络或部署环境完成验证。

只有第三种状态才能称为主服务已提供该能力；只有第四种状态才能声明对应外部环境已验证。
Phase 18 负责补齐现有 contract/library 能力的生产装配，不改变 Phase 0～17 的历史架构定义。

Phase 19～22 新增链路仍遵守既有方向：确定性策略属于 `domain/` 或 `kernel/`，编排属于
`runtime/`，文件、网络、SQLite、通知通道、Git 与进程控制属于 `adapters/`，所有装配仍只发生在
`bootstrap/composition_root.rs`。独立 Process Supervisor 是最小外层组件，不引用 Engine、MCP、
storage 或业务 runtime。
