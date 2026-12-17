# Phase 16 交付报告

## 状态

Phase 16 已完成可信宿主审计投影边界。投影完全基于 Phase 13 持久化的 reservation 与
首个 explicit outcome 事实，只提供授权前置的只读、脱敏、稳定分页查询，不新增执行权、
调度、目标选择、不可逆删除、失败证据正文、外部副作用或任何写入口。

- 规格 / RFC：issue [#194](https://github.com/dubbogo/nature/issues/194)、PR [#197](https://github.com/dubbogo/nature/pull/197)、
  merge `e8291cb6b83a027b2239135a4fd263404d7ce0a7`。
- 审计投影实现：issue [#195](https://github.com/dubbogo/nature/issues/195)、PR [#198](https://github.com/dubbogo/nature/pull/198)、
  merge `99ba807f635e52b9e9600082dd45d477a90db9b6`。
- 收口基线：main `99ba807f635e52b9e9600082dd45d477a90db9b6`，其中包含修复提交
  `eca39dff497ce659ef7c16dacd025d23220de048`。
- 本地验证环境：Windows，`rustc 1.95.0`。

## 交付物

- `contracts/ports.rs`：`RetentionAuditPageQuery`、`RetentionAuditRecord`、
  `RetentionAuditPage`、`RetentionAuditCursor` 与 page size 上限。
- `runtime/retention_orchestration_audit.rs`：授权前置、只读、schema 版本校验的投影服务。
- `kernel/retention_audit.rs`：脱敏摘要与不透明游标的纯函数规则。
- `adapters/storage/sqlite/retention_orchestration.rs`：基于既有 Phase 13 表的只读投影查询。
- `phase16_trusted_host_audit_projection`：分页、脱敏、只读、schema 版本、重启一致性与非法游标测试。
- 同步扩展 Phase 12/14/15 测试 Repository 的 `audit_page` 契约。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | 授权前置的投影查询 | PASS | `phase16_trusted_host_audit_projection` |
| A-02 | 非法 page size 不进入 Repository | PASS | `phase16_trusted_host_audit_projection` |
| A-03 | 非法或未知 cursor 明确拒绝 | PASS | `phase16_trusted_host_audit_projection` |
| A-04 | 稳定排序与不透明 `next_page` | PASS | `phase16_trusted_host_audit_projection` |
| A-05 | 输出仅包含脱敏摘要与事实 | PASS | `phase16_trusted_host_audit_projection` |
| A-06 | 查询不修改持久化事实 | PASS | `phase16_trusted_host_audit_projection` |
| A-07 | schema 版本一致 | PASS | `phase16_trusted_host_audit_projection` |
| A-08 | 重启后投影一致 | PASS | `phase16_trusted_host_audit_projection` |
| A-09 | `Unknown` 只呈现持久化状态 | PASS | `phase16_trusted_host_audit_projection` |
| A-10 | 架构边界 | PASS | `nature-archcheck` |
| A-11 | 真实认证 / 授权 / 部署边界 | NOT_RUN | 见「NOT_RUN 边界」 |

说明：认证与授权失败语义复用 Phase 14/15 的既有边界：类型层面的授权上下文由宿主在
认证授权后构造，HTTP 侧 `TrustedHostAuthorizationExtractor::Unauthorized` 在进入域 API 前
统一返回 401，且不泄露 attempt 是否存在。Phase 16 未新增 HTTP 端点。

## 验证命令

以下命令在实现提交 `eca39df` 及合并后的 main 基线 `99ba807` 上本地验证：

| 命令 | 结果 |
| --- | --- |
| `git diff --check` | PASS |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked --test phase16_trusted_host_audit_projection` | PASS（5 passed） |
| Phase 12/13/14/15/16 相关聚焦套件 | PASS（28 passed） |
| `cargo run --locked --quiet -p nature-archcheck` | PASS |

PR #198 的全量 `cargo test --locked --workspace` 曾运行；除已记录的 Windows 本地
`llm_effort` FakeProvider loopback 超时环境问题外，其余套件完成。该环境问题不是本次
改动引入的回归。

## CI

Phase 16 期间 GitHub Actions 无法启动 job。失败注解为：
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
| HTTP 暴露与 SDK 生成 | NOT_RUN |
| 目标选择与目标索引 | NOT_RUN |
| 不可逆删除执行 | NOT_RUN |
| 真实宿主失败证据正文 | NOT_RUN |
| 观测接入与生产审计消费 | NOT_RUN |
| GitHub Actions Linux CI | BLOCKED |
