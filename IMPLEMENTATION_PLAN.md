# 实施计划

按 [`docs/PROJECT_SPEC.md`](docs/PROJECT_SPEC.md) §16 的顺序推进：**前一阶段验收未通过，不得进入下一阶段**。
每个阶段结束都要跑完 §18.3 的四条验收命令，并留下可复现的验证记录。

## Phase 0 — 骨架与核心契约（已交付）

| 交付物 | 状态 | 位置 |
| --- | --- | --- |
| Cargo Workspace | 完成 | `Cargo.toml`（`members = ["crates/nature-core", "tools/archcheck"]`） |
| 工具链固定 | 完成 | `rust-toolchain.toml`（1.95.0 + `clippy` / `rustfmt`） |
| Contracts 类型与 Trait | 完成 | `crates/nature-core/src/contracts/` |
| 强类型 `AgentEvent` | 完成 | `contracts/events.rs`（内部标签序列化） |
| `TaskStatus` + 状态机 | 完成 | `domain/task_fsm.rs` |
| `EffortRouter` + 降级语义 | 完成 | `kernel/effort_router.rs`、`tests/mock_engine_set_effort.rs` |
| 架构门禁 | 完成 | `tools/archcheck`（`nature-archcheck`） |
| 基础单元测试 | 完成 | `crates/nature-core/tests/`（5 个测试文件） |
| 架构与实施文档 | 完成 | `ARCHITECTURE.md`、`IMPLEMENTATION_PLAN.md` |

验收：`cargo fmt --all -- --check` / `cargo clippy --locked --workspace --all-targets -- -D warnings` /
`cargo test --locked --workspace` / `cargo run --locked --quiet -p nature-archcheck` 全部通过。

未实现（按规格 §18.5 明确排除）：ACP Adapter、MCP Server、SQLite Repository、Scheduler、
ResourceLockManager、ApprovalGate，以及任何 Phase 1～6 的重型 SDK。

逐项交付内容、接口、依赖与验收结果见 [docs/PHASE0_REPORT.md](docs/PHASE0_REPORT.md)（§18.4）。

## Phase 1 — 双引擎与取消传播

目标：ACP Engine（外部 Agent 进程）与 ModelProviderEngine（直接调模型）通过同一组 Ports 可用。

当前状态：Phase 1 实现与测试已交付，收口见 [docs/PHASE1_REPORT.md](docs/PHASE1_REPORT.md)。
在收口报告记录的四条验收命令全部通过且真实 Engine / 供应商边界明确前，不得开始 Phase 2 实现。

**入口前置（缺一不得开工）**

- `docs/rfcs/` 提交 Phase 1 设计提案（中英双份）：Engine 选型与 Session 绑定语义、ACP 握手与进程回收、工具名归一化规则、`reasoning_effort` 能力协商。设计需细到「非作者可据此实现」。
- ~~把门禁的 Phase 0 依赖允许清单相位化（同一 PR 更新规格 §16）~~：已完成（`PHASE_SCOPES` + 根
  `[workspace.metadata.nature] phase`，见规格 §15.2「阶段声明」）。Phase 1 引入依赖时只需把 `phase`
  改成 `1`，并在同一 PR 里确认 `PHASE_SCOPES` 的 Phase 1 行包含该依赖。
- 对 `agent-client-protocol` 与模型供应商 API 各做一次最小 Spike，记录核实日期、版本、MSRV 与 feature；未确认的 API 不进正式实现。

- 引入 `agent-client-protocol`、`tokio-util`，以及 `reqwest`（后者仅在确实需要时）。
- 统一 `CancellationToken` 机制：ACP 子进程、ModelProvider 请求 / 流式响应、Tool Loop 与
  Session 生命周期全部接受并传播取消信号；失败 Turn 不得污染会话历史。
