---
title: "RFC 0126: Phase 11 — Retention Execution Outcome Boundary"
description: "RFC 定义 Phase 11 的可信宿主清除执行、稳定 attempt 绑定、脱敏结果记录与 fail-closed 未知结果语义；不引入执行器、存储 schema 或产品实现。"
---

简体中文 | [English](0126-phase11-retention-execution-outcome-boundary.en.md)

- Proposal Name: `phase11_retention_execution_outcome_boundary`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#133](https://github.com/dubbogo/nature/pull/133)

# Summary

Phase 11 定义 Phase 10 清除计划的宿主执行结果契约。可信宿主先认证并授权操作者，然后自主选择
具体目标、执行不可逆删除并核验结果；Runtime 只接受无凭据的 sanitized plan、稳定 attempt id、
sanitized target-selection digest、注入时钟时间和显式结果。契约强制 `Succeeded`、`Failed` 与
`Unknown` 三态语义：不确定或部分失败必须保持 `Unknown`，同一 attempt 不得触发第二次外部删除，
也不得自动重试或改写 Phase 8/9 的权威核验事实。

# Motivation

Phase 10 已交付 validated policy 与确定性 sanitized plan，但把目标选择、执行、结果核验和失败
升级明确留给可信宿主。Phase 10 收口报告因此将清除执行、失败注入、结果核验和外部删除标记为
`NOT_RUN`。如果没有执行结果契约，宿主实现可能把超时当成失败后重试不可逆删除，把部分成功当成
整体成功，或者用执行结果覆盖最小审查记录。

本提案不把 Runtime 变成执行器或合规引擎。它只固定跨边界的最小执行事实和 fail-closed 分类规则，
让宿主可以在自己的目标存储、授权模型和失败证据体系上实现清除，同时保留项目既有的“不确定副作用
禁止重放”不变量。

# Guide-level explanation

宿主先完成认证、授权和策略检查，再从自己的受控存储中选择具体载荷引用。宿主为一次执行生成稳定
attempt id，计算仅描述目标集合的脱敏 digest，并记录它绑定到哪一个 Phase 10 sanitized plan。随
后宿主执行删除并核验结果。

只有宿主确认全部目标都已清除时，结果才是 `Succeeded`。宿主确认执行未开始或明确失败时，结果是
`Failed`。崩溃、取消、超时、部分失败或无法证明最终状态时，结果必须是 `Unknown`。`Unknown` 不是
可重试信号；宿主必须保留失败证据并转人工处理。Runtime 不代表宿主发起删除、扫描目标或选择默认
保留策略。

# Reference-level explanation

## 信任边界

宿主拥有认证、授权、策略版本、目标选择、目标索引、凭据、执行、不可逆删除、结果核验、失败证据
和人工升级。Runtime 域只拥有 Phase 10 计划输入、执行结果的 Port 前校验与状态分类不变量。

执行契约载荷只包含：

- 宿主生成的稳定 attempt id；
- 已校验的 sanitized plan 及其确定性表示；
- 只描述目标集合形状的 sanitized target-selection digest；
- 来自注入时钟并可表示为 epoch 毫秒的时间；
- 显式的 `Succeeded`、`Failed` 或 `Unknown` 结果；
- 可选的非负 aggregate 计数，例如计划目标数、处理目标数或未确认目标数。

该载荷不得包含具体目标路径或 ID、凭据、Token、Session 记录、完整 Prompt、模型输出、证据正文、
未脱敏路径或未脱敏审查者身份。Phase 11 不新增存储 schema、迁移、Runtime 执行器、调度器、后台
任务、HTTP API、CLI、SDK、权限模型、外部副作用或部署能力。

## Attempt 绑定与幂等

attempt id 必须非空、非空白且有长度上限；宿主必须保证它在自己的执行记录范围内唯一。同一
attempt id 只能绑定同一 sanitized plan 确定性表示和同一 sanitized target-selection digest。
冲突绑定必须 typed 拒绝，不得回放首次结果，也不得触发新的外部删除。

