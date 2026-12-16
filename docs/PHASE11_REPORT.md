# Phase 11 交付报告

## 状态

Phase 11 已完成 Runtime 契约、原子 reservation 语义与行为矩阵实现。目标选择、不可逆删除、
失败证据正文、认证授权与真实宿主执行继续由可信宿主持有；Runtime 不新增执行器、调度器、
存储 schema 或外部副作用。

- 契约：issue [#135](https://github.com/dubbogo/nature/issues/135)、PR [#138](https://github.com/dubbogo/nature/pull/138)、合并 commit `c9f70ef7a092bb38c992a4b619b5d6d4ade4c459`。
- Reservation：issue [#136](https://github.com/dubbogo/nature/issues/136)、PR [#139](https://github.com/dubbogo/nature/pull/139)、合并 commit `bf5c2d37df28d248d6dbcd6652894573e7a5e639`。
- 行为矩阵与收口：issue [#137](https://github.com/dubbogo/nature/issues/137)、PR [#140](https://github.com/dubbogo/nature/pull/140)、合并 commit `3a6895c12f618d73ce2a64dfd9da2fdb69c63d35`。
- 本地验证环境：Windows，`rustc 1.95.0 (59807616e 2026-04-14)`。
- 最终收口基线：PR [#141](https://github.com/dubbogo/nature/pull/141) 合并 commit
  `d447dcf94ba253f850ead5f81820b43d58c1599a`，main run
  [49916858878](https://github.com/dubbogo/nature/actions/runs/49916858878) PASS。

## 交付物

- `RetentionExecutionAttemptId`：宿主稳定 attempt id newtype。
- `RetentionExecutionOutcome`：仅 `Succeeded` / `Failed` / `Unknown`。
- `RetentionExecutionResultInput::validate`：拒绝空字段、超界长度、零值/越界时间戳、
  缺失 outcome；`Failed` 必须携带脱敏 failure reason，非 Failed 不得携带。
- `RetentionExecutionAttemptRegistry`：纯内存原子 reservation；并发首次提交仅一个 winner；
  绑定冲突拒绝；`Unknown` 不重新授权；重复提交返回首个 outcome。
- 行为矩阵：显式三态记录、取消/超时/部分失败/崩溃归 `Unknown`、重复提交无第二次授权、
  execution outcome 不改写 review facts。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | `Succeeded` 仅显式记录 | PASS | `phase11_retention_outcome_matrix` |
| A-02 | `Failed` 携带 sanitized failure reason | PASS | `phase11_retention_execution_outcome` / matrix |
| A-03 | Runtime 接受宿主显式提交的 `Unknown` 并保持不可重试 | PASS | `phase11_retention_outcome_matrix` |
| A-04 | 重复提交不产生第二次执行权 | PASS | reservation / matrix tests |
| A-05 | 权威 review facts 不被 Runtime outcome API 写入 | PASS | 架构边界：`RetentionExecutionAttemptRegistry` 不持有 review facts；真实宿主持久化集成为 `NOT_RUN` |
| A-06 | 实施计划与报告同步 | PASS | `IMPLEMENTATION_PLAN.md` 与本文件 |
| A-07 | 四项门禁 | PASS | 见「验证命令」 |
| A-08 | 真实宿主边界 | NOT_RUN | 见「NOT_RUN 边界」 |

## 验证命令

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo test --locked -p nature-core --test phase11_retention_execution_outcome` | PASS |
| `cargo test --locked -p nature-core --test phase11_retention_attempt_reservation` | PASS |
| `cargo test --locked -p nature-core --test phase11_retention_outcome_matrix` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo run --locked --quiet -p nature-archcheck` | PASS |
| `cargo test --locked --workspace` | FAIL |

## CI

| run | commit | checks | result |
| --- | --- | --- | --- |
| PR #139 run `49911208086` | head `42d437e8541588e424b291d0d594bb272a28355b` | fmt / clippy / test / architecture | PASS after reruns |
| main run `49911153780` | merge `c9f70ef7a092bb38c992a4b619b5d6d4ade4c459` | fmt / clippy / test / architecture | PASS |
| PR #140 run `49913986094` | head `ebf922b10b3b2fe4706ec9e7c507c87f0aeaafa7` | fmt / clippy / test / architecture | PASS |
| main run `49914976191` | merge/main `3a6895c12f618d73ce2a64dfd9da2fdb69c63d35` | fmt / clippy / test / architecture | PASS |

PR #138 的 main run 首次 `Verify sqlx offline metadata` 因 `phase7_service_lifecycle` 的
SQLite open transient failure 失败，失败 job 重跑后 run PASS。PR #139 的前两次 test 失败分别为
SQLite open transient failure 与 GitHub runner linker `Bus error`，第三次重跑 PASS。PR #140
的 PR 与 main run 均一次通过。PR #141 是 docs-only 证据补录；其 main run 首次及第二次 test 均因
GitHub runner linker `Bus error` 失败，第三次重跑后 PASS。

`cargo test --locked --workspace` 在本地 Windows 失败于既有 `llm_effort` loopback 超时：
`a_reasoning_model_receives_the_requested_effort`、`a_non_reasoning_model_never_sees_the_field`、
`a_declared_compatible_endpoint_receives_the_field`、`an_ignored_effort_request_is_still_accepted`、
`an_undeclared_compatible_endpoint_never_sees_the_field` 共 5 例。该结果与 Phase 11 changed
surface 无关；权威 workspace 测试结论采用同 commit 的 Linux main CI。

## NOT_RUN 边界

| 边界 | 结果 |
| --- | --- |
| 真实宿主认证与授权 | NOT_RUN |
| 具体目标选择与目标索引 | NOT_RUN |
| 不可逆删除执行 | NOT_RUN |
| 真实宿主失败证据正文 | NOT_RUN |
| 存储持久化 reservation/outcome | NOT_RUN |
| Runtime executor / scheduler / API / CLI / SDK | NOT_RUN |
| 可信宿主的取消 / 超时 / 部分失败 / 崩溃分类行为 | NOT_RUN |
| 真实权威 review facts 存储与 execution outcome 集成 | NOT_RUN |
