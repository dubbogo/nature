# Phase 13 交付报告

## 状态

Phase 13 已完成 Phase 12 宿主编排契约的 SQLite 持久化 Adapter、原子行为矩阵与重启恢复
验证。宿主认证授权、目标选择、不可逆删除与失败证据正文继续由可信宿主持有；Runtime
不新增执行器、调度器、外部副作用、HTTP API、CLI、SDK、依赖或存储驱动。

- 规格 / RFC：issue [#157](https://github.com/dubbogo/nature/issues/157)、PR [#158](https://github.com/dubbogo/nature/pull/158)、合并 commit `c2fd717eccd0da4255610fb37f466838145c57ad`。
- Storage schema：issue [#159](https://github.com/dubbogo/nature/issues/159)、PR [#163](https://github.com/dubbogo/nature/pull/163)、合并 commit `ad700c2b11b85f654165ce270a04cbf088bb77ff`。
- SQLite repository：issue [#160](https://github.com/dubbogo/nature/issues/160)、PR [#164](https://github.com/dubbogo/nature/pull/164)、合并 commit `177d1e1e4e81a8946663df90d4af5bc3e037524a`。
- 原子与恢复矩阵：issue [#161](https://github.com/dubbogo/nature/issues/161)、PR [#165](https://github.com/dubbogo/nature/pull/165)、合并 commit `58da9de8fe4b79d7f9ee8101352fe584c02a1645`。
- 收口报告：issue [#162](https://github.com/dubbogo/nature/issues/162)、PR [#166](https://github.com/dubbogo/nature/pull/166)、合并 commit `d885d6aa6825f9d00c867c71ffffc0aac1d52ab1`。
- 基线表述修正：issue [#169](https://github.com/dubbogo/nature/issues/169)、PR [#170](https://github.com/dubbogo/nature/pull/170)。
- 本地验证环境：Windows，`rustc 1.95.0`。
- Phase 13 实现收口验证基线：`d885d6aa6825f9d00c867c71ffffc0aac1d52ab1`，run
  [49945147219](https://github.com/dubbogo/nature/actions/runs/49945147219) PASS。后续合入
  不会改变本阶段的验证事实，也不把新的 mutable main SHA 称为「最终基线」。

## 交付物

- `retention_orchestration_attempts`：attempt id、sanitized plan、target digest 与 authority state。
- `retention_orchestration_outcomes`：每个 attempt 一行的首个 explicit outcome、failure reason 与 completion time。
- `SqliteRetentionOrchestrationRepository`：同时实现 reservation 与 outcome Ports。
- `BEGIN IMMEDIATE` 写事务、binding conflict、first-outcome 幂等、只读 status。
- 并发首次 reserve、pool 重启恢复、只读 status 行为测试。

## 验收矩阵

| ID | 场景 | 结果 | 证据 |
| --- | --- | --- | --- |
| A-01 | schema 创建与迁移幂等 | PASS | `phase13_retention_storage_schema` |
| A-02 | duplicate attempt 被主键拒绝 | PASS | `phase13_retention_storage_schema` |
| A-03 | duplicate outcome 被主键拒绝 | PASS | `phase13_retention_storage_schema` |
| A-04 | same binding reserve 幂等 | PASS | `phase13_retention_sqlite_repository` |
| A-05 | different binding 返回 conflict | PASS | `phase13_retention_sqlite_repository` |
| A-06 | first outcome 不被覆盖 | PASS | `phase13_retention_sqlite_repository` |
| A-07 | `Unknown` 持久化为永久 Unknown | PASS | `phase13_retention_sqlite_repository` |
| A-08 | 并发首次 reserve 仅一个 winner | PASS | `phase13_retention_sqlite_repository` |
| A-09 | 重开后状态可恢复 | PASS | `phase13_retention_sqlite_repository` |
| A-10 | status 查询不改变持久化事实 | PASS | `phase13_retention_sqlite_repository` |
| A-11 | 架构边界 | PASS | `nature-archcheck` |
| A-12 | 真实宿主边界 | NOT_RUN | 见「NOT_RUN 边界」 |

## 验证命令

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo test --locked -p nature-core --test phase13_retention_storage_schema` | PASS |
| `cargo test --locked -p nature-core --test phase13_retention_sqlite_repository` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo run --locked --quiet -p nature-archcheck` | PASS |

PR #165 的第一次 test 失败是测试断言使用 `PRAGMA data_version` 且跨连接读取导致；
第二次失败是该修复的格式问题。两者均已修复，最终 head CI 全绿。报告未把中间失败隐藏为
环境失败。

## CI

| run | commit | checks | result |
| --- | --- | --- | --- |
| PR #163 run `49940856239` | head `126b546d8a4dc32c5deb94001e2266c2a51f964b` | PR snapshot / fmt / clippy / test / architecture | PASS |
| main run `49941310693` | merge `ad700c2b11b85f654165ce270a04cbf088bb77ff` | fmt / clippy / test / architecture | PASS |
| PR #164 run `49941593793` | head `005e9305240e3cf7142b1d9afe62db7ccd0bcbf5` | PR snapshot / fmt / clippy / test / architecture | PASS |
| main run `49942114399` | merge `177d1e1e4e81a8946663df90d4af5bc3e037524a` | fmt / clippy / test / architecture | PASS |
| PR #165 run `49943512653` | head `9144132ed0c12e59e04a450b85076cb90b139239` | PR snapshot / fmt / clippy / test / architecture | PASS |
| main run `49944013664` | merge `58da9de8fe4b79d7f9ee8101352fe584c02a1645` | fmt / clippy / test / architecture | PASS |
| main run `49945147219` | merge `d885d6aa6825f9d00c867c71ffffc0aac1d52ab1` | fmt / clippy / test / architecture | PASS |

`.sqlx/` 当前只包含占位文件与说明：本阶段使用运行时 `sqlx::query` 与
`sqlx::migrate!`，没有编译期 `query!` 宏，因此没有需要 `cargo sqlx prepare` 生成的查询
元数据。CI 的 `SQLX_OFFLINE=true` 测试与离线门禁均已通过。

## NOT_RUN 边界

| 边界 | 结果 |
| --- | --- |
| 真实宿主认证与授权 | NOT_RUN |
| 目标选择与目标索引 | NOT_RUN |
| 不可逆删除执行 | NOT_RUN |
| 真实宿主失败证据正文 | NOT_RUN |
| Runtime executor / scheduler / API / CLI / SDK | NOT_RUN |
| 可信宿主的取消、超时、部分失败与崩溃分类行为 | NOT_RUN |
| 真实宿主部署与生产数据库运维 | NOT_RUN |