- `adapters/engines/registry.rs`：Engine 注册与按 id 查找；`router.rs`：任务类型 → Engine。
  **已交付**：注册表校验 id 形态并拒绝重复注册；路由器按 Lane 选中 Engine，返回 Engine 自己的
  Session（不包装，所以「会话中途换 Engine」无法表达），fallback 只在显式配置且仅发生在创建路径上，
  并发出 `DomainEvent::EngineFallback` + WARN 日志；root cause 不被替换失败掩盖。
- `adapters/engines/acp/`：子进程启动（`env_clear()` + 显式白名单）、协议握手、
  两级终止（TERM → KILL）、整棵进程树回收、stderr 捕获。
  **已交付**：`config.rs` 负责白名单与隔离档案（`HOME` / `XDG_*` / `TMPDIR` 重定向到
  `${data_dir}/agents/<name>/`）；`process.rs` 负责 stderr 有界捕获（8 KiB）与 stdin EOF →
  `SIGTERM` → `SIGKILL` 的进程组终止；`events.rs` 把 `SessionUpdate` 映射成 `AgentEvent`；
  `preset.rs` 提供 `acp:claude-code` 与 `acp:codex`；`mod.rs` 承载握手、prompt 循环与权限请求。
  秒退的 agent 会在错误里带上 stderr 与退出状态，SDK 在闭包执行前失败时也一样。
- `adapters/engines/llm/`：工具调用循环；仅在确认供应商支持时发送 `reasoning_effort`。
  **已交付**：`stream.rs` 做 SSE 解码与 `tool_calls` 碎片聚合，`capability.rs` 是
  `reasoning_effort` 白名单表，`config.rs` 承载端点/模型/超时/步数，`mod.rs` 驱动「请求 → 执行工具 →
  回填 → 再请求」的循环；`max_steps` 用尽报 `AgentError::ToolLoopExceeded`。`ToolExecutor` 的生产实现
  随 Phase 2 的 MCP 接入，Phase 1 只有测试里的脚本化实现。
- `bootstrap/composition_root.rs`：唯一装配点。**已交付**（登记 `acp:claude-code`、`acp:codex`，并在
  配置模型供应商时按名称登记，例如 `llm:openai:chat` / `llm:openai-compatible:chat`）；Phase 1 尚无审批流，权限处理器为
  fail-closed 的 `DenyAllTools`。
- 允许更改 Engine 的只有显式配置，且 fallback 必须产生可观察事件与日志。**已交付**。

验收重点：子进程秒退、握手超时、stderr 捕获、工具名归一化、不支持 `set_effort` 的模型降级。
已覆盖：ACP 秒退 / 握手超时 / stderr / 超时后子进程清理 / 环境隔离；工具名归一化与失败
closed；SSE 跨 Chunk UTF-8；`length` / `content_filter`；工具循环与上限；LLM 取消传播、
Session 存活、失败 Turn 历史回滚；`reasoning_effort` 能力协商。

## Phase 2 — MCP 与 Scoped Token

- 已交付：`InternalToolSpec` 注册表（名称、描述、Lane 范围、权限级别、副作用、所需
  scopes），包含归一化名称校验、重复注册拒绝与确定性列表；仅作为元数据事实源，不执行
  工具、不签发 token、不替代权限处理。
- 已交付：进程内 Scoped Token 生命周期，包含 CSPRNG 生成、Task/Lane 绑定、scopes、
  TTL、显式与状态驱动撤销；`RevocationState` 仅定义持久化撤销查询边界，持久化实现、
  权限执行由 MCP Server Adapter 强制，持久化撤销查询仍留在 Phase 4。
- 已交付：MCP Server Adapter，使用官方 `rmcp` SDK 处理协议与传输，不做自研
  JSON-RPC；仅允许 IPv4 loopback 监听（默认 `127.0.0.1`，支持随机或显式端口）；
  以 Scoped Token 元数据认证，暴露阶段按 Lane / scope / 权限过滤，执行阶段重复校验
  Token、工具注册、Lane、scope 与 Permission Handler。Phase 2 交付只覆盖进程内
  Token 状态，持久化撤销查询仍由 Phase 4 存储 Adapter 实现。
