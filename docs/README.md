# nature 文档

本目录是 nature 项目文档的默认存放位置。仓库根目录只保留两类文件：项目级元数据（README、许可证、
协作规则等）与**入口三件套**（`AGENTS.md`、`ARCHITECTURE.md`、`IMPLEMENTATION_PLAN.md`）——它们是
「改代码前必读」的一层，所以放在根目录而不是这里。

## 目录结构

```text
docs/
├── README.md        # 本索引
├── PROJECT_SPEC.md  # 项目规格：唯一需求事实源
├── PHASE0_REPORT.md # Phase 0 交付报告（§18.4）
├── PHASE1_REPORT.md # Phase 1 收口报告
├── PHASE2_REPORT.md # Phase 2 收口报告
├── PHASE3_REPORT.md # Phase 3 收口报告
├── PHASE4_REPORT.md # Phase 4 收口报告
├── PHASE5_REPORT.md # Phase 5 收口报告
├── PHASE6_REPORT.md # Phase 6 收口报告
├── PHASE7_REPORT.md # Phase 7 收口报告
├── DEPLOYMENT.md   # 部署、验证与回滚
├── MATE_REUSE.md    # 外部实现（reference/mate）的移植结论与落点
├── MIGRATION.md     # 快照迁入记录：来源、范围、排除项、许可与复核
└── rfcs/            # 重大设计提案（Request for Comments）
    ├── README.md        # RFC 流程与规则
    ├── README.en.md     # 同上，英文版
    ├── 0000_example.md  # RFC 模板（中文）
    ├── 0000_example.en.md  # RFC 模板（英文）
    ├── 0012-dual-engine.md     # Phase 1 双引擎适配器（中文）
    └── 0012-dual-engine.en.md  # 同上，英文版
```

RFC 编号与提交它的 PR 编号一致（[`0012`](https://github.com/dubbogo/nature/pull/12) 为 Phase 1
双引擎设计的提案）。

仓库根目录另有 `README.md`（中文）与 `README.en.md`（英文），两份同步维护；以及入口三件套
`AGENTS.md`、`ARCHITECTURE.md`、`IMPLEMENTATION_PLAN.md`——它们刻意放在根目录，本索引只做链接
与职责说明，不再复制其内容。

## 阅读顺序

1. [项目规格](PROJECT_SPEC.md) —— 目标、架构、状态机、锁、审批、账本、恢复语义、阶段计划。**改代码前必读，也是唯一需求事实源。**
2. [仓库协作规则](../AGENTS.md) —— 依赖方向、阶段门禁、验收命令、提交与评审要求。
3. [架构](../ARCHITECTURE.md) —— 代码怎么分层、边界怎么被门禁强制（不含需求定义）。
4. [实施计划](../IMPLEMENTATION_PLAN.md) —— 每个 Phase 的交付物状态、落点与验收重点。它是**执行台账**，不是需求来源；与规格冲突时以规格为准。
5. [Phase 0 交付报告](PHASE0_REPORT.md) —— 已交付内容、接口、状态机与验收结果，以及尚未实现项。
6. [Phase 1 收口报告](PHASE1_REPORT.md) —— 双引擎、取消传播、验收矩阵与真实 Engine/供应商边界。
7. [Phase 2 收口报告](PHASE2_REPORT.md) —— MCP 授权、Scoped Token 生命周期与验收边界。
8. [Phase 3 收口报告](PHASE3_REPORT.md) —— 双 Lane、调度与验收边界。
9. [Phase 4 收口报告](PHASE4_REPORT.md) —— 持久化与安全恢复。
10. [Phase 5 收口报告](PHASE5_REPORT.md) —— Context、Memory 与 Worktree。
11. [Phase 6 收口报告](PHASE6_REPORT.md) —— 服务化与 Sandbox。
12. [Phase 7 收口报告](PHASE7_REPORT.md) —— 部署、观测与发布准备。
13. [部署与回滚](DEPLOYMENT.md) —— 启动、健康检查、验证与回滚。
14. [外部实现移植指南](MATE_REUSE.md) —— 哪些 mate 代码可搬、搬到哪个模块、属于哪个 Phase。
15. [快照迁入记录](MIGRATION.md) —— `reference/mate/` 从哪来、包含什么、如何复核。
16. [RFC 流程](rfcs/README.md) —— 什么时候需要写 RFC、怎么写、怎么评审。

## 文档规则

- 权威顺序：规格是**需求**的权威来源；RFC 是**设计意图**的记录；源码是**已实现行为**的权威来源。三者不一致时按这个顺序判断。[IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md) 不在这条链上——它是对规格阶段化之后的执行台账，只回答「做到哪一步、下一件事是什么」，与规格冲突一律以规格为准。
- 规格里的安全不变量（状态机、锁、审批票据、副作用账本、恢复规则）不得被文档或 RFC 静默改写；确需变更时，规格修订与实现改动放在同一个 PR 里。
- 本仓库是公开仓库，文档必须对外部读者可读：不写客户或合作方名称，不链需内网鉴权的文档，引用一律用公开 issue / PR / RFC / 上游文档。
- 代码示例必须与规格一致；规格章节编号变动时，同步更新 [MATE_REUSE.md](MATE_REUSE.md) 里的交叉引用。
- 提交文档改动时同步更新本索引。
- 语言规则见 [AGENTS.md](../AGENTS.md)「语言规则」：代码注释、PR 标题与正文一律英文；README 与 RFC 中英文各一份并同步维护；其余文档以中文为主。

## 关于 `reference/mate/`

`reference/mate/` 是外部项目的只读快照，**不是** nature 的文档。它自带 `docs/`、`.github/`、`AGENTS.md` 等文件，那些都属于快照内容，描述的是另一个项目，不要照它们的结构或规则修改本仓库。

需要查阅快照里的设计文档时，直接读 `reference/mate/docs/rfcs/`：

- `0010_rust_agent_harness.md` —— 上游的 Harness 分层与边界取舍，可作为对照阅读。
- `19-codex-app-server-adapter.md` —— 上游的 App Server 子进程适配层设计（进程组围栏、协议指纹预检），与 nature 的 ACP Engine 安全要求（规格 §5）相关。
