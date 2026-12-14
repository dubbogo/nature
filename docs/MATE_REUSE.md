# MATE_REUSE — mate → nature 可借鉴实现映射

来源：`D:\test\github\mate`（OceanBase Mate，原 `pc-mate` 应用 crate），快照在
[`reference/mate/`](../reference/mate/)，Apache-2.0，55 个 `.rs` / 约 36.1 K 行。

本文件回答一个问题：**哪些能搬、搬到 nature 的哪个模块、搬的时候要改什么。**

---

## 1. 结论

mate 与 nature 在**架构上不同源**，能直接搬的是「基础设施手艺」，不是「业务骨架」。

- mate 是**单 crate**（`pc-mate`），`AGENTS.md` 明确「P0 结论前不按架构分层拆 crate」；
  nature 规格要求六边形分层 + `tools/archcheck` 强制边界。
- mate 的 `kernel/` 是**工单领域**（InboundEvent → Judgement → WorkItem → Delegation），
  不是 nature 的 Task / Lane / 锁 / 账本模型。
- nature 规格里的 **`resource_locks`、`outbox`、`operations` 账本、Scoped Token、
  `CancellationToken` 传播、`EffortRouter`、Task FSM 在 mate 中不存在**，必须新写。
  （关键词全库检索：`outbox` / `resource_lock` / `scoped_token` / `CancellationToken` 命中为 0。）

所以可搬比例约为：**基础设施层 ~30%、业务/领域层 ~0%**。

四条不可调和差异，移植时必须显式处理：

| 维度 | mate | nature 规格 | 处理 |
| ---- | ---- | ----------- | ---- |
| crate 结构 | 单 crate | 六边形分层 + 架构检查 | 搬进 `crates/nature-core/src/{adapters,runtime,...}`，按层落位 |
| 存储 | `rusqlite` 同步 + `Mutex<Connection>` | `sqlx` 0.9 异步池 + `BEGIN IMMEDIATE` | 只搬 SQL 与语义，API 全部重写（见 §2.6） |
| 引擎接入 | 直连 Codex app-server JSON-RPC（手写协议类型） | 官方 `agent-client-protocol` SDK | 只搬进程/探活，不搬协议类型 |
| 领域词汇 | case / work_item / delegation | task / lane / approval / operation | 词汇全部重命名，不复用类型 |

---

## 2. 高价值移植点（优先看这 8 处）

### 2.1 `config.rs` 的子进程环境白名单 —— 直接对应 §5 第 2/3 条

`reference/mate/pc-mate/src/config.rs:57`（`env_allowlist`）、
`config.rs:112`（`AgentConfig::environment()`）、`config.rs:121`（注释：默认排除 secret）。

```rust
// mate 的做法：默认白名单 + 前缀透传，白名单外一律不透传。
pub env_allowlist: Vec<String>,              // PATH/HOME/LANG/TERM/... 显式列出
pub env_passthrough_prefixes: Vec<String>,   // e.g. "LC_"

pub fn environment(&self) -> BTreeMap<OsString, OsString> {
    std::env::vars_os()
        .filter(|(key, _)| { /* allowlist match || prefix match，且排除 secret */ })
        .collect()
}
```

取：白名单数据结构、`environment()` 的过滤逻辑、「默认不泄漏 secret」的注释理由。
改：落点 `bootstrap/config.rs` + `adapters/engines/acp/`；与 §5「`env_clear()` + 只注入白名单」
配套，`env_clear()` 由 ACP SDK 的 spawn 完成，本函数只产出要注入的那份 map。

### 2.2 `agent_cli/app_server/process.rs` 的进程组边界 —— Phase 1 ACP 子进程

`process.rs:78`（`spawn`：`process_group(0)` + `kill_on_drop(false)`）、
`process.rs:131`（`terminate`：TERM → 宽限期 → KILL → reap 两级超时）、
`process.rs:232`（`survivors(pgid)`：`killpg(pgid, 0)` + Linux `/proc` 状态扫描）。

取：**整棵进程树的终止与残留探测**。这是 §5 第 9 条「Session 关闭时清理子进程及相关资源」
唯一可靠的实现方式——ACP Agent（Codex/Claude Code）会自己再 spawn shell 和 MCP server，
只 kill 直接子进程证明不了任何事。

