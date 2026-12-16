# Phase 8 交付报告

## 状态

Phase 8 已完成实现收口，不新增 HTTP API、Agent Engine、权限模型、部署能力或外部副作用。
本报告只声明 Operation Ledger 人工核验、fail-closed Task 收口与资源清理边界，不宣称生产
部署或真实外部副作用已被验证。

- 收口验证基线 commit：`c59fa694b71582e46172db9cca4140a21f41f000`
- 基线 post-merge CI：[run
49799615254](https://github.com/dubbogo/nature/actions/runs/49799615254)，
`fmt`、`clippy`、`test` 与 `architecture` 全部 PASS；首次执行遇到 GitHub runner
`ld` Bus error，失败 job 重跑后全量通过
- 验证基线 commit：`be76d43849ca2283af420f37d09ccda256ce2c3a`
- Phase 8 issue：[#94](https://github.com/dubbogo/nature/issues/94)、[#95](https://github.com/dubbogo/nature/issues/95)、[#96](https://github.com/dubbogo/nature/issues/96)
- 收口 issue：[#97](https://github.com/dubbogo/nature/issues/97)、[#102](https://github.com/dubbogo/nature/issues/102)
- 实现变更：PR [#98](https://github.com/dubbogo/nature/pull/98)、[#99](https://github.com/dubbogo/nature/pull/99)、[#100](https://github.com/dubbogo/nature/pull/100)、[#101](https://github.com/dubbogo/nature/pull/101)、[#103](https://github.com/dubbogo/nature/pull/103)
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- `operations.review_status` 与追加式 `operation_reviews` 迁移。
- Operation Review 契约：核验状态、结论、证据类型、请求、错误与 Repository Port。
- SQLite Operation Review Repository，在 `BEGIN IMMEDIATE` 事务内写入核验审计、更新 Operation、
  迁移 Task、记录脱敏 Task 审计/安全事件与 Outbox，并按结论释放资源锁、审批与票据。
- `Executing` 与未核验 `Unknown` Operation 的 Task 终态护栏。
- `ConfirmedSuccess`、`ConfirmedFailure` 与 `ManuallyClosed` 三类核验路径；`ManuallyClosed`
  保持 `Unknown`，继续禁止自动重放。
- Phase 8 专用空库、既有数据库迁移、失败回滚、崩溃注入、安全事件与资源清理测试。

## 验收矩阵

| 项目 | 结果 | 证据 |
| --- | --- | --- |
| 空库与既有 Phase 7 数据库迁移 | PASS | 本地专项测试 + PR #98 Linux CI |
| Operation Review 契约词汇与数据库取值一致 | PASS | 本地专项测试 + PR #98 Linux CI |
| 成功确认进入队列并原子持久化记录 | PASS | 本地专项 B-01 + PR #99 Linux CI |
| 失败确认取消 Task 并写入审计 | PASS | 本地专项 B-02 + PR #99 Linux CI |
| 人工关闭保留 `Unknown` 并取消 Task | PASS | 本地专项 B-03 + PR #99 Linux CI |
| 人工关闭先落审计后清理资源 | PASS | 本地专项 C-01 + PR #100 Linux CI |
| 成功确认后允许重新获取资源 | PASS | 本地专项 C-02 + PR #100 Linux CI |
| 失败确认与人工关闭清理资源 | PASS | 本地专项 C-03 + PR #100 Linux CI |
| 核验事件省略敏感内容 | PASS | 本地专项 C-05 + PR #100 Linux CI |
| 重复核验、非法状态或非法迁移拒绝并回滚 | PASS | 本地专项 B-04~B-06 + PR #99 Linux CI |
| 提交或清理前失败回滚并保留资源 | PASS | 本地专项 B-07、C-04 与崩溃注入测试 + PR #99/#100 Linux CI |
| Task Ledger 终态护栏 | PASS | 本地专项 B-05/B-06/B-08 + PR #99 Linux CI |
| 资源锁、票据与审批原子清理 | PASS | 本地专项 C-01~C-04 + PR #100 Linux CI |
| Phase 8 无新增依赖或边界违规 | PASS | 本地 `nature-archcheck` + PR #98/#99/#100 Linux CI |
| 文档事实、验收矩阵与验证边界审查 | PASS | `review-docs` 证据核查；本报告依据最终 main 源码、issue、PR、CI、迁移与测试输出核对 |

## 验收命令

以下命令在本分支从基线 `be76d43849ca2283af420f37d09ccda256ce2c3a` 运行。

| 命令 | 结果 | 说明 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | PASS | 本地 Windows |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS | 本地 Windows |
| `cargo test --locked --workspace` | FAIL | 本地 Windows；`terminate_escalates_to_sigkill_and_reaps` 2.30~2.37s，超过 1.4s 断言上限 |
| `cargo run --locked --quiet -p nature-archcheck` | PASS | 本地 Windows |

## CI

实现 PR CI 全部四项检查 PASS：#98 run
[49772692462](https://github.com/dubbogo/nature/actions/runs/49772692462)，#99 run
[49778797183](https://github.com/dubbogo/nature/actions/runs/49778797183)，#100 run
[49781976627](https://github.com/dubbogo/nature/actions/runs/49781976627)。
main 基线 `be76d43849ca2283af420f37d09ccda256ce2c3a` 的 run
[49782769700](https://github.com/dubbogo/nature/actions/runs/49782769700) 中，`fmt`、`clippy`、
`architecture` 与首次 `cargo test` PASS；随后的 SQLX offline 复跑在 Phase 7 readiness 测试
报告 SQLite `unable to open database file` 后 FAIL。该用例本地串行复测 PASS，但基线 main run
仍如实记录为 FAIL。
`4e71aa4e9600f49cbd53e1be918070ea5fdd3086`、
`f6e7f8456e157c449d1308a1cea232d62884e695` 和
`c59fa694b71582e46172db9cca4140a21f41f000` 的 post-merge run 分别为
[49788945502](https://github.com/dubbogo/nature/actions/runs/49788945502)、
[49797599792](https://github.com/dubbogo/nature/actions/runs/49797599792) 与
[49799615254](https://github.com/dubbogo/nature/actions/runs/49799615254)，四项检查均 PASS。
本报告不把后续文档-only main 合并称为新的实现收口基线。

## 已知验证边界

- 本地 Windows 全量测试因既有的 ACP Windows 进程回收计时断言 FAIL；CI Linux 全量测试是该
  行为验收路径，#100 已 PASS。未在本分支执行的 `llm_effort`、`llm_tool_loop` 与
  `llm_turn_semantics` 结果记录为 `NOT_RUN`。
- main run 49782769700 的 SQLX offline 复跑在 Phase 7 readiness 测试报告 SQLite
  `unable to open database file` 后 FAIL；该用例本地串行复测 PASS，根因尚未在 Linux 上复现定位。
- Operation Review 测试使用受控 SQLite、资源表与崩溃注入，不证明真实外部副作用已被人工查询核实。
- 本阶段不包含认证审查者身份的公开 HTTP API；核验入口仍是可信宿主边界调用 Repository Port。
- 真实 Engine、真实 MCP Server、生产部署与云平台边界不在 Phase 8 范围内，沿用既有报告的
  `NOT_RUN` / `N/A` 结论。
