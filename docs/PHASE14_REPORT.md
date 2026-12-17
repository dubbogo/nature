# Phase 14 交付报告

## 状态

Phase 14 已完成可信宿主 API 边界：宿主认证与授权成功后构造
`TrustedHostAuthorization`，API 仅暴露只读 status 查询与显式 outcome 提交。Runtime 不
新增执行权、调度、目标选择、不可逆删除、失败证据正文、外部副作用或 `Unknown`
自动重试。

- 规格 / RFC：issue [#173](https://github.com/dubbogo/nature/issues/173)、PR [#176](https://github.com/dubbogo/nature/pull/176)、
  merge `49c5b6157fbcf278e93f0b4044cf071f7bbca0a0`。
- API 契约与实现：issue [#174](https://github.com/dubbogo/nature/issues/174)、PR [#177](https://github.com/dubbogo/nature/pull/177)、
  merge `5ebe7762afa4765dc02280775472504187eb0384`。
- 本地验证环境：Windows，`rustc 1.95.0`。

## 交付物

- `TrustedHostAuthorization`：宿主认证授权成功后构造的授权上下文，不携带凭据。
- `RetentionOrchestrationApi`：授权上下文前置的 status / submit API 边界。
- API 保留 Phase 13 repository 的只读 status、binding 校验与 first-outcome 语义。
- `phase14_trusted_host_api`：只读 status 与显式 outcome 提交行为测试。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | 授权 status 查询只读 | PASS | `phase14_trusted_host_api` |
| A-02 | 授权 submit 保留既有 outcome 决策 | PASS | `phase14_trusted_host_api` |
| A-03 | Runtime 不新增执行权 / 调度 / 副作用 | PASS | 源码与架构门禁 |
| A-04 | 架构边界 | PASS | `nature-archcheck` |
| A-05 | 真实认证 / 授权 / 部署边界 | NOT_RUN | 见「NOT_RUN 边界」 |

## 验证命令

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked -p nature-core --test phase14_trusted_host_api` | PASS |
| `cargo run --locked --quiet -p nature-archcheck` | PASS |

## CI

Phase 14 期间 GitHub Actions 无法启动 job。失败注解为：
`The job was not started because recent account payments have failed or your spending
limit needs to be increased. Please check the 'Billing & plans' section in your settings`。

该失败发生在 job 启动前且没有 step / log，与仓库改动无关；本地四项门禁已通过。账单
恢复后需要在 main 重跑 CI 并补充实际结果。

## NOT_RUN 边界

| 边界 | 结果 |
| --- | --- |
| 真实宿主认证协议 | NOT_RUN |
| 真实宿主授权系统 | NOT_RUN |
| 目标选择与目标索引 | NOT_RUN |
| 不可逆删除执行 | NOT_RUN |
| 真实宿主失败证据正文 | NOT_RUN |
| HTTP / CLI / SDK / 部署入口 | NOT_RUN |
| GitHub Actions Linux CI | BLOCKED |
