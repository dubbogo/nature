# Mate

> 基于 Codex App Server 的通用 **Rust Agent Harness**，并以真实应用验证其能力。

Mate 是独立的 Rust Agent Harness，提供执行生命周期、应用组装和基础设施边界。应用拥有自己的业务 Supervisor。

## 结论先行

- **Codex App Server 优先**：通过公开协议复用 Codex 执行能力，不以长期维护 Codex Fork 为主线。
- **Harness / Plugin / Application 分工**：Harness 管通用运行能力，Plugin 提供能力，Application 拥有业务规则与状态机。
- **Profile + Bundle 组装应用**：Profile 描述运行配置，Bundle 组织可复用能力分组。
- **从真实应用验证抽象**：先跑通 Mate 真实链路与失败场景，再固化通用接口。
- **安全与恢复以实际强制点为准**：Prompt、manifest、Git worktree 和单独进程都不是完整安全边界。

## 架构

```
Application: Mate / 其他 Agent 应用
  └─ Supervisor、业务状态、对外动作与审批
        │
Application Assembly: Profile + Bundle
  └─ 选择已提供的插件、Agent、Skill、MCP 与策略配置
        │
Harness: 执行生命周期、Workspace、事件、策略、观测
  ├─ Plugin / Tool 集成边界
  └─ Engine Adapter
        │
Codex App Server: Thread、Turn、工具和执行环境
```

该图表达职责，不要求首期按层拆成独立 crate。先在真实调用链中建立边界，再按稳定性与维护成本拆分。Harness 对外维护自己的业务关联标识，不把 Codex 内部 Rust 类型作为应用或插件 API；Codex Thread 是 Engine 的会话载体，与业务 Task / Harness Session 不要求一一对应。

## 仓库结构

```
mate/
├── Cargo.toml            # 工作区根：members = ["pc-mate"]、resolver = "2"
├── Cargo.lock            # 工作区唯一锁文件（沿用迁入时的解析结果）
├── rust-toolchain.toml   # 固定工具链 1.95.0（rustfmt / clippy）
├── NOTICE                # 上游代码归属与许可
├── pc-mate/              # 迁入的应用 crate（bin `pc-mate`，lib `pc_mate`）
└── docs/                 # 文档：RFC、迁入记录
```

`pc-mate/` 是 P0 的验证载体，不是本仓库原创实现：迁入只做搬移，不改业务逻辑、包名与依赖。

常用命令（根目录执行）：`cargo build --locked`、`cargo test --locked`、`cargo fmt --all --check`、`cargo clippy --all-targets --locked -- -D warnings`。

## 核心概念

| 概念 | 职责 |
| --- | --- |
| Harness | 执行生命周期、Workspace、事件、策略、可观测性；提供 Plugin / Tool 集成边界与 Engine Adapter |
| Engine Adapter | 进程与连接、协议请求响应、Thread / Turn 映射、服务端请求处理、事件转换、错误分类 |
| Plugin | 提供已实现的能力；首期为可信维护者编译发布的进程内 Rust 插件，与宿主共享进程权限 |
| Bundle | 将相关插件与配置组合成可复用的声明式分组，首期无需独立运行时 |
| Profile | 选择 Bundle、Agent、Skill、MCP 与策略，描述一个应用的运行配置 |
| Supervisor | 留在应用层，负责 Mate 的 Case、Assignment、业务审批、对外动作与业务调度 |

manifest 是能力与配置声明，不是安全隔离或权限强制机制。首期发行采用静态方案：Harness 作为 Rust 库由应用编译进自己的二进制，或统一二进制预编译插件后由 Profile 在运行时启用配置；**不承诺运行期安装新的进程内 Rust 插件**。

## 一期范围

支持两类部署：**个人终端**与**单组织内部服务**（可无人值守，也可由受控 UI / 操作人员应答）。调用方显式选择运行模式及可用应答方，不能仅从部署位置推断审批策略。

明确不属于一期承诺：

- 云端多租户、互不信任的插件、租户级资源与数据隔离；
- 动态加载 Rust 代码、独立插件 ABI、独立 Bundle Runtime；
- 把发评论、开 PR、合并等外部写操作直接注册为 Agent 工具（Agent 产出 Proposal，由应用 Controller 校验、审批、执行）。

一期仍遵守资源归属、配置与凭据传递、访问边界等约束，但这些约束本身不构成多租户安全保证。

## 状态、恢复与 Workspace

| 事实 | 权威 owner |
| --- | --- |
| Case、Assignment、业务进度、业务动作 | Application / Mate Supervisor |
| 执行尝试、资源关联、恢复元数据 | Harness 或应用明确指定的执行管理者 |
| Codex Thread 历史与 Engine 内部状态 | Codex |
| Workspace 与旧执行的资源占用 | 明确指定的 Workspace / 执行管理者 |