改：spawn 交给官方 SDK；`terminate` / `survivors` / `parse_stat` 原样保留（Linux 分支），
非 Linux 分支按 mate 的 `absent_group` 语义降级。

### 2.3 `agent_cli/app_server/preflight.rs` 的探活 —— Phase 1 `health_check()`

`preflight.rs:63`（`probe`）、`preflight.rs:147`（`parse_version`）、
`preflight.rs:266`（`fingerprint`：对 `generate-json-schema` 输出做键词表指纹）。

取：**「版本号弱、协议指纹强」的判定思路**，以及临时 HOME 下沙箱化探测的做法。
改：nature 用官方 SDK，不比对 schema 快照；但 `AgentEnginePort::health_check()` 仍应
「跑一次真实握手 + 超时 + 版本下限」，而不是 `which` 一下就算可用。

### 2.4 `worktree.rs` —— Phase 5 `GitWorktreeAdapter` + Phase 4 `WorktreeSnapshot`

2 142 行，是 mate 单体量最大也最独立的一块。

| 行 | 函数 | 用途 |
| -- | ---- | ---- |
| 257 | `prepare` | 建 worktree + 分支（含 base 解析、钩子目录隔离） |
| 386 | `commit_all` | 提交全部变更并产出补丁 |
| 521 | `remove` | 移除 worktree（不误删用户改动） |
| 564 | `cleanup` | 批量清理 + 保留 artifact |
| 662 | `save_uncommitted` | 保存未提交改动（对应 §10.2 的「未提交修改」证据） |
| 893 | `git_checked` | 统一的 git 调用封装（错误上下文完整） |
| 964 | `git_hardening_args` | 安全加固参数（禁 hooks、禁凭据交互） |
| 984 | `verify_worktree` | **校验 `.git` gitfile → gitdir → 反指**，防 worktree 指向越界 |
| 1183 | `count_commits` | 判断分支是否真有提交 |

取：`verify_worktree` 的完整校验链、`git_hardening_args`、`commit_all/cleanup` 的失败语义。
改：`case_id` → `task_id`，`stateDir/work/<case>` → `${data_dir}/worktrees/<task_id>`；
§10.2 要的「已跟踪未提交 + 未跟踪文件 + 相关文件内容摘要」需在 `verify_worktree` 之上新增
`git status --porcelain=v2 -z` 与逐文件摘要，mate 只做到「保存补丁」，没有做「快照比对」。

### 2.5 `util.rs` 的命令执行与租约 —— Phase 1/5/6 通用

`util.rs:378`（`run_command`：显式 `env` 全覆盖、`timeout`、stdin、
`read_bounded` 有界读取防 OOM）、`util.rs:140`（`terminate_tree`：整树终止）、
`util.rs:236`（`fence_attempt`：读 attempt lease 并 kill 上一轮残留 pid）、
`util.rs:281`（`read_bounded`）、`util.rs:58`（`apply_env`）。

取：`run_command` 整体 + `terminate_tree` + `fence_attempt` 的「上一轮必须可证明已隔离，
才允许启动新一轮」思路（对应 §12 启动对账的孤儿清理）。
改：去掉 case/散文相关 helper（`first_prose_paragraph`、`quote_untrusted` 等留给 Phase 5 记忆层判断）；
`fence_attempt` 的落点应是 `runtime/recovery.rs` 的孤儿子进程清理。

### 2.6 `store.rs` 的 WAL + 事务 + 预留语义 —— Phase 4 存储层

`store.rs:205`（`open`：`busy_timeout` → `journal_mode=WAL` → `foreign_keys=ON` → schema →
列迁移）、`store.rs:176`（`Reserve` 枚举）、`store.rs:243`（`reserve`）、
`store.rs:366`（`unfinished`）、`store.rs:524`（`commit_resolution`，多表同事务）。

`Reserve` 的语义几乎就是 nature 的 `operations` 账本雏形：

