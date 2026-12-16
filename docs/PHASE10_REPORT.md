# Phase 10 交付报告

## 状态

Phase 10 已完成实现收口。本阶段交付 Operation Review 保留与清除边界的 Port 前策略校验、
确定性宿主清除计划与校验失败拒绝测试；认证、授权、目标选择、计划持久化、清除执行、结果核验、
失败升级、默认保留策略与 Runtime 副作用仍不由 Runtime 提供。

- 收口验证基线 commit：`64e1ab77b4429d1248fc79fcd8355d7e4c4e7d98`
- 契约与规格基线：PR [#125](https://github.com/dubbogo/nature/pull/125)
  合并 commit `5cf121a348aa4e73d0a799258c9709b45fa5840f`
- 策略契约：issue [#126](https://github.com/dubbogo/nature/issues/126)、
  PR [#129](https://github.com/dubbogo/nature/pull/129)、合并 commit
  `9d6e6c4ec6c589ddda4ca92f68b6e22ad355628a`
- 清除计划：issue [#127](https://github.com/dubbogo/nature/issues/127)、
  PR [#130](https://github.com/dubbogo/nature/pull/130)、合并 commit
  `64e1ab77b4429d1248fc79fcd8355d7e4c4e7d98`
- 报告评审与 CI head：PR [#131](https://github.com/dubbogo/nature/pull/131)
  commit `1ae4f41d5c453704636f5f58b3a21c6970fae28a`
- 本地验证环境：Windows，`rustc 1.95.0 (59807616e 2026-04-14)`

## 交付物

- `OperationRetentionPolicyInput::validate`：在进入 Runtime Port 前校验正毫秒保留期、
  注入时钟或不可变已持久化核验时间二选一的窗口起点、可表示 epoch 毫秒起点与终点、checked-add
  终点，以及显式 `EraseReferencedPayloads` 动作；校验失败返回 typed error 且不产生 validated policy。
- `OperationRetentionPolicy`：validated policy 采用私有字段与只读访问器，compile-fail doctest
  证明外部调用者不能绕过校验直接构造该类型。
- `OperationRetentionHostService::plan`：把同一 validated policy 与起点映射为同一计划；不触达
  Storage、审计、Outbox、Task 状态、调度器、执行器或外部副作用。
- `OperationRetentionErasurePlan`：只携带 `ReviewedOperationReferencedPayloads` 目标类别、
  `HostHeldPayloadReferences` 目标形状、sanitized window-origin kind、origin/endpoint epoch
  毫秒；字段私有并有 compile-fail doctest 防止绕过 planner 直接构造。
- `Phase 10` 回归测试：8 个 policy 测试、5 个 planner 集成测试和 3 个 planner 单元测试覆盖
  相同输入相同计划、非法输入失败、序列化字段边界、权威 facts 与行计数不变，以及合法计划不写库。
- 本阶段不新增依赖、存储 schema、迁移、后台任务、调度器、HTTP API、CLI、SDK、执行器、
  外部副作用、默认策略或部署能力。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | 报告声明有源可查，未交付能力不标记为已交付 | PASS | 本报告对照 RFC 0125、`docs/PROJECT_SPEC.md` §16/§17.10、issue #126/#127、PR #129/#130 与源码核对 |
| A-02 | 记录验证命令、commit SHA 与结果 | PASS | 本报告「验证命令」与「CI」表 |
| A-03 | 真实宿主执行与外部副作用标记 NOT_RUN | PASS | D-01～D-11 |
| A-04 | 实施计划反映已合并状态 | PASS | 本报告同 PR 更新 `IMPLEMENTATION_PLAN.md`，状态依据 #129/#130 与 main `64e1ab7…` |
| F-01 | 非正保留期、越界 origin/endpoint、溢出或缺失动作被 typed rejection 拒绝 | PASS | 本地 `phase10_retention_policy` 8/8 + PR #129 Linux CI |
| F-02 | 合法输入保留 duration、origin 与 action，输出 endpoint 使用 checked addition | PASS | 本地 `phase10_retention_policy` 8/8 + PR #129 Linux CI |
| F-03 | 重复校验相同输入得到相同成功结果或相同 typed error | PASS | 本地 `phase10_retention_policy` 8/8 + PR #129 Linux CI |
| P-01 | 非法 policy 不产生计划、audit/outbox event、状态变更或副作用 | PASS | 本地 `phase10_retention_erasure_planner` 5/5 + PR #130 Linux CI |
| P-02 | 相同 policy 和 origin 产生相同 plan | PASS | 本地 `phase10_retention_erasure_planner` 5/5 + PR #130 Linux CI |
| P-03 | plan 序列化检查只含 sanitized category/window/target shape | PASS | 本地 `phase10_retention_erasure_planner` 5/5 + PR #130 Linux CI |
| P-04 | 计划路径不做 storage mutation 或产生 outbox event | PASS | 本地 `phase10_retention_erasure_planner` 5/5 + PR #130 Linux CI |
| P-05 | plan 字段不能绕过 planner 构造 | PASS | compile-fail doctest + 本地模块化 doctest run + PR #130 Linux CI |
| E-01 | 清除失败注入保持 review facts 和 Task state 不变 | NOT_RUN | Runtime 无清除执行路径；repository-backed planner tests 只验证纯计划/读取路径，没有可注入的真实宿主清除执行器 |
| E-02 | 确定性目标类别选择 | PASS | planner 固定输出 sanitized target category/shape，由本地 `phase10_retention_erasure_planner` 5/5 验证 |

## 验证命令

| 命令 | 结果 | 说明 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | PASS | 本地 Windows，基线 `64e1ab7…` |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS | 本地 Windows，基线 `64e1ab7…` |
| `cargo test --locked --workspace` | FAIL | 本地 Windows，基线 `64e1ab7…`；`--no-fail-fast` 显示 4 个 target 失败：ACP process teardown 1 例 timeout，`llm_effort` 5 例，`llm_tool_loop` 6 例，`llm_turn_semantics` 6 例。这些路径与 Phase 10 改动无关；无 baseline exclusion run 或独立 local reproduction run。 |
| `cargo test --locked -p nature-core --test phase10_retention_policy` | PASS | 8 passed, 0 failed |
| `cargo test --locked -p nature-core --test phase10_retention_erasure_planner` | PASS | 5 passed, 0 failed |
| `cargo test --locked -p nature-core --doc operation_retention_host` | PASS | 1 passed, 0 failed, 1 filtered out |
| `cargo test --locked -p nature-core --lib runtime::operation_retention_host` | PASS | 3 passed, 0 failed |
| `cargo run --locked --quiet -p nature-archcheck` | PASS | 输出 `architecture check passed: 77 source files, 98 layer dependency edges` |
| `git diff --check` | PASS | 文档修改前在基线运行，exit 0 且无输出 |
| `review-docs` self-audit | PASS | PR #131 head `7467c43…`：changed files 恰为 `IMPLEMENTATION_PLAN.md` 与 `docs/PHASE10_REPORT.md`；高影响声明对照源码、测试、issue、PR、CI 与 allowed-changes 边界复查，无 finding。这是 self-audit，不是独立评审结论。 |
| `review-docs` independent PR review | NOT_RUN | 待本 PR 的独立文档评审完成后更新结果与 commit。 |

## CI

| run | commit | checks | result |
| --- | --- | --- | --- |
| [PR #129 run 49840086874](https://github.com/dubbogo/nature/actions/runs/49840086874) | head `8d6da7dd75dc2675643d703f31e45eb04009b5ae` | `fmt`, `clippy`, `test`, `architecture` | PASS |
| [PR #129 main run 49841032326](https://github.com/dubbogo/nature/actions/runs/49841032326) | merge `9d6e6c4ec6c589ddda4ca92f68b6e22ad355628a` | run conclusion success | PASS |
| [PR #130 run 49849142395](https://github.com/dubbogo/nature/actions/runs/49849142395) | head `864adef6a372772353dcafc3ab950d3b481928c6` | `fmt`, `clippy`, `test`, `architecture` | PASS |
| [main run 49850327368](https://github.com/dubbogo/nature/actions/runs/49850327368) | merge/main `64e1ab77b4429d1248fc79fcd8355d7e4c4e7d98` | `fmt`, `clippy`, `test`, `architecture` | PASS |
| [PR #131 run 49852325438](https://github.com/dubbogo/nature/actions/runs/49852325438) | report head `7467c43c090851607d9faf7af6a2e03e5d5ba6a4` | `fmt`, `clippy`, `test`, `architecture`; `test` 的 Run tests 与 Verify sqlx offline metadata steps | PASS |
| [PR #131 run 49853482962](https://github.com/dubbogo/nature/actions/runs/49853482962) | report head `005a53082757cd90e73c7bae9fec8d142a4cac0b` | `fmt`, `clippy`, `architecture` PASS；`test` job 结论 FAIL | 记录为 ENV_FAIL，不作为 Phase 10 判据。Run tests 与 Verify sqlx offline metadata steps 均成功且 no failing test result；后续 Post Restore Cargo cache 因 runner `No space left on device` 的 cache upload 失败，产生 job FAIL。 |
| [PR #131 run 49854516608](https://github.com/dubbogo/nature/actions/runs/49854516608) | report revision `3132f7378e04977ee6676a7466c281c1a8a4fafe` | `fmt`, `clippy`, `test`, `architecture`; `test` 的 Run tests、Verify sqlx offline metadata 与 Post Restore Cargo cache steps | PASS |
| [PR #131 run 49855761983 attempt 2](https://github.com/dubbogo/nature/actions/runs/49855761983/attempts/2) | final report head `1ae4f41d5c453704636f5f58b3a21c6970fae28a` | rerun-failed jobs only：`test`，其 Run tests、Verify sqlx offline metadata 与 Post Restore Cargo cache steps；同 SHA 同 attempt 的 `fmt`, `clippy`, `architecture` 先前 PASS | PASS |

PR #129 和 #130 的 `statusCheckRollup` 另有 `CodeRabbit` NEUTRAL；本报告只以四项 required workflow
checks 作为 CI PASS 依据。

## NOT_RUN 边界

| ID | 边界 | 结果 | 说明 |
| --- | --- | --- | --- |
| D-01 | 未认证/未授权宿主提交或执行计划 | NOT_RUN | Runtime 不新增认证或授权；缺少真实宿主接入。 |
| D-02 | 身份脱敏输出 | NOT_RUN | Phase 10 planner 输入/输出不含 reviewer identity；脱敏归宿主，未接入真实宿主流程。 |
| D-03 | 策略版本控制 | NOT_RUN | Runtime 只验证瞬时 policy representation；未提供宿主策略版本 API。 |
| D-04 | 目标选择 | NOT_RUN | Runtime 只输出 sanitized target category/shape，不枚举、解析或传递具体目标。 |
| D-05 | 计划记录 | NOT_RUN | Runtime planning is pure；无 plan persistence 或 host ledger integration。 |
| D-06 | 清除执行 | NOT_RUN | 无 Runtime executor/scheduler；未执行真实 host-owned deletion。 |
| D-07 | 清除失败注入 | NOT_RUN | 无真实执行路径可注入失败；repository fixtures 只验证 planning 无 storage mutation。 |
| D-08 | 结果核验 | NOT_RUN | 未连接任何真实 host result path。 |
| D-09 | 存储、外部或引用载荷删除 | NOT_RUN | planner 无删除 API、SQL deletion、I/O 或外部调用；integration tests 只验证计划路径不写库。 |
| D-10 | 调度器、HTTP API、CLI、SDK、后台任务、默认保留策略与部署 | NOT_RUN | 明确 non-goals；相应 capability 不存在，也没有 command-level integration run。 |
| D-11 | 清除后的最小保留记录 | NOT_RUN | contract/RFC 要求宿主在真实清除后保留 sanitized reviewer/evidence type/reference、outcome 和 review time；这些 fields 已由 Phase 8 schema/repository tests 覆盖，但真实清除后的 persistence 未验证。 |

PR #130 的 repository-backed tests 只使用受控 SQLite fixtures 验证 plan/read path 不改权威表和
counts；它们不证明任何外部删除、host retention payload 或外部副作用已被执行或核实。

## 报告验证边界

- 本 closeout 在 `64e1ab7…` 记录实现验证，并在 PR #131 head `7467c43…` 记录文档 self-audit
  与 PR CI。self-audit 不等同于独立评审；后续评审若提出事实修正，必须在本文件内最小更新。
- 真实宿主接入、目标选择、删除执行、失败升级与默认策略必须先经新契约批准；它们不在 Phase 10 范围内。
