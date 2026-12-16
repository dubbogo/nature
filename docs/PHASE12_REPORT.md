# Phase 12 交付报告

## 状态

Phase 12 已完成可信宿主编排契约、durable reservation Port、outcome persistence Port 与只读
状态投影。认证授权、目标选择、不可逆删除、失败证据正文与持久化 Adapter 继续由可信宿主
持有；Runtime 不新增执行器、调度器、依赖、存储 schema 或外部副作用。

- 规格：PR [#146](https://github.com/dubbogo/nature/pull/146)，合并 commit `f50da90caf433731e9fd36cb7b09dfc0c78f458f`。
- Host orchestration contract：issue [#147](https://github.com/dubbogo/nature/issues/147)、PR [#150](https://github.com/dubbogo/nature/pull/150)，合并 commit `a1eb7f686d74367e738c0244a84c4fe0af89d002`。
- Durable reservation 与 outcome persistence：issue [#148](https://github.com/dubbogo/nature/issues/148)、issue [#149](https://github.com/dubbogo/nature/issues/149)、PR [#152](https://github.com/dubbogo/nature/pull/152)，合并 commit `365c237747452bf0c494b54219169ac165a7f9fb`。
- 本地验证环境：Windows，`rustc 1.95.0`。
- PR #152 head `4a4ad1a6cf2b592b95bcd5c664aff13513b71af6` 六项检查 PASS：PR snapshot、fmt、clippy、test、architecture、CodeRabbit。

## 交付物

- `RetentionOrchestrationRequest`：宿主已认证请求，包含 stable attempt id、sanitized plan 与 target selection digest。
- `RetentionOrchestrationStatus` / `RetentionOrchestrationState`：只读状态投影，覆盖 Reserved、Completed、Unknown。
- `RetentionOrchestrationRepository`：durable execution authority reservation Port。
- `RetentionOrchestrationOutcomeRepository`：outcome exactly-once persistence 与 status Port。
- `RetentionOrchestrationHostService`：先域校验再一次委托；Repository 失败不授予执行权，不自动重试。
- `StorageError::RetentionBindingConflict` 与 watchdog 错误映射。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | valid trusted request 校验 | PASS | `phase12_retention_orchestration_contract` |
| A-02 | reservation Repository 失败不授予执行权 | PASS | `phase12_retention_reservation_port` |
| A-03 | 既有 reservation 返回当前状态 | PASS | `phase12_retention_reservation_port` |
| A-04 | invalid request 不进入 Repository | PASS | `phase12_retention_*_port` |
| A-05 | outcome Repository 失败不推断成功 | PASS | `phase12_retention_outcome_port` |
| A-06 | status 查询只读 | PASS | `phase12_retention_outcome_port` |
| A-07 | Ports 保持 domain-only | PASS | `nature-archcheck` |
| A-08 | 真实宿主边界 | NOT_RUN | 见「NOT_RUN 边界」 |

## 验证命令

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo test --locked -p nature-core --test phase12_retention_orchestration_contract` | PASS |
| `cargo test --locked -p nature-core --test phase12_retention_reservation_port` | PASS |
| `cargo test --locked -p nature-core --test phase12_retention_outcome_port` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo run --locked --quiet -p nature-archcheck` | PASS |
| `cargo test --locked --workspace` | FAIL |

本地 Windows workspace 测试失败于既有 `llm_effort` loopback 超时，共 5 例；与 Phase 12
changed surface 无关。同 head 的 GitHub Linux CI `cargo test --locked --workspace` PASS。

## CI

| run | commit | checks | result |
| --- | --- | --- | --- |
| main run `49928595696` | `a1eb7f686d74367e738c0244a84c4fe0af89d002` | fmt / clippy / test / architecture | PASS |
| PR #152 run `49934023070` | head `4a4ad1a6cf2b592b95bcd5c664aff13513b71af6` | PR snapshot / fmt / clippy / test / architecture / CodeRabbit | PASS |
| main run `49933990313` | `acb8118a438530f8f2f26290e7bab451507fded2` | fmt / clippy / test / architecture | PASS |
| main run `49931695293` | `c8f3c3e5e5cb2c55dac673f0c215a1ab32cacb63` | fmt / clippy / test / architecture | PASS |
| main run `49936304612` | `365c237747452bf0c494b54219169ac165a7f9fb` | fmt / clippy / test / architecture | IN_PROGRESS |

PR #152 的早期 test 失败由 GitHub runner 磁盘耗尽与链接器 `Bus error` 造成。PR #153 与
PR #154 只为 CI 恢复增加受控清理与重试，不改变测试命令；两者 main run 均 PASS。

## NOT_RUN 边界

| 边界 | 结果 |
| --- | --- |
| 真实宿主认证与授权 | NOT_RUN |
| 目标选择与目标索引 | NOT_RUN |
| 不可逆删除执行 | NOT_RUN |
| 真实宿主失败证据正文 | NOT_RUN |
| durable reservation / outcome 持久化 Adapter | NOT_RUN |
| Runtime executor / scheduler / API / CLI / SDK | NOT_RUN |
| 可信宿主的取消、超时、部分失败与崩溃分类行为 | NOT_RUN |
| 真实权威 review facts 与 execution outcome 集成 | NOT_RUN |