```rust
pub enum Reserve {
    Granted { attempt: u32 },   // 我拿到，副作用由我执行
    AlreadyDone,                // 别人做完了，重放会重复副作用
    InFlight,                   // 另一个 worker 持有未过期预留
    Exhausted { attempts: u32, last_error: Option<String> }, // 交人工
}
```

取：pragma 初始化顺序、`unfinished()` 作为启动对账入口、`commit_*` 把「状态 + 事件 + 审计」
压进一个事务的写法、`Reserve` 的语义分层。

**注意事项变了：nature 用 `sqlx`，不是 rusqlite。** mate 的 `Store` 是
`Mutex<Connection>` + 同步 API，代码不能直接搬，只能搬 SQL 与语义。逐项对照：

| mate（rusqlite） | nature（sqlx 0.9） | 说明 |
| --- | --- | --- |
| `struct Store { conn: Mutex<Connection> }` | `SqlitePool`（`Clone` + `Send` + `Sync`） | 连接池替代手工加锁 |
| `Connection::open(path)` | `SqliteConnectOptions::new().filename(path)` | 同上 |
| `pragma_update("journal_mode","WAL")` | `.journal_mode(SqliteJournalMode::Wal)` | **SQLx 默认不改 journal_mode，必须显式设置** |
| `conn.busy_timeout(5s)` | `.busy_timeout(Duration::from_secs(5))` | sqlx 默认已是 5 s，仍建议显式写出 |
| `pragma_update("foreign_keys","ON")` | `.foreign_keys(true)` | |
| `conn.transaction()`（DEFERRED） | `pool.begin_with("BEGIN IMMEDIATE")` | **关键差异**，见下 |
| `conn.execute_batch(SCHEMA)` | `sqlx::migrate!("./migrations").run(&pool)` | 禁止运行时探测加列 |
| `ensure_pending_action_columns`（运行时 `ALTER`） | 编号迁移脚本 | mate 这套是历史包袱，不要复刻 |
| `reserve()` 的 SQL | 原样可搬 | SQL 与 `Reserve` 枚举都与驱动无关 |
| `unfinished()` | 原样可搬 | 作为 `reconcile_on_startup` 入口 |
| `Mutex<Connection>` 的串行化 | `BEGIN IMMEDIATE` + `max_connections(2..4)` | SQLite 单写者，加连接数不会提写吞吐 |

**三个必须改的点：**

1. **`BEGIN IMMEDIATE`**：mate 全用默认 DEFERRED 事务；§9.3 的 `acquire_batch` 必须
   `pool.begin_with("BEGIN IMMEDIATE")`。`Pool::begin()` 发的是 `BEGIN`（DEFERRED），
   先读后写在并发下直接 `SQLITE_BUSY`，且 busy_timeout 不会等待（等待会死锁）。
2. **表结构全换**：`cases` / `pending_actions` → `tasks` / `task_events` / `outbox` /
   `operations` / `approvals` / `resource_locks` / `sandbox_tickets` / `idempotency_keys`。
3. **必须补 outbox**：mate 的「数据库是恢复唯一事实源」做得很好，但没有 outbox 概念，
   §11.3 的至少一次投递要新写（含 `event_id` 幂等消费）。

另外两条 sqlx 0.9 特有的坑，移植时会直接编译失败或静默降级：

- 所有 `sqlx::query*` 的 SQL 参数是 `impl SqlSafeStr`，只对 `&'static str` 生效；
  用 `format!` 拼出来的 `String` 必须显式 `AssertSqlSafe`，否则编译不过。
  这正好阻止了 mate 里那种按需拼 `WHERE` 子句的写法。
- `features = ["sqlite"]` 会连带开启 `sqlite-load-extension`（0.9 起为 `unsafe` API）、
  `sqlite-deserialize`、`sqlite-unlock-notify`。只想要 bundled SQLite 时用 `sqlite-bundled`。

### 2.7 `approvals.rs` 的批准身份与版本绑定 —— Phase 4 `ApprovalGate`

`approvals.rs:33`（`content_hash` = SHA-256 全量摘要）、`approvals.rs:41`
（`approval_token` = 前 12 位十六进制，供人抄写）、`approvals.rs:175`（`PendingAction`）、
`approvals.rs:46`（`MailboxError::{StaleApproval, StaleVersion, IllegalTransition, MissingEvidence}`）。