每项事实只有一个权威 owner。旧尝试无法证明已隔离时，不启动写入同一 Workspace 的替代尝试；Codex Thread 恢复不能替代业务状态恢复；对外写入结果未知时进入 `unknown`，由对账流程处理，不自动重发。持久化方式由实际状态所有权和恢复契约决定。

Workspace 是具有 owner 和生命周期的资源。一期将「一个可写尝试对应一个 stdio App Server 进程」作为保守验证候选，并使用进程组 lease、环境变量白名单与受控配置；该候选不自动证明安全隔离。

## 工具、MCP 与可观测性

- 为每条调用路径明确执行者、凭据持有者、可见工具、强制策略位置与绕过路径；按实际行为和强制边界分类，不以工具名称推断安全性。
- P0 验证 **Local MCP Bridge**：经 Bridge 的业务工具在调用前进行授权、参数处理和任务关联，覆盖并发身份关联、取消、超时、Bridge 退出与工具 schema。
- Skill 优先复用固定版本 App Server 机制，避免 Harness 与 Engine 重复注入。

- 从 P0 起关联 Task / Session / Execution / Workspace 与 Engine 事件，记录关键状态转换与失败原因；不假定能获得每次 LLM、内置工具与 MCP 的完整内部 span。

## 路线图

| 阶段 | 目标 |
| --- | --- |
| **P0** | 实现实验性 Codex App Server Adapter；固定 Codex 版本与受控 `CODEX_HOME`，用真实 Mate case 与 `codex exec` 对照；覆盖 Thread / Turn、结构化结果、事件、取消、服务端请求、fencing、Workspace 清理、`unknown` 对账、Local MCP Bridge、个人终端交互；产出 Go / No-Go 决策 |
| **P1** | 基于 P0 结果定义执行与状态契约、Workspace 管理、最小 Adapter 接口、Profile / Bundle 配置与 Mate 应用入口 |
| **P2** | 按真实需求演进插件生命周期、工具与 MCP 管理、Skill 配置、策略、可观测性与兼容性检查 |
| **P3** | 固定版本与候选版本兼容性测试、真实应用回归、资源与安全验证、文档与可支持的发布流程 |

通用层厚度由 P0 决定：轻量 runner / runtime 足够时从轻量方案推进，不为假定的第二引擎提前冻结接口。关键缺口先比较改进 App Server 接入、采用经验证的 `codex exec` 路径与有限 Core 复用的成本，不把缺口直接当作 Fork 的理由。

## 当前状态

本仓库目前是依据上述设计方案建立的**文档与项目骨架**，外加一个可构建、可测试的应用 crate：

- 根目录已有 Cargo 工作区，唯一成员是 `pc-mate`——从上游项目逐字节迁入的应用 crate（Apache-2.0，保留原版权头），作为 P0 的验证载体。它不是本仓库原创实现，也不代表设计方案已实现；来源与差异白名单见 [docs/MIGRATION.md](docs/MIGRATION.md)。
- CI 基线已建立：PR 在 `ubuntu-latest` 上运行 `fmt`、`clippy`、`test` 三个检查，固定 Rust `1.95.0`；`macos-latest` 仅通过 `workflow_dispatch` 手动运行。绿色 CI 只证明这些本地命令通过，不代表真实 Engine 或真实宿主已验证。
- Codex App Server 的 stdio 传输层以实验性模块存在于 `pc-mate/src/agent_cli/app_server/`：协议指纹预检、有界事件交付、进程组围栏、无人值守请求 fail-closed。它**尚未接入 `AgentRunner`**，CLI 走的仍是 `codex exec`，详见 [RFC 19](docs/rfcs/19-codex-app-server-adapter.md)。
- Harness Core、Mate Bundle 尚未落地；拆分 crate、冻结 Adapter 接口这类动作排在 P0 结论之后。

请以设计方案与路线图为准，不要把本文表述为已实现能力。

## 文档

项目文档统一放在 [`docs/`](docs/README.md)，重大设计走 RFC 流程；**添加新功能前必须先有 RFC 设计并通过评审**。

- [文档索引](docs/README.md) · [RFC 流程](docs/rfcs/README.md) · [RFC 模板](docs/rfcs/0000_example.md) · [RFC 0010 · Rust Agent Harness 总体设计](docs/rfcs/0010_rust_agent_harness.md)
- [上游代码迁入记录](docs/MIGRATION.md)：`pc-mate/` 的来源仓库、提交 SHA、迁入方式与差异白名单
- [协作规则 AGENTS.md](AGENTS.md)（单一事实源，含架构约束、先 RFC 后实现、公开内容与安全规则）· [CLAUDE.md 导入](CLAUDE.md) · [评审规则 REVIEW.md](REVIEW.md)
- [贡献指南](CONTRIBUTING.md) · [行为准则](CODE_OF_CONDUCT.md) · [安全策略](SECURITY.md) · [变更日志](CHANGELOG.md)


## 许可证

本项目采用 [Apache License, Version 2.0](LICENSE)。

版权声明见 [LICENSE](LICENSE)。
