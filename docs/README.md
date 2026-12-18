# nature 文档

本目录是 nature 项目文档的默认存放位置。仓库根目录只保留两类文件：项目级元数据（README、许可证、
协作规则等）与**入口三件套**（`AGENTS.md`、`ARCHITECTURE.md`、`IMPLEMENTATION_PLAN.md`）——它们是
「改代码前必读」的一层，所以放在根目录而不是这里。

## 目录结构

```text
docs/
├── README.md        # 本索引
├── PROJECT_SPEC.md  # 项目规格：唯一需求事实源
├── DEPLOYMENT.md   # 部署、验证与回滚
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
5. [部署与回滚](DEPLOYMENT.md) —— 启动、健康检查、验证与回滚。
6. [RFC 流程](rfcs/README.md) —— 什么时候需要写 RFC、怎么写、怎么评审。

各阶段的验收证据（精确 SHA、PASS / FAIL / BLOCKED / NOT_RUN）记录在对应 GitHub Issue 的关闭评论中，
本目录不再保留阶段报告文件。

### Phase 0～17 历史验收快照索引

| Phase | 证据 Issue |
| --- | --- |
| 0 | [#243](https://github.com/dubbogo/nature/issues/243) |
| 1 | [#23](https://github.com/dubbogo/nature/issues/23) |
| 2 | [#30](https://github.com/dubbogo/nature/issues/30) |
| 3 | [#35](https://github.com/dubbogo/nature/issues/35) |
| 4 | [#50](https://github.com/dubbogo/nature/issues/50) |
| 5 | [#58](https://github.com/dubbogo/nature/issues/58) |
| 6 | [#74](https://github.com/dubbogo/nature/issues/74) |
| 7 | [#84](https://github.com/dubbogo/nature/issues/84) |
| 8 | [#108](https://github.com/dubbogo/nature/issues/108) |
| 9 | [#116](https://github.com/dubbogo/nature/issues/116) |
| 10 | [#128](https://github.com/dubbogo/nature/issues/128) |
| 11 | [#137](https://github.com/dubbogo/nature/issues/137) |
| 12 | [#155](https://github.com/dubbogo/nature/issues/155) |
| 13 | [#169](https://github.com/dubbogo/nature/issues/169) |
| 14 | [#175](https://github.com/dubbogo/nature/issues/175) |
| 15 | [#188](https://github.com/dubbogo/nature/issues/188) |
| 16 | [#200](https://github.com/dubbogo/nature/issues/200) |
| 17 | [#204](https://github.com/dubbogo/nature/issues/204) |

这些评论保存的是删除前报告的逐字快照；其中的仓库相对链接可能已失效，后续更正与当前状态仍以对应
Issue、PR 和 exact-Head CI 证据为准。

## 文档规则

- 权威顺序：规格是**需求**的权威来源；RFC 是**设计意图**的记录；源码是**已实现行为**的权威来源。三者不一致时按这个顺序判断。[IMPLEMENTATION_PLAN.md](../IMPLEMENTATION_PLAN.md) 不在这条链上——它是对规格阶段化之后的执行台账，只回答「做到哪一步、下一件事是什么」，与规格冲突一律以规格为准。
- 规格里的安全不变量（状态机、锁、审批票据、副作用账本、恢复规则）不得被文档或 RFC 静默改写；确需变更时，规格修订与实现改动放在同一个 PR 里。
- 本仓库是公开仓库，文档必须对外部读者可读：不写客户或合作方名称，不链需内网鉴权的文档，引用一律用公开 issue / PR / RFC / 上游文档。
- 代码示例必须与规格一致；规格改了要同步相关文档。
- 提交文档改动时同步更新本索引。
- 语言规则见 [AGENTS.md](../AGENTS.md)「语言规则」：代码注释、PR 标题与正文一律英文；README 与 RFC 中英文各一份并同步维护；其余文档以中文为主。