取：**「批准绑定内容 + 版本」的双校验**，以及把拒绝原因做成可匹配枚举而不是字符串
（正合 nature §4.5 的领域错误要求）。`approval_token` 的短哈希取舍理由（12 位够抄、够难猜）可直接用。
改：`args_hash` 必须换成 §10.5 的 Canonical JSON + SHA-256（mate 直接对字符串哈希，不满足要求）；
一次性票据的 `expires_at/consumed_at` 双条件消费要新写。

### 2.8 `kernel/` 的 Ports 纯度 —— Phase 0 `contracts/` 的写法参照

`kernel/contracts.rs`（`Storage` trait：纯领域签名，不出现 `Connection`/`Row`）、
`kernel/failure.rs`（拒绝码而非文案）、`kernel/rationale.rs`（code + values）、
`kernel/keys.rs`（内容派生稳定 ID）。

取：**这正是 §4.6 要求的 Ports 形态**——trait 里只有领域类型，实现放 `supervisor/storage.rs`
（文件存储）与 `store.rs`（SQLite），同一 kernel 跑内存/跑 SQLite 两套实现。
Phase 0 写 `contracts/ports.rs` 时可以直接照着这个形状来（签名纯度，不是代码）。
不取：具体聚合与词汇（`InboundEvent`/`Judgement`/`WorkItem`）与 nature 无关。

---

## 3. 逐文件映射

结论口径：**移植**=可搬运并小改；**改造**=逻辑可取、结构要重写；**参考**=只借思路；
**不适用**=与本项目无关。

### 3.1 引擎接入 `agent_cli/`

| mate 文件 | 行 | nature 落点（阶段） | 结论 | 说明 |
| --------- | -- | ------------------- | ---- | ---- |
| `app_server/process.rs` | 447 | `adapters/engines/acp/process.rs`（P1） | 移植 | 进程组终止 + 残留探测，见 §2.2 |
| `app_server/preflight.rs` | 522 | `adapters/engines/acp/health.rs`（P1） | 改造 | 探活思路，见 §2.3 |
| `app_server/tests.rs` | 821 | `adapters/engines/acp/tests/`（P1） | 改造 | shell 脚本假 server 夹具，直接用于秒退/超时/stderr 测试 |
| `app_server/mod.rs` | 987 | `adapters/engines/acp/`（P1） | 参考 | JSON-RPC 关联/一次性 slot/未知 id 丢弃；官方 SDK 多数已覆盖 |
| `app_server/protocol.rs` | 340 | — | 参考 | 手写协议类型；nature 禁止自实现协议，仅借「快照比对做版本门禁」思路 |
| `agent_cli/mod.rs` | 270 | `adapters/engines/registry.rs`（P1） | 改造 | `AgentRunner` trait + `from_settings()` ≈ `EngineRegistry` + 路由工厂 |
| `agent_cli/codex.rs` | 311 | `adapters/engines/acp/codex.rs`（P1） | 改造 | Codex CLI 参数/调用约定 |
| `agent_cli/claude.rs` | 226 | `adapters/engines/acp/claude.rs`（P1） | 改造 | 同上，Claude Code 约定 |
| `agent_cli/opencode.rs` | 243 | `adapters/engines/acp/opencode.rs`（P1） | 改造 | 同上 |

### 3.2 存储与状态 `store.rs` / `runtime_state.rs` / `approvals.rs`

| mate 文件 | 行 | nature 落点（阶段） | 结论 | 说明 |
| --------- | -- | ------------------- | ---- | ---- |
| `store.rs` | 1 256 | `adapters/storage/sqlite/`（P4） | 改造 | WAL/事务/预留语义可搬，API 必须从 rusqlite 重写为 sqlx；表结构与 outbox 必须重写，见 §2.6 |
| `runtime_state.rs` | 326 | `adapters/storage/fs.rs`（P4/P5） | 移植 | `atomic_write`（临时文件 + rename）、`fs2` 文件锁 `StateLock`、日志轮转 |
| `approvals.rs` | 668 | `domain/policy.rs` + `runtime/approval_gate.rs`（P4） | 改造 | 见 §2.7 |

