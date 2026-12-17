---
title: "RFC 0205: Phase 17 — Trusted Host Audit HTTP Transport"
description: "Phase 17 提案：为可信宿主审计投影定义最小 HTTP 传输边界。"
---

简体中文 | [English](0205-phase17-trusted-host-audit-http-transport.en.md)

- Proposal Name: `phase17_trusted_host_audit_http_transport`
- Start Date: 2026-12-17
- RFC PR: [dubbogo/nature#205](https://github.com/dubbogo/nature/pull/205)
- Tracking Issue: [dubbogo/nature#202](https://github.com/dubbogo/nature/issues/202)

# Summary

Phase 17 提案把 Phase 16 的只读、脱敏、分页审计投影暴露为最小可信宿主 HTTP 传输边界。
传输层不新增域权限；宿主仍负责认证与授权。

# Motivation

Phase 16 已定义投影，但可信宿主仍缺少统一的 HTTP 调用边界。若各宿主自行包装调用，
容易产生授权位置不一致、错误映射不一致或敏感数据泄露。需要一个最小传输边界来固定
这些行为。

# Guide-level explanation

可信宿主完成认证与授权后，通过一个只读 GET 端点请求 audit page。请求携带显式
page size 与可选 cursor；响应只包含 Phase 16 的脱敏记录和可选不透明 `next_page`。

未授权请求统一拒绝，不泄露 attempt 是否存在。非法 page size、非法 cursor 格式与
未知 cursor 都返回显式错误，不回退第一页。

# Reference-level explanation

HTTP transport 应位于 `runtime/`，复用既有 Axum 依赖与 Phase 15 授权 extractor，
组合 Phase 16 `RetentionAuditProjection`，不直接访问 SQLite Repository。保持在
`runtime/` 可避免 adapters 到 runtime 的反向依赖。

路由和 DTO 只做协议转换与错误映射。错误响应和日志不得包含凭据、原始目标路径、
原始 plan、宿主授权详情、完整失败证据、Prompt、模型输出或 Session 记录。

认证与授权仍由宿主持有。宿主只有在认证与授权成功后才构造 `TrustedHostAuthorization`。

# Drawbacks

HTTP 引入查询解析、状态码映射和传输测试。该端点也可能被误解为公共审计 API，但它
仅面向已完成认证授权的可信宿主。

# Rationale and alternatives

- 先做 CLI：拒绝。HTTP 是当前宿主集成路径，且便于机器调用与行为测试。
- 在本阶段设计认证协议：拒绝。认证与授权边界必须保持协议无关。
- 直接暴露 Repository：拒绝。这会绕过 Phase 16 投影校验与授权前置。

# Prior art

该提案复用 Phase 15 的可信宿主 HTTP 边界，并沿用 Phase 16 的只读投影契约。

# Unresolved questions

本提案没有未决问题。TLS、生产部署、协议级认证、限流、SDK 生成、签名游标与观测接入
均需单独评审。

# Future possibilities

后续阶段可以在单独完成可信评审后增加签名游标审计元数据、观测接入或 SDK 生成。

