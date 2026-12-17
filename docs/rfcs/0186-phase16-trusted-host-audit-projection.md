---
title: "RFC 0186: Phase 16 — Trusted Host Audit Projection"
description: "Phase 16 提案：为可信宿主定义只读、脱敏、分页的审计投影边界。"
---

简体中文 | [English](0186-phase16-trusted-host-audit-projection.en.md)

- Proposal Name: `phase16_trusted_host_audit_projection`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#197](https://github.com/dubbogo/nature/pull/197)
- Tracking Issue: [dubbogo/nature#194](https://github.com/dubbogo/nature/issues/194)

# Summary

Phase 16 提案为已完成认证与授权的可信宿主提供只读、脱敏、分页的审计投影。投影完全
来自 Phase 13 持久化的 reservation 与首个 outcome 事实，不引入任何写入路径。

# Motivation

Phase 15 已暴露单条 status 与 outcome 操作，但宿主还不能以有界、脱敏的形式审查已持久
化的保留编排记录。需要一个投影，使人工审查可以查看已经发生的事实，同时不暴露宿主
持有的目标路径、凭据或完整失败证据。

# Guide-level explanation

可信宿主完成认证与授权后，会收到一页按稳定顺序排列的脱敏审计记录。每条记录包含
attempt id、绑定摘要、持久化 reservation 决策、首个显式 outcome、时间戳与 schema 版本。

投影是只读的，不创建重试、重新授权、执行权或状态变化。`next_page` 游标是可选字段；
存在时用于请求下一页稳定排序结果。非法游标与非法 page size 必须拒绝。

# Reference-level explanation

投影契约应放在既有可信宿主 Runtime 领域契约中，并组合 Phase 13 Repository 的只读查询
表面。HTTP 层不得直接访问 SQLite Repository。

查询必须使用稳定排序键与不透明且经过校验的分页游标。游标不得编码凭据、目标路径或
证据正文。page size 必须有显式上限。

The projection may expose only:

- attempt id；
- 脱敏 plan digest 与 target-selection digest；
- 持久化 reservation 决策；
- 首个显式 outcome；
- 已持久化时间戳；
- schema 版本。

投影不得暴露原始目标、凭据、宿主授权详情、完整失败证据、Prompt、模型输出或 Session
记录。未授权请求必须统一拒绝，且不得泄露 attempt 是否存在。

# Drawbacks

分页引入游标校验与稳定排序要求。投影也可能被误解为通用审计系统，但它只覆盖保留
编排事实。

# Rationale and alternatives

- 增加可写审计 API：拒绝。本阶段必须保持首个 outcome 与 review facts 的不可变性。
- 持久化第二张审计表：拒绝。这会复制 Phase 13 事实，并在没有新需求的情况下引入一致性风险。
- 暴露原始宿主证据：拒绝。Runtime 不是这些数据的事实源，不得集中保存敏感内容。

# Prior art

该提案延续 Phase 12～15 的可信宿主边界顺序，并沿用 orchestration status 的只读投影模式。

# Unresolved questions

本提案没有未决问题。HTTP 暴露、协议级认证、授权系统、部署、SDK 生成与观测接入需要
单独评审和后续阶段。

# Future possibilities

后续阶段可以在单独完成可信评审后，把投影暴露为 HTTP 接口、增加带签名的游标审计元数据，
或接入观测系统。