- Scoped Token：绑定 `task_id` / Lane / scopes + TTL；Task 进入 `WaitingApproval`、
  `NeedsHumanCheck` 或终态时立即撤销（规格 §8.3、§6.2）。规格未要求绑定 `session_id`。
- 权限强制点在**暴露**与**执行**两个阶段各有一道，且都以归一化工具名为准。

验收重点：Token 过期、撤销后调用被拒、跨 Task/跨 Lane 调用被拒、挂起或终止执行即撤销、双重权限。

## Phase 3 — 双 Lane 与调度

- 已交付：`runtime/chat_pool.rs` 支持同一 Session 的活动 Prompt 互斥与后续复用；
  `runtime/chat_lane.rs` 在执行层拒绝非 Chat / side-effect 工具并支持派发 Task；
  `runtime/task_lane.rs` 提供 Fast / Workspace / Heavy 三级队列（默认 4/2/1）、FIFO
  冲突跳过、防饥饿与 CancellationToken 语义。测试见 `tests/phase3_lanes.rs`。
- `runtime/chat_lane.rs`：只读默认、高风险工具在执行层拒绝、需要副作用时派发到 Task Lane。
- `runtime/chat_pool.rs`：已实现同一 Session 的活动 Prompt 互斥与 Session 复用；预热、轮换、
  异常 Session 清理与池关闭不在 Phase 3 交付清单内，仍待后续实现。
- `runtime/task_lane.rs`：Fast/Workspace/Heavy 三级队列（默认 4/2/1），FIFO + 冲突跳过 + 防饥饿。
- 调度层继续传播 `CancellationToken`（机制与 `tokio-util` 已在 Phase 1 引入，此处不重复引入依赖）。

验收重点：Chat 写操作拒绝、并发 Prompt 限制、取消传播、队列上限、防饥饿。

## Phase 4 — 持久化与安全恢复（第一个 MVP 终点）

- 引入 `sqlx 0.9`（`sqlite-bundled`）+ `sha2`；`adapters/storage/` 落地。
- 表：`tasks`、`task_events`、`outbox`、`operations`、`approvals`、`resource_locks`、
  `sandbox_tickets`、`idempotency_keys`。
- 写事务一律 `BEGIN IMMEDIATE`；Task 状态 + `task_events` + `outbox` 同事务提交。
- `task_events.seq` 生成方式（迁移设计与 Repository 必须显式实现，不得留空）：写事件的同一事务内
  执行 `SELECT COALESCE(MAX(seq), 0) + 1 FROM task_events WHERE task_id = ?` 取号，配合唯一索引
  `(task_id, seq)` 兜底；同一事务写多个事件时逐个重新取号，不得复用；唯一索引冲突时整体回滚并重试。
  禁止在事务外预取序号，也禁止用「读到的 max + 内存自增」跨语句传递。
- `runtime/resource_lock.rs`：资源键排序后批量获取、冲突整体回滚、同 Task 幂等续租。
- `runtime/approval_gate.rs`：进入 `WaitingApproval` 释放锁；批准后重抢锁 + 校验 Worktree
  `HEAD` + 原子消费 30 秒一次性票据；漂移则 `NeedsHumanCheck`。
- `runtime/recovery.rs`：启动对账；`Executing` → `Unknown`，禁止自动重放。
- 迁移用 `sqlx::migrate!`；提交 `.sqlx/` 以支持 `SQLX_OFFLINE=true` 构建。

验收重点：§17.4 全部条目 + §17.5 的 9 个崩溃注入点（其中第 9 点为「外部工具返回后、结果状态
`Succeeded` / `Failed` / `Unknown` 落库前」）。

## Phase 5 — Context、Memory、Worktree

- `kernel/context_budget.rs`：4-slot 预算与裁剪；Context 组装不引入隐式全局状态。
- Memory：本地 Markdown 是 source of truth，显式写入；SQLite FTS5 只做派生检索索引；不做透明「记忆」黑箱。
- Memory 治理：DLP 检查、`Forget` 与归档；Artifact Offloading 把长内容移出 Context，只保留引用与摘要。
- Worktree：创建/校验/清理；快照比对；把 `HEAD` 漂移作为可检测事实而非假设。

