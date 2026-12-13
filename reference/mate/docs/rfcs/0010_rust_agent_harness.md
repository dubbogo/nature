---
title: "RFC 0010: 基于 Codex App Server 的通用 Rust Agent Harness"
description: "Mate 的总体设计：Harness / Plugin / Application 分工、Profile + Bundle 组装、执行与恢复契约、一期范围与 P0-P3 路线图。"
---

- Proposal Name: `rust_agent_harness`
- Start Date: 2026-12-08
- RFC PR: [dubbogo/mate#10](https://github.com/dubbogo/mate/pull/10)

# Summary

以 Codex App Server 为首个 Agent Engine，建设可供多个应用复用的 Rust Agent Harness。Harness 提供执行生命周期、应用组装和基础设施边界；应用的 Supervisor 负责业务状态机与调度。长期目标是在不修改 Harness Core 的情况下，用 Profile 和 Bundle 组装不同应用，并通过独立适配层持续跟进 Codex 上游。

# Motivation

为多个 Agent 应用提供可验证、可复用的执行与基础设施能力，避免每个应用重复解决进程、Workspace、事件、审批、恢复与凭据边界问题。一期以 Mate 的真实链路和失败场景验证抽象，而不是预先造一个缺少消费者的通用框架。

一期只支持**个人终端**与**单组织内部服务**。插件和配置由用户或组织可信维护者提供；进程内插件视为可信代码。云端多租户、互不信任的插件、租户级资源与数据隔离不属于一期承诺。

# Guide-level explanation

架构分四层，表达职责而非强制的 crate 划分：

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

核心概念：

- **Plugin**：提供已实现的能力，首期为可信维护者编译发布的进程内 Rust 插件，与宿主共享进程权限。
- **Bundle**：将相关插件与配置组合成可复用的声明式分组，首期无需独立运行时。
- **Profile**：选择 Bundle、Agent、Skill、MCP 与策略，描述一个应用的运行配置。
- **Supervisor**：留在应用层，负责 Mate 的 Case、Assignment、业务审批、对外动作与业务调度。

Harness 对外维护自己的业务关联标识，不把 Codex 内部 Rust 类型作为应用或插件 API。Task、Agent、Session、Execution 与 Workspace 的关系必须显式记录；Codex Thread 是 Engine 的会话载体，与业务 Task 或 Harness Session 不要求一一对应。

# Reference-level explanation

## 五条设计坚持

1. **App Server 优先**：通过公开协议复用 Codex 执行能力，不以长期维护 Codex Fork 为主线。能力缺失时先记录缺口和替代方案，再评估复用 Core 的收益与上游维护成本。
2. **Harness / Plugin / Application 分工**：Harness 管通用运行能力，Plugin 提供能力，Application 拥有业务规则与状态机。
3. **Profile + Bundle 组装应用**：Profile 描述应用配置，Bundle 组织相关能力；首期可用声明式配置分组，不预设独立 Bundle Runtime。
4. **从真实应用验证抽象**：先接入 Mate 真实链路与失败场景，再固化通用接口；不为假定的第二引擎提前冻结接口。
5. **安全与恢复以实际强制点为准**：Prompt、manifest、Git worktree 或单独进程都不是完整安全边界。

## Engine 接入与执行契约

- 第一阶段实现实验性 Codex App Server Adapter，以 `codex exec` 作为对照；后续仅在满足恢复、权限与副作用契约时将其作为可控备选。
- 固定待测 Codex 版本、协议及受控 `CODEX_HOME`，验证初始化、Thread、Turn、结构化结果、事件、取消、审批与 MCP；每项记录版本、配置、实测结果、限制与替代方案。
- Adapter 负责进程与连接、协议请求响应、Thread / Turn 映射、服务端请求处理、事件转换与错误分类。
- 运行模式由调用方显式选择（个人交互式终端 / 单组织无人值守 / 单组织有人值守），不能从部署位置推断审批策略。个人终端可以透传协议支持的审批、用户输入和 MCP elicitation，并提供经验证的 `interrupt` 与必要的 `steer`；无人值守下无授权或无处理者的请求必须按固定版本协议明确拒绝、取消或安全失败并超时，不得无限等待；有人值守服务必须定义处理者离线、超时和跨重启恢复语义。
- 事件契约须定义订阅与启动时序、最终结果获取、完整性与顺序及去重重放的实际保证、慢消费者与断连及进程退出的行为。
- Codex 是首个验证的 Engine。应用区分必需能力与允许替代的能力；缺少必需能力时明确拒绝或选择已验证的其他路径，不静默降级权限、审批或结果语义。先形成能力清单和消费者需求，再决定是否需要通用能力发现接口。
- 回退与兼容：只有能证明新尝试尚未产生影响，或业务契约已保证操作安全时才可自动回退；结果未知进入 `unknown`，对账后再决定。切换前核对 sandbox、审批、工具、配置与输出语义。

## 状态、恢复与 Workspace

| 事实 | 权威 owner |
| --- | --- |
| Case、Assignment、业务进度、业务动作 | Application / Mate Supervisor |
| 执行尝试、资源关联、恢复元数据 | Harness 或应用明确指定的执行管理者 |
| Codex Thread 历史与 Engine 内部状态 | Codex |
| Workspace 与旧执行资源占用 | 明确指定的 Workspace / 执行管理者 |

每项事实只有一个权威 owner。状态可位于同一或不同存储，关键是所有权、事务边界、对账与恢复契约明确。持久化方案由实际需要决定，不预设已有存储。

旧执行无法证明已隔离时，不启动写入同一 Workspace 的替代尝试。Thread 恢复不能替代业务状态恢复。对外写入结果未知时进入 `unknown`，由明确负责人或对账流程处理，不自动重发；不假定所有外部 API 支持恰好一次执行。

Workspace 是具有 owner 与生命周期的资源。一期将「一个可写尝试对应一个 stdio App Server 进程」作为保守验证候选，并验证进程组 lease、环境变量白名单和受控配置；该候选不自动证明安全隔离。

## 插件、Profile 与 Bundle

manifest 是能力与配置声明，不是安全隔离或权限强制机制。首期进程内 Rust 插件由可信维护者编译发布，与宿主共享进程权限；动态加载、不可信插件与独立 ABI 不属于一期。Hook、Event、Service 与 Capability 各有真实用途与清晰语义，避免同一扩展点多套机制。

首期发行在两种静态方案中按交付需求选择：Harness 作为 Rust 库由每个应用编译自己的二进制；或统一二进制预编译插件后由 Profile 在运行时启用配置。两者都允许运行时选择配置，但不能仅通过安装 Profile 给已有二进制加入未编译的 Rust 代码；首期不承诺运行期安装新的进程内 Rust 插件。

## 工具、权限、Skill 与 MCP

为每条调用路径明确执行者、凭据持有者、可见工具、强制策略位置与绕过路径。Harness 只对其实际控制的执行或资源访问路径作强制承诺；无法保证的约束应拒绝该配置或缩小承诺。配置和凭据经明确的执行上下文或凭据提供边界获取，避免隐式全局唯一凭据；敏感信息不得进入日志与事件。

按实际行为分类工具副作用：只读查询按授权暴露；测试、Shell 和工作区操作可能写文件或访问网络，须按 sandbox、Workspace 与网络策略控制。Mate 一期不将发评论、开 PR、合并等外部写操作注册为 Agent 工具：Agent 产出 Proposal，应用 Controller 校验目标、内容与业务版本，按策略审批、记录后执行；结果未知进入 `unknown` 并对账。

其他应用可以定义不同的外部写策略，但必须具备可验证的强制点，并处理授权、重复执行和结果不明；工具注册本身不构成授权。固定版本的结构化输出可用于承载 Proposal，但不能替代业务校验或幂等契约。

P0 验证 Local MCP Bridge，覆盖并发身份关联、取消、超时、Bridge 退出、工具 schema 与凭据管理，并记录哪些内置工具或直接连接服务不经过 Bridge。Skill 优先复用固定版本 App Server 机制，避免 Harness 与 Engine 重复注入；上下文注入须定义触发时机、授权、内容范围、去重与失败语义。

## 可观测性

从 P0 起关联 Task、Session、Execution、Workspace 与 Engine 事件，记录关键状态转换与失败原因；在支持的边界增加 Trace、Metrics 与结构化日志。观测粒度以固定版本实际暴露的事件与 Harness 实际控制的调用为上限，不假定能获得每次 LLM、内置工具与 MCP 的完整内部 span。日志、事件与 Trace 按需采集、控制基数并排除凭据与敏感内容。

## 面向未来多租户的演进边界

一期遵守五项约束：明确资源归属与授权主体；在资源访问边界检查权限；隔离配置与凭据获取方式；为资源和记录保留可追溯关联；不把进程或 worktree 当作租户安全边界。这些约束服务于个人终端与单组织部署的资源管理和可维护性，**不构成多租户安全保证**。

资源归属与负责维护事实的权威 owner 是不同概念。个人终端可使用本地部署主体，内部服务使用部署已有的组织或服务主体；不能仅凭资源 ID 授权访问，也不应将某个用户或组织硬编码为 Harness 的全局唯一主体。进程内插件仍拥有宿主进程可访问的权限，执行上下文封装本身不能阻止其读取其他可访问的凭据。

未来启动多租户计划时需补充身份与授权、数据与既有记录、凭据与执行隔离、共享组件和插件、资源与运营、部署与扩展的设计与验证。

多租户计划启动时再结合隔离目标、负载与成本研究预热池、跨机调度及其他产品的实现与取舍；这些是待评估选项，不预设为必需架构。多租户特有的沙箱逃逸威胁建模、隔离技术和竞品调研也留待该阶段开展；一期仍须验证个人终端和单组织内部服务实际承诺的沙箱、凭据、工具和外发边界。

# Phase 0 acceptance and decision gate

P0 实现实验性 Codex App Server Adapter，使用固定 Codex 版本和受控配置执行真实应用场景，并与 `codex exec` 使用相同 case 对照。验收至少覆盖：

1. Thread / Turn、结构化结果、事件关联、取消和最终结果，并记录事件交付限制。
2. 个人交互终端的请求往返、审批处理、取消、`interrupt` 和必要的 `steer`。
3. 无人值守服务对无处理者请求的拒绝、超时和取消，以及有人值守服务的审批 owner 和恢复语义。
4. 控制器或 App Server 中断、旧执行 fencing、Workspace 清理和恢复；不能确认旧执行已隔离时，不启动同一 Workspace 的可写替代尝试。
5. 外部写入发送前后崩溃、结果未知与对账；不得因回退或恢复盲目重复外发。
6. 一个经过 Local MCP Bridge 的真实业务工具，验证授权拒绝、并发关联、取消、超时和不经过 Bridge 的路径。
7. 资源归属、访问授权、配置和凭据传递；不能因仅知道资源 ID 而绕过一期授权，且结果不作为多租户隔离证明。
8. App Server 与 `codex exec` 对照路径的可靠性、必要功能、资源、运维和维护收益，并记录哪些收益已证明、哪些仍未知。

**Go / No-Go：**安全配置、无人值守失败处理、旧执行 fencing、外部写入 `unknown` 对账及个人终端必要交互，必须满足其声明的契约。任一必要条件未满足时，不进入依赖该能力的平台实施阶段，记录缺口，并仅在对照路径经过验证时将其作为备选。P0 同时决定 Harness 的实际厚度：轻量 runner/runtime 足够时从轻量方案推进；Profile / Bundle 及其他平台能力按真实组装需求逐步建设。可比较改进 App Server 接入、使用经验证的 `codex exec` 路径及有限 Core 复用的成本，不把缺口直接当作 Fork 的理由。

## 后续阶段

- **P1：**根据 P0 结果提炼执行和状态契约、Workspace 管理、最小 Adapter 接口、Profile / Bundle 配置及 Mate 应用入口，保留业务控制器的外发和恢复边界。
- **P2：**以真实应用和消费者需求为依据扩展插件生命周期、工具与 MCP、Skill 配置、策略和观测；独立运行时、复杂依赖解析与跨引擎抽象分别评估收益和成本。
- **P3：**建立固定版本与候选版本的兼容性测试、真实应用回归、资源和安全验证、文档及发布流程。多租户仍需单独设计与验收。

# Drawbacks

- App Server 优先意味着能力受上游协议与版本约束，需要持续投入固定版本实测与适配层维护。
- 首期不预先冻结跨引擎通用抽象或独立插件运行时；实际消费者需要这些能力时，可能需要付出额外抽象成本。
- 一个可写尝试对应一个进程的候选方案在工具可见性、资源消耗与并发上需要实测权衡，可能推高运维成本。
- 同时支持交互式终端和无人值守服务会增加审批、超时和恢复契约的测试矩阵；未声明的运行模式不视为得到支持。

# Rationale and alternatives

- **不维护 Codex Fork**：Fork 会带来长期上游合并成本；用公开协议 + Adapter 跟进，把兼容性结论绑定到具体版本与平台。
- **Profile + Bundle 而不是只有 Plugin**：只有 Plugin 无法把多个能力组装成独立应用；Profile 将 Bundle、Agent、Skill、MCP 和策略组成运行配置，才能达到完整应用形态。
- **Supervisor 留在应用层**：Harness 不接管 Case 状态机与业务调度，只提供 Agent、Session、Workspace、Tool 与 Event 基础能力，避免通用层侵入业务规则。
- **不先拆十几个 crate**：先做 P0 验证 App Server 能力边界，再以最小 Mate Bundle 跑通完整链路，逐步抽象，避免无真实应用验证的庞大框架。
- **不自动回退重跑**：回退与重放可能造成重复外部写入或重复计费；结果未知进入 `unknown` 并对账。
- **外部写入不直接注册为 Agent 工具**：Mate 的 Proposal / Controller 边界保留业务校验、审批和结果对账；其他应用可以采用不同策略，但必须声明并强制其副作用契约。

# Prior art

- Codex App Server 提供首个待验证的执行协议；`codex exec` 作为 P0 对照。

# Unresolved questions

- 执行接口如何表达跨重启审批、steer 与能力差异，需按真实场景验证。
- Local MCP Bridge 的实际授权收口范围，以及哪些调用不经过 Bridge，需 P0 实测记录。
- 事件完整性、顺序、去重与重放的实际保证，取决于固定版本协议与实现缓冲/注册语义。
- 独立进程方案的平台清理行为、资源成本与可行替代方案，需在支持的平台分别验证。
- 个人终端所需的 Engine 请求透传、`steer` 和 `interrupt` 能力，需与无人值守服务分别验证。
- P0 之后是轻量 runner/runtime 还是更厚的 Harness，取决于真实 case 的收益和实际组装需求。

# Future possibilities

- 按真实需求评估独立 Bundle Runtime、复杂依赖解析与稳定通用插件协议；第二个消费者是重要证据，但不是配置组装的硬前置条件。
- 明确多租户目标后，设计租户身份、数据隔离、凭据隔离、共享组件与资源运营，并按威胁模型验证隔离级别。
- 多租户阶段调研预热池、跨机调度、沙箱逃逸防护和竞品实现，再决定是否采用。
- 按真实需求扩展插件生命周期、策略、可观测性与兼容性检查；建立固定版本与候选版本的兼容性测试与发布流程。
