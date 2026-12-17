# Phase 17 交付报告

## 状态

Phase 17 已完成可信宿主审计 HTTP 传输边界。宿主先完成认证与授权并把结果传入既有
`TrustedHostAuthorizationExtractor`；HTTP 层只在授权成功后调用 Phase 16 审计投影，暴露
只读、脱敏、分页的 audit page 查询。Runtime 不新增执行权、调度、目标选择、不可逆删除、
失败证据正文、外部副作用或任何写入口。

- 规格 / RFC：issue [#202](https://github.com/dubbogo/nature/issues/202)、PR [#205](https://github.com/dubbogo/nature/pull/205)、
  merge `fb87072196659ebe1a9b837d8fa8e2541f146ea5`。
- HTTP 传输实现：issue [#203](https://github.com/dubbogo/nature/issues/203)、PR [#207](https://github.com/dubbogo/nature/pull/207)、
  merge `8ea20f7161a6d1ac58e201d21649fcc180f9d514`。
- 收口基线：main `8ea20f7161a6d1ac58e201d21649fcc180f9d514`。
- 本地验证环境：Windows，`rustc 1.95.0`。

## 交付物

- `runtime/retention_orchestration_http.rs`：audit page GET 路由、query DTO、响应 DTO 映射
  与错误映射。
- `runtime/retention_orchestration_api.rs` 与 `retention_orchestration_host.rs`：为装配只读
  审计投影提供窄化的 outcome Repository 访问边界。
- `phase17_trusted_host_audit_http_api`：授权前置、脱敏、只读、非法 page size、非法 cursor
  与未知 cursor 行为测试。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | 未授权 audit page 不进入投影 | PASS | `phase17_trusted_host_audit_http_api` |
| A-02 | 授权 audit page 只读且返回脱敏字段 | PASS | `phase17_trusted_host_audit_http_api` |
| A-03 | 非法 page size 明确拒绝 | PASS | `phase17_trusted_host_audit_http_api` |
| A-04 | 非法 cursor 与未知 cursor 明确拒绝 | PASS | `phase17_trusted_host_audit_http_api` |
| A-05 | Phase 15 status / outcome 行为不回归 | PASS | `phase15_trusted_host_http_api` |
| A-06 | Phase 16 投影行为不回归 | PASS | `phase16_trusted_host_audit_projection` |
| A-07 | 架构边界 | PASS | `nature-archcheck` |
| A-08 | 真实认证 / 授权 / 部署边界 | NOT_RUN | 见「NOT_RUN 边界」 |

## 验证命令

以下命令在实现提交 `15ceb85` 上本地验证：

| 命令 | 结果 |
| --- | --- |
| `git diff --check` | PASS |
| `cargo fmt --all -- --check` | PASS |
| `cargo test --locked --test phase17_trusted_host_audit_http_api` | PASS（4 passed） |
| `cargo test --locked --test phase15_trusted_host_http_api` | PASS（6 passed） |
| `cargo test --locked --test phase16_trusted_host_audit_projection` | PASS（6 passed） |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo run --locked --quiet -p nature-archcheck` | PASS |

本阶段没有运行全量 `cargo test --locked --workspace`。此前 main 上的已知 Windows 本地
`llm_effort` FakeProvider loopback 超时环境问题未被本阶段改动触碰；本阶段验证采用
Phase 15/16/17 相关聚焦套件与全工作区 fmt/clippy/architecture 门禁。

## CI

Phase 17 期间 GitHub Actions 无法启动 job。失败注解为：
`The job was not started because recent account payments have failed or your spending
limit needs to be increased. Please check the 'Billing & plans' section in your settings`。

该失败发生在 job 启动前且没有 step / log，与仓库改动无关；本地门禁已通过。账单恢复后
需要在 main 重跑 CI 并补充实际结果。

## NOT_RUN 边界

| 边界 | 结果 |
| --- | --- |
| 真实宿主认证协议 | NOT_RUN |
| 真实宿主授权系统 | NOT_RUN |
| TLS 与生产网络部署 | NOT_RUN |
| 生产审计消费与观测接入 | NOT_RUN |
| SDK 生成与公共客户端 | NOT_RUN |
| 目标选择与目标索引 | NOT_RUN |
| 不可逆删除执行 | NOT_RUN |
| 真实宿主失败证据正文 | NOT_RUN |
| GitHub Actions Linux CI | BLOCKED |
