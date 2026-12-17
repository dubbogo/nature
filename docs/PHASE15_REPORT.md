# Phase 15 交付报告

## 状态

Phase 15 已完成可信宿主 HTTP 传输边界。宿主先完成认证与授权并把结果传入
`TrustedHostAuthorizationExtractor`；HTTP 层只在授权成功后调用 Phase 14 API，暴露只读
orchestration status、显式 outcome 提交和版本化 schema。Runtime 不新增执行权、调度、
目标选择、不可逆删除、失败证据正文、外部副作用或 `Unknown` 自动重试。

- 规格 / RFC：issue [#182](https://github.com/dubbogo/nature/issues/182)、PR [#185](https://github.com/dubbogo/nature/pull/185)、
  merge `eaeafb1094278f8c6cb55611f4373f0bb2f7a856`。
- HTTP 传输实现：issue [#183](https://github.com/dubbogo/nature/issues/183)、PR [#186](https://github.com/dubbogo/nature/pull/186)、
  merge `a65e16277e2788863f1a1c944d4772eda6bdc704`。
- 本地验证环境：Windows，`rustc 1.95.0`。

## 交付物

- `runtime/retention_orchestration_http.rs`：Axum 路由、DTO、schema 与错误映射。
- `TrustedHostAuthorizationExtractor`：宿主授权结果的传输层输入状态。
- status、explicit outcome、schema 三个端点。
- 未授权请求统一 401 响应，不泄露 attempt 是否存在。
- `phase15_trusted_host_http_api`：授权、只读 status、first-outcome、非法 JSON 与 schema 测试。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | 未授权 status 不进入域 API | PASS | `phase15_trusted_host_http_api` |
| A-02 | 未授权 submit 不进入域 API | PASS | `phase15_trusted_host_http_api` |
| A-03 | 授权 status 只读 | PASS | `phase15_trusted_host_http_api` |
| A-04 | 授权 submit 保留 first-outcome | PASS | `phase15_trusted_host_http_api` |
| A-05 | 非法 JSON 不提交 | PASS | `phase15_trusted_host_http_api` |
| A-06 | schema 版本化 | PASS | `phase15_trusted_host_http_api` |
| A-07 | 架构边界 | PASS | `nature-archcheck` |
| A-08 | 真实认证 / 授权 / 部署边界 | NOT_RUN | 见「NOT_RUN 边界」 |

## 验证命令

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked -p nature-core --test phase15_trusted_host_http_api` | PASS |
| `cargo run --locked --quiet -p nature-archcheck` | PASS |

## CI

Phase 15 期间 GitHub Actions 无法启动 job。失败注解为：
`The job was not started because recent account payments have failed or your spending
limit needs to be increased. Please check the 'Billing & plans' section in your settings`。

该失败发生在 job 启动前且没有 step / log，与仓库改动无关；本地四项门禁已通过。账单
恢复后需要在 main 重跑 CI 并补充实际结果。

## NOT_RUN 边界

| 边界 | 结果 |
| --- | --- |
| 真实宿主认证协议 | NOT_RUN |
| 真实宿主授权系统 | NOT_RUN |
| TLS 与生产网络部署 | NOT_RUN |
| 目标选择与目标索引 | NOT_RUN |
| 不可逆删除执行 | NOT_RUN |
| 真实宿主失败证据正文 | NOT_RUN |
| 速率限制、观测接入与 SDK 生成 | NOT_RUN |
| GitHub Actions Linux CI | BLOCKED |