### 3.3 工作区 `worktree.rs` / `util.rs`

| mate 文件 | 行 | nature 落点（阶段） | 结论 | 说明 |
| --------- | -- | ------------------- | ---- | ---- |
| `worktree.rs` | 2 142 | `adapters/sandbox/git_worktree.rs`（P5）+ `runtime/approval_gate.rs` 快照校验（P4） | 改造 | 见 §2.4 |
| `util.rs` | 1 138 | `adapters/sandbox/command.rs` + `runtime/recovery.rs`（P1/P5） | 改造 | 见 §2.5；散文 helper 无用 |

### 3.4 配置与启动 `config.rs` / `entrypoint.rs`

| mate 文件 | 行 | nature 落点（阶段） | 结论 | 说明 |
| --------- | -- | ------------------- | ---- | ---- |
| `config.rs` | 1 479 | `bootstrap/config.rs`（P0 骨架 + P1 填充） | 改造 | 环境白名单见 §2.1；`Settings` 分层 TOML 默认值 + 校验可借 |
| `entrypoint.rs` | 701 | `main.rs` + `bootstrap/`（P1） | 改造 | clap 子命令与启动顺序；业务子命令全部丢弃 |
| `main.rs` / `lib.rs` | 20 / 34 | `crates/nature-core/src/{main,lib}.rs` | 参考 | 仅作 crate 入口组织参考 |

### 3.5 领域模型（词汇不同，不可复用）

| mate 文件 | 行 | 结论 | 说明 |
| --------- | -- | ---- | ---- |
| `kernel/entities.rs` | 1 098 | 参考 | 聚合不变量写法；词汇（InboundEvent/WorkItem）无用 |
| `kernel/contracts.rs` | 327 | 参考 | **Ports 纯度范式**，见 §2.8 |
| `kernel/failure.rs` / `rationale.rs` / `keys.rs` | 93 / 156 / 63 | 参考 | 拒绝码、code+values、内容派生 ID |
| `kernel/pipeline.rs` / `ctx.rs` / `responses.rs` | 367 / 258 / 267 | 参考 | 按角色切分入口方法 + 依赖注入容器 |
| `kernel/ingress.rs` / `judgements.rs` / `workitems.rs` / `delegations.rs` / `mod.rs` / `tests.rs` | 3 500+ | 不适用 | 工单/评判领域 |
| `case.rs` | 1 041 | 参考 | 确定性状态机写法（§8 FSM 可对照其非法转换拒绝风格） |
| `casework.rs` / `intent.rs` / `app.rs` | 3 200+ | 不适用 | 业务编排 |
| `domain.rs` | 744 | 不适用 | casework 类型 |

### 3.6 外部通道与集成（全部不适用）

| mate 文件 | 行 | 结论 | 说明 |
| --------- | -- | ---- | ---- |
| `channels/github.rs` | 2 562 | 不适用 | GitHub App / 安装 token / PR 流程；nature 无此需求 |
| `channels/feishu.rs` | 1 087 | 不适用 | 飞书通道 |
| `channels/mod.rs` | 19 | 不适用 | 通道抽象 |
| `powercontext.rs` | 604 | 参考（P5） | 「记忆显式写入外部服务而非本地文件」的取舍，按 §13 改为本地 Markdown |
| `keynotes.rs` | 1 222 | 不适用 | 知识摘记 |
| `site.rs` | 372 | 不适用 | 静态站点渲染 |
| `run_result.rs` | 241 | 参考（P1） | 「只读阶段回散文、写入阶段回可解析结构」的结果分层 |
| `supervisor/*`（9 文件） | 6 800+ | 不适用 | 业务 Supervisor；仅 `storage.rs`（一记录一 JSON、digest 命名）与 `mailbox.rs`（先入队后发送）可作 P4 参考 |

---

## 4. 移植规则

1. **许可**：保留 `.rs` 文件头的 OceanBase / Apache-2.0 声明，在根 `NOTICE` 追加被移植文件清单，
   改造文件注明 `derived from Mate pc-mate/src/<path>`。
