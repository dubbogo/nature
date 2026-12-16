---
title: "RFC 0100: Phase 9 — Operation Review 可信宿主边界"
description: "RFC 定义 Phase 9 的可信宿主接入：审查者身份边界、输入校验、幂等拒绝语义，以及与 Phase 8 原子核验的衔接。"
---

简体中文 | [English](0100-phase9-operation-review-host-boundary.en.md)

- Proposal Name: `phase9_operation_review_host_boundary`
- Start Date: 2026-12-16
- RFC PR: [dubbogo/nature#111](https://github.com/dubbogo/nature/pull/111)

# Summary

Phase 9 为已交付的 Operation Review Repository 定义「可信宿主边界」：宿主必须先认证操作者、
把可审计身份脱敏为固定字段的域值、完成 Port 前输入校验，再调用原子核验事务。Phase 9 只定义
契约与验收边界，不在本契约 PR 中实现产品代码；它不新增 HTTP API、CLI 或 SDK。

# Motivation

Phase 8 交付了 `OperationReviewRepository` 和一个 `BEGIN IMMEDIATE` 事务内的核验写入、Task
收口、审计事件与资源清理，但把「谁可以提交核验、输入怎样才算完整」留给了宿主集成。若可信边界
只依赖 Adapter 的最终拒绝，身份脱敏、错误可读性和失败归因会在不同宿主间漂移。Phase 9 把这些
前置规则固定为契约，让宿主集成可以一致地复用 Phase 8 的事务、审计和清理语义。

# Guide-level explanation

可信宿主在调用 Port 前必须完成以下三件事：

1. 用宿主自身认证机制确定操作者，并授权其提交对应 Operation 的核验。
2. 把稳定用户标识、显示名和可验证角色归约为受控身份字符串；这不是身份认证本身。
3. 校验 `review_id`、`operation_id`、`task_id`、核验结论、证据类型、证据引用、审查者身份和
   `reviewed_at_millis` 的字段形状与非空约束。

宿主不得向 Port 传递原始凭据、Token、Session 记录、完整 Prompt、模型输出、外部响应或未脱敏的
系统路径。`OperationReviewRequest` 是跨边界的最小输入；超出该请求的认证上下文必须留在宿主内。

成功与失败是可观察结果，而不是隐式重试信号。Port 返回 `Ok(())` 时表示事务已提交。拒绝分为两类：
宿主校验失败不会进入存储事务；存储前置条件失败由 Adapter 回滚。宿主可以安全重试同一个
`review_id`，因为唯一 `review_id`、`operation_id` 上的唯一核验索引和条件更新保证失败事务不留下
持久化结果。已提交后重复使用同一 `review_id` 会被拒绝；对已核验 Operation 提交新 `review_id`
也会被拒绝，不返回首次结果。

# Reference-level explanation

## 信任边界与身份脱敏

认证、授权和审计策略由可信宿主拥有；Runtime 不在本阶段引入身份存储、认证协议或权限模型。
`reviewer` 字段是事实拥有方（宿主）提供的脱敏身份表示，而不是认证凭证或可反查原始身份的任意
自由文本。宿主必须使用确定性映射（例如内部用户 ID、稳定角色或有限显示名），不得包含不可控
组织结构、备注、凭据、联系信息或敏感路径。空值与仅空白值无效。

Phase 9 不规定具体长度上限，留给实现以同一 PR 中的测试固定。契约要求实现禁止隐式截断：放行
或按现有存储错误拒绝均可，但必须保持可观察、不破坏审计完整性。

## Port 前输入校验

宿主校验必须覆盖：

- `review_id`、`operation_id`、`task_id` 为非空域标识。
- `reviewer` 为非空白、受控脱敏身份。
- `reviewed_at_millis` 来自注入时钟，可表示为 epoch 毫秒。
- `outcome` 为 `ConfirmedSuccess`、`ConfirmedFailure` 或 `ManuallyClosed`。
- `evidence_type` 为 `ReadOnlyExternalQuery`、`IdempotentResultQuery` 或 `HumanVoucher`。
- `evidence_ref` 为非空白摘要、受控引用或凭证摘要；不含证据正文、凭据、模型输出或敏感路径。

校验是 fail-closed 的：缺少必需值、空白值或非法枚举必须在进入 Port 前以明确错误拒绝。本阶段
不新增独立校验类型；宿主可以直接使用强类型域值与自己的输入映射层。

## 幂等性与拒绝语义

`review_id` 是宿主生成的幂等键。Port 只接受未核验 `Unknown` Operation 的首次持久化结果。事务
拒绝以下请求：Operation 不存在或不属于 `task_id`、Operation 不是 `Unknown`、核验状态不是
`Unreviewed`、Task 不是 `NeedsHumanCheck`、结论与对应 Task 目标状态不匹配，或并发更新未精确
命中一行。所有存储拒绝都映射到既有 `StorageError::OperationReviewRejected` 或存储事务错误。

重复请求的语义固定为拒绝，而不是返回首次结果。这避免把查询语义加入写 Port，也不要求 Adapter
额外暴露核验记录读取接口。失败或前置条件拒绝不会改变 Operation、Task、审计或资源状态。

## 与 Phase 8 衔接

Phase 9 不改变 `OperationReviewRepository::submit` 的事务顺序。通过校验的请求继续由 Adapter 在
一个事务中加载状态、追加核验、条件更新 Operation、复用 FSM 迁移 Task、写入审计与可选 Outbox
Event，并释放锁、票据和 Approval。`ManuallyClosed` 仍保持 Operation 状态 `Unknown`，禁止自动
重放。宿主只负责 Port 前边界；不得绕过 Port、FSM 或事务护栏执行状态迁移或清理。

# Drawbacks

契约本身不提供通用身份组件或统一校验实现，宿主仍需正确实现认证、授权与映射。这是刻意取舍：
在服务化身份模型之前引入新信任面会比当前风险更大。

# Rationale and alternatives

- 新增 HTTP API：否决。这会扩大信任面，并提前固化宿主协议；现有服务边界已可作为集成点。
- 新增 CLI 或 SDK：否决。当前需求是契约边界，而不是新的发布工件。
- 允许 Port 返回首次核验结果：否决。写边界的幂等目标是不产生第二个持久化结果，而不是查询历史。
- 在 Runtime 内新增身份模型：否决。Phase 8 已明确不新增权限模型，宿主更适合先拥有认证与脱敏。

# Prior art

本设计沿用 RFC 0093：认证后的宿主可以调用契约，但完整核验证据不进入账本。它也沿用审批模式：
把决定绑定到已验证证据，并在同一事务中记录状态迁移与清理。

# Unresolved questions

无。

# Future possibilities

若未来需要公开核验工作流，必须先通过新契约复用本边界规则和 Phase 8 Repository，并在服务边界的
强制点完成认证、授权、校验与脱敏；不得在 Handler 内执行状态迁移。