## Phase 6 — 服务化与 Sandbox

- 引入 `axum`；HTTP 入口只做协议转换，业务仍在 runtime。
- Sandbox：资源与文件系统边界；明确它不是多租户隔离。

## Phase 7 — 部署、观测与端到端发布

- 服务生命周期：配置加载、绑定、健康/就绪、后台任务与优雅停机。
- 观测基础：结构化事件、指标导出、审计记录与安全脱敏。
- 发布工件：平台二进制、配置样例、部署/回滚文档与 Phase 7 报告。
- 验证边界：未定义或未执行的外部部署目标一律记录 `NOT_RUN`。

## Phase 8 — Operation Ledger 人工核验与收口

当前状态：Phase 8 实现与测试已交付，收口见 [docs/PHASE8_REPORT.md](docs/PHASE8_REPORT.md)。

- 收口验证基线 `c59fa694b71582e46172db9cca4140a21f41f000` 的 post-merge Linux CI run
  [49799615254](https://github.com/dubbogo/nature/actions/runs/49799615254) 四项检查全部 PASS；
  本地 Windows `cargo test --locked --workspace` 因既有 ACP Windows 进程回收计时断言 FAIL。
  收口边界与 main 基线失败记录见
  [docs/PHASE8_REPORT.md](docs/PHASE8_REPORT.md)。
- 迁移 `operations.review_status` 与 `operation_reviews`；Operation Review Repository 复用 SQLite 与 `BEGIN IMMEDIATE`。
- 未核验 `Unknown` 与 `Executing` Operation 阻止 Task 终态；人工核验后按 FSM 迁移并原子释放 Task 资源。
- `ManuallyClosed` 保持 `Unknown`，继续禁止自动重放。

## Phase 9 — Operation Review 可信宿主边界

当前状态：Phase 9 实现与测试已交付，收口见 [docs/PHASE9_REPORT.md](docs/PHASE9_REPORT.md)。

- `OperationReviewRequest::validate` 拒绝空标识、空白审查者、空白证据、超界时间戳与超界长度；
  512 字节边界不截断。
- `OperationReviewHostService` 只做域校验和一次 Repository 委托；认证、授权与身份脱敏归宿主。
- `composition_root.rs` 唯一装配 SQLite Repository 与 Host Service，不新增 HTTP / CLI / SDK。
- `review_id` 提交后重复、已核验 Operation 换新 ID、失败事务残留均有回归测试；首次结果不回放。
- 复用 Phase 8 `BEGIN IMMEDIATE` 原子事务、审计事件与资源清理；`ManuallyClosed` 保持 `Unknown`。
- 架构门禁 phase 升级到 9，并新增 allow / deny 语料。

## Phase 10 — Operation Review 保留与清除边界

当前状态：Phase 10 实现与测试已交付，收口见
[docs/PHASE10_REPORT.md](docs/PHASE10_REPORT.md)。

- `OperationRetentionPolicyInput::validate` 在 Port 前拒绝非正 duration、越界 origin/endpoint、
  endpoint 溢出与缺失动作；validated policy 不可绕过校验构造。
- `OperationRetentionHostService::plan` 输出确定性、sanitized 的宿主清除计划，且无 storage、
  audit/outbox、Task state、scheduler、executor 或 external side effect。
- 计划只描述 reviewed Operation referenced payloads 与 host-held payload reference target shape；
  宿主继续拥有认证、授权、策略版本、目标选择、计划记录、执行、结果核验和失败升级。
- 认证/授权宿主执行、目标选择、存储或引用载荷删除、失败注入与外部副作用均为 `NOT_RUN` 边界，
  不属于本阶段交付。

## Phase 11 — Retention Execution Outcome Boundary

当前状态：契约、原子 reservation 与行为矩阵已实现，收口见
[docs/PHASE11_REPORT.md](docs/PHASE11_REPORT.md)。

- 基于 [RFC 0126](docs/rfcs/0126-phase11-retention-execution-outcome-boundary.md) 补齐 Phase 10
  交付报告中明确的宿主执行、结果核验与失败升级边界。
- 交付目标：稳定 execution attempt、sanitized target-selection digest 与 `Succeeded` /
  `Failed` / `Unknown` 结果契约；同一 attempt 不得触发第二次外部删除，不确定结果禁止自动重试
  或改写权威核验事实。
- 本阶段仍不实现 Runtime 执行器、调度器、目标枚举、默认保留策略、存储 schema、HTTP API、CLI
  或 SDK；目标选择、不可逆删除与失败证据继续由可信宿主持有。
- 已交付：`RetentionExecutionAttemptId`、三态 `RetentionExecutionOutcome`、Port 前
  validation、sanitized failure reason、纯内存原子 reservation registry 与幂等 result
  submission；取消 / 超时 / 部分失败 / 崩溃统一归类 `Unknown` 并禁止重新授权或推断成功。

## Phase 12 — Host Integration Boundary

当前状态：Phase 12 实现与测试已交付，收口见
[docs/PHASE12_REPORT.md](docs/PHASE12_REPORT.md)。

- `RetentionOrchestrationRequest` 与 `RetentionOrchestrationStatus` 定义可信宿主已认证请求、
  plan / attempt binding 校验与只读状态投影。
- `RetentionOrchestrationRepository` 和 `RetentionOrchestrationOutcomeRepository` 只定义
  durable reservation 与 outcome persistence Port，不落库。
- `RetentionOrchestrationHostService` 不改写 review facts、不改 Task 状态、不自动重试
  `Unknown`，Repository 失败不授予执行权。
- 认证授权、目标选择、不可逆删除、失败证据正文、持久化 Adapter 和部署路径均为 `NOT_RUN`
  边界，不属于本阶段交付。

## Phase 13 — Durable Host Repository Persistence

当前状态：Phase 13 实现与测试已交付，收口见
[docs/PHASE13_REPORT.md](docs/PHASE13_REPORT.md)。

- 目标是为 Phase 12 的 `RetentionOrchestrationRepository` 与
  `RetentionOrchestrationOutcomeRepository` 提供现有 SQLite 技术栈下的持久化 Adapter。
- 写路径必须使用 `BEGIN IMMEDIATE`，保持 reservation、binding 与 first-outcome 语义。
- 不新增依赖、执行器、调度器、外部副作用、HTTP API、CLI、SDK 或 `Unknown` 自动重试。
- 实现前先按 storage schema、原子行为矩阵、重启恢复三个可并行调研方向拆分任务。

## Phase 14 — Trusted Host API Boundary

当前状态：Phase 14 实现与测试已交付，收口见
[docs/PHASE14_REPORT.md](docs/PHASE14_REPORT.md)。

- 目标是在 Phase 13 持久化之上定义可信宿主可调用的最小 API 边界。
- 认证、授权、目标选择、不可逆删除与失败证据继续由可信宿主持有。
- API 只提供授权后的只读 status 与显式 outcome 提交，不新增执行权、调度、重试或副作用。
- 先落地规格与 RFC，再并行推进 API 契约、实现与收口报告。

## Phase 15 — Trusted Host HTTP Transport

当前状态：Phase 15 实现与测试已交付，收口见
[docs/PHASE15_REPORT.md](docs/PHASE15_REPORT.md)。

- 目标是把 Phase 14 可信宿主 API 暴露为最小 Axum HTTP 边界。
- 宿主先完成认证与授权，HTTP 层只在获得 `TrustedHostAuthorization` 后访问 API。
- 只提供 status 与 explicit outcome 两个端点，不新增执行权、调度、重试或副作用。
- 先落地规格与 RFC，再实现 HTTP 契约与行为测试，最后收口。

## Phase 16 — Trusted Host Audit Projection

当前状态：Phase 16 实现与测试已交付，收口见
[docs/PHASE16_REPORT.md](docs/PHASE16_REPORT.md)。

- 目标是在 Phase 13 持久化事实之上，为已认证授权的宿主定义只读、脱敏、分页审计投影。
- 投影只暴露 attempt id、绑定摘要、reservation 决策、首个 explicit outcome、时间戳与 schema 版本。
- 宿主继续拥有认证、授权、目标选择、不可逆删除与失败证据正文；投影不新增执行权、调度、
  重试或任何写入口。
- 入口前置已完成：规格与 RFC 0186 已合并，projection 契约、分页游标与脱敏字段已实现。
- 交付顺序已完成：契约与行为测试、只读查询、错误映射与收口报告均已交付。

## Phase 17 — Trusted Host Audit HTTP Transport

当前状态：Phase 17 实现与测试已交付，收口见
[docs/PHASE17_REPORT.md](docs/PHASE17_REPORT.md)。

- 目标是把 Phase 16 审计投影暴露为最小可信宿主 HTTP 边界。
- 宿主先完成认证与授权，HTTP 层只在获得 `TrustedHostAuthorization` 后访问 Phase 16 投影。
- 只提供 audit page 一个端点，不新增执行权、调度、重试或副作用。
- 入口前置已完成：规格与 RFC 0205 已合并，HTTP 契约、路由、DTO 与错误映射已实现。
- 交付顺序已完成：行为测试、传输实现与收口报告均已交付。

## Phase 18 — Runtime Closure and Production Wiring

当前状态：Phase 18 已交付（Issue #216～#218 关闭，PR #224～#227 已合并），验收证据见各 Issue 关闭评论。Phase 0～17 的历史交付定义保持不变。

- 把 Outbox Publisher 接入 `ServiceLifecycle`，覆盖启动扫描、轮询、退避、取消与优雅停机。
- 收敛一次性票据的完整绑定与 `Operation Pending -> Executing` 原子事务。
- 修复 `enter_waiting` 条件更新，并建立批准后重新抢锁、Worktree 校验、票据消费的唯一恢复入口。
- 把已承诺的 SSE、Runtime Status 与 trusted-host HTTP Router 接入主服务并做 Composition 级测试。
- 同步阶段元数据、入口文档、Phase 2 报告占位和 Phase 6 失效证据路径。
- 门禁前置已完成：根 phase、`PHASE_SCOPES` 与 allow/deny 语料已扩展到 Phase 18，不新增依赖。
- 不实现 Phase 19～22 能力，不新增外部通知或自动代码修改。

## Phase 19 — 0-Token Signal Ingestion

当前状态：Phase 18 验收已通过；契约由 RFC 0229 及其修订固定（Issue #219，PR #229、#230）。
实现按堆叠顺序推进：#231（契约 + 存储 + 门禁升到 Phase 19）→ #232（目录 Adapter）与
#233（Feed Adapter）并行 → #234（SignalWatcher + 装配）。验收证据记录在各 Issue 关闭评论。
进度：#231～#234 已交付；#234 包含固定间隔 SignalWatcher、严格源配置、启动重配置
复位和 `ServiceLifecycle` 装配。Windows 目录源仍按 RFC 0229 A3 返回 `InvalidConfig`：
cap-std 4.0.3 spike 显示其文件身份 API 不在公开安全接口上，后续由 #239 收口；真实
macOS 运行证据仍为 `NOT_RUN`，所以当前不是 Phase 19 完整验收。

- 先提交中英双语 RFC，固定目录/Feed 信号模型、SSRF 边界、游标与 0-Token 证明方式。
- RFC 0229 的决定：信号键为 source + 条目标识 + 内容摘要；目录每次轮询重算摘要、不跟随
  符号链接；Feed 只支持 HTTPS 上的 JSON Feed 1.1，重定向逐跳校验，DNS 校验在解析器内完成；
  Atom / RSS 留待单独 RFC；不新增 crate，只显式启用 `tokio` 的 `net` 与 `rustix` 的 `fs` feature。
- 实现确定性 SignalWatcher、Dir/Feed Adapter、SQLite cursor 与严格去重。
- 默认 5 分钟、最低 10 秒、慢请求不重入；取消与退出有界。
- 本阶段不发送通知、不创建 Task、不调用模型或工具。

## Phase 20 — Quiet Proactivity and Crash-Safe Notice Delivery

当前状态：等待 Phase 19 验收。

- 先提交中英双语 RFC，固定显著度、忽略惩罚、冷却、静默时段、日配额与时区语义。
- 默认未过门控的信号写 Inbox/deferred，不丢弃、不触发外部投递。
- Notice Delivery 复用 Operations Ledger；发送中崩溃进入 `Unknown`，禁止自动重发。
- 具体外部通道逐个 RFC，不在本阶段默认启用。

## Phase 21 — Controlled Evolution L1 / L2 / L3

当前状态：等待 Phase 20 验收。

- L1 只写数据目录中的 Skill，使用原子替换、符号链接防护与 Git 审计。
- L2 使用默认断网的受限子进程验证工具，验证前后摘要必须一致。
- L3 只在 Runtime 管理的 Worktree 内修改核心代码，经过固定门禁与人工审批；禁止自动合并。
- 任何等级升级都重新授权并写审计，不允许模型自行扩大权限。

## Phase 22 — Immutable Process Supervisor and Single Bounded Rollback

当前状态：等待 Phase 21 验收。

- 先提交中英双语 RFC，固定 boot identity、健康协议、退出分类、stable anchor 与回退条件。
- Supervisor 独立于业务 Runtime，依赖方向由 archcheck 负控强制。
- 端口/租约/配置冲突不触发回退；无法证明工作区安全时停止并人工处理。
- 满足全部条件时最多回退一次，稳定版本仍失败则停止，禁止循环。

## 固定门禁（每个阶段都必须绿）

`tools/archcheck` 是阶段推进的硬门禁，任何阶段都不得以「先合入、稍后补」的方式绕过。

- 运行：根目录 `cargo run --locked --quiet -p nature-archcheck`；子树或任意目录用 `nature-archcheck --root <dir>`。
- 退出码：`0` 干净、`1` 有违规、`2` 参数错误；CI 与本地都以 exit code 判定。
- 范围：`crates/` 下按目录发现的每个产品 crate；不扫描 `tools/`、`reference/`、`target/`；产品 crate 缺 `src/` 视为失败。
- 判定：依赖方向（§3.2，含 `main.rs` 根层限制）、Ports 纯度（§4.6）、存储驱动位置（§11.1）、`composition_root.rs` 唯一装配、当前阶段的依赖允许清单（阶段取自根 `Cargo.toml` 的 `[workspace.metadata.nature] phase`）。
- 规则与语料同步：新增规则必须补 `tests/fixtures/vNN_*` 与 `FIXTURES.md` 的用例行、负控行，保持 `EXPECTED_CASES` 与实际用例数相等；期望输出由真实二进制生成。
- 阶段切换：引入新阶段依赖时，在**同一个 PR** 内做三件事——把根 `Cargo.toml` 的 `[workspace.metadata.nature] phase` 改成目标阶段、确认 `PHASE_SCOPES` 对应行包含该依赖、更新规格 §15.2/§16；漏任何一件，architecture job 直接失败。
- 门禁自身有效性：每次改动门禁后，都要在一次性副本里注入一条对应违规确认 `exit 1`；只跑一次绿不能证明门禁有效。

## 跨阶段约束

- **依赖按阶段引入**：新增依赖必须在 `Cargo.toml` 与服务报告里说明用途，并在同一 PR 内把根
  `Cargo.toml` 的 `phase` 与 `tools/archcheck` 的 `PHASE_SCOPES` 一起改到位（否则架构检查会拒绝）。
- **规格优先**：实现与规格冲突时先改规格（同 PR），不得在代码里静默偏离。
- **不伪造验证**：未运行的检查必须明说；脚本化夹具通过不代表真实 Engine / 宿主已验证。