2. **不破坏阶段边界**：`reference/` 不参与编译；Phase 0 的范围就是骨架 + contracts + FSM +
   EffortRouter（已交付），Phase 1 起按规格 §16 追加双引擎与取消机制。本快照是「后续阶段的货源」，
   不是「提前开工的许可」。
3. **事务与异步边界**：`sqlx` 本身是异步的，不需要写线程或 `spawn_blocking`。真正的风险换成了三条：
   - 写事务一律 `pool.begin_with("BEGIN IMMEDIATE")`，不用 `pool.begin()`（DEFERRED）；
   - 连接数保持 2～4，不要指望加连接提高写吞吐（SQLite 单写者）；
   - `sqlx::query*` 的 SQL 必须是 `&'static str`，动态拼接要 `AssertSqlSafe` 并只用于标识符。
4. **依赖按阶段加**：`sqlx 0.9`（`sqlite-bundled`，P4）、`sha2 0.10`（P4）、
   `fs2 0.4`（P4 文件锁）、进程组信号（unix，P1）。进程组这一项本项目用的是 `rustix`
   而不是 mate 的 `libc`：`libc` 的调用需要 `unsafe`，而仓库禁止 `unsafe`，`rustix` 提供同样的
   集合与信号接口且是安全封装（见 `Cargo.toml` 注释）。Phase 0 一个都不加。
   `chrono` 原则上不需要：时间统一存整数 epoch 毫秒，`Canonical JSON` 也只接受整数时间。
5. **不离散复刻**：搬进来的每个文件都要在 `ARCHITECTURE.md` 里注明来源与改动点，
   否则下一轮 Review 无法区分「规格要求」与「mate 惯性」。

---

## 5. 规格已同步的口径

存储驱动最终定为 **`sqlx 0.9`**（2026-11-18 最新稳定版），[PROJECT_SPEC.md](PROJECT_SPEC.md) 对应条款：

- §4.5：错误模型点名不得暴露 `sqlx::Error` / `SqlitePool` / `Transaction`；
- §11.1：`SQLite WAL + sqlx`，含依赖声明、`SqliteConnectOptions` 完整配置、
  `BEGIN IMMEDIATE` 规则、迁移与 `SQLX_OFFLINE` 要求；
- §11.2：事务不变量补「带前置状态的条件更新 + 校验影响行数」与 `(task_id, seq)` 唯一索引，
  并要求 `seq` 在同一事务内取号、唯一索引冲突时回滚重试；
- §11.4：`operations` 表给出 `CHECK (status IN ...)` 与幂等键唯一索引；
- §11.5：`Pending → Executing` 给出条件更新代码；
- §9.3：`resource_locks` 表结构 + `acquire_batch` 骨架（含 `ON CONFLICT ... WHERE` 所有权保护）；
- §15.2 / §16 Phase 4：依赖改为 `sqlx 0.9 + SQLite`；
- §16 Phase 0 禁止清单：`rusqlite` → `sqlx`；
- §17.4：新增迁移幂等、`Conflict` 不透出 `SQLITE_BUSY`、`SQLX_OFFLINE` 三项验收。

---

## 6. 各阶段开工时的取货顺序

| 阶段 | 先取 | 再取 |
| ---- | ---- | ---- |
| P0 | `kernel/contracts.rs`（Ports 纯度范式） | `config.rs`（配置分层形状） |
| P1 | `app_server/process.rs`、`preflight.rs`、`tests.rs` | `config.rs` 环境白名单、`agent_cli/*` 适配器约定、`util.rs::run_command` |
| P2 | — | `kernel/keys.rs`（内容派生 ID，用于 token/幂等键） |
| P3 | `kernel/pipeline.rs`（角色化入口） | `supervisor/operator.rs`（队列 + 单并发执行） |
| P4 | `store.rs`、`runtime_state.rs`、`approvals.rs` | `util.rs::fence_attempt`（孤儿清理） |
| P5 | `worktree.rs` 全量 | `supervisor/storage.rs`（文件存储）、`powercontext.rs`（记忆写入取舍） |
| P6 | `util.rs::terminate_tree`、`process.rs::survivors` | `site.rs` 的 Axum 组织方式（若届时需要） |