宿主必须在任何不可逆删除之前原子创建 attempt reservation，并保证同一 attempt id 的并发首次
提交只有一个请求获得执行权。reservation 必须先于删除持久化；竞争失败者只能读取既有状态或
进入人工检查，不得执行删除。崩溃后无法证明删除未发生时必须保持 `Unknown`，禁止重新获取执行权。

重复提交同一 attempt 只能返回宿主已记录的结果或明确要求人工检查；契约禁止把它解释为再次执行。
宿主如果需要修改目标集合或清除计划，必须生成新 attempt 并重新走认证、授权与记录流程。

sanitized target-selection digest 是目标集合的脱敏承诺，不是目标索引。它必须基于宿主选定的
目标集合以确定方式生成；Runtime 不解析它，也不使用它定位数据。宿主必须能在自己的执行记录中把
digest 映射回受控目标描述，以便核验、审计和失败升级。

## 结果校验与最小事实

结果必须在进入结果边界前完成校验。attempt id 与 digest 的空值、空白、超界长度，非注入时钟
时间，不可表示 epoch 毫秒，负数计数或缺失结果都必须 typed 拒绝；缺失结果不得默认为成功，也不
得生成空成功记录。

执行结果不得改写 `operation_reviews` 的脱敏审查者、证据类型、摘要引用、核验结论或核验时间，
也不得改写 Operation Review、Task FSM、锁、票据或审批状态。`Succeeded` 与 `Failed` 表示宿主已
实际核验的事实；宿主必须保留 `Failed` 的失败证据供人工处理。`Unknown` 必须保持不确定，禁止
Runtime 或宿主自动化流程推断成败、自动重试或回放 `Unknown` Operation。

最小审查事实继续遵循 Phase 10：脱敏审查者身份、脱敏证据类型、证据摘要或引用标识、核验结论与
核验时间必须保留。清除执行记录可以补充执行维度信息，但不能覆盖或删除这些权威事实。

# Drawbacks

该契约把删除和结果核验留给宿主，因此不解决真实宿主的错误实现、目标遗漏或存储一致性缺陷。
它也不提供跨宿主的集中审计；宿主必须自行持久化 attempt、目标映射和失败证据。这个代价换取了
清晰的所有权边界，避免 Runtime 获得不可逆删除能力、目标索引或默认保留策略。

# Rationale and alternatives

- 让 Runtime 扫描账本并执行删除被否决：这会把授权、合规目标选择、不可逆副作用和失败恢复引入
  Runtime，并需要新的目标索引、调度器与存储 schema，超过当前已批准边界。
- 只允许 `Success` / `Failure` 两态被否决：超时、崩溃和部分失败无法安全归入两态，容易诱导自动
  重试不可逆删除。
- 复用通用外部副作用 Operation 状态机被否决：清除针对已核验 Operation 的宿主持有引用载荷，不能
  改写原 Operation 核验事实或把清除失败变成原副作用自动重放。

三态 `Unknown` 与宿主持有目标选择是能补齐 Phase 10 后续工作的最小契约，同时沿用 Phase 8～10
的 fail-closed 原则。

# Prior art

RFC 0093 定义 Operations Ledger 的人工核验与 fail-closed 收口；RFC 0100 把认证、授权与身份脱敏
固定在可信宿主；RFC 0125 定义 validated retention policy、确定性清除计划和最小审计保留。本提案
只补这三份契约明确留下的执行与结果核验边界。

# Unresolved questions

无。

# Future possibilities

若未来需要 Runtime 提供批量协调、默认保留策略、跨宿主审计导出或分布式执行对账，必须先通过新
RFC 定义目标模型、授权模型、批处理边界、崩溃恢复和不可逆删除护栏；不得隐式扩展本契约。
