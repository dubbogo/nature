# Phase 9 交付报告

## 状态

Phase 9 已完成实现收口。本阶段交付 Operation Review 可信宿主接入的域校验、运行时服务、
唯一装配点接入与幂等/拒绝回归测试；认证、授权、身份脱敏与身份存储仍由宿主拥有，运行时
不新增认证协议或权限模型。

- 收口验证基线 commit：`c8bfb3a6bbb99ba5d85c118502afc043c2a09c26`
- Phase 9 契约 issue：[#110](https://github.com/dubbogo/nature/issues/110)
- 实施与收口 issue：[#113](https://github.com/dubbogo/nature/issues/113)、
  [#114](https://github.com/dubbogo/nature/issues/114)、
  [#115](https://github.com/dubbogo/nature/issues/115)、
  [#116](https://github.com/dubbogo/nature/issues/116)
- 实施变更：PR [#118](https://github.com/dubbogo/nature/pull/118)、
  [#119](https://github.com/dubbogo/nature/pull/119)、
  [#120](https://github.com/dubbogo/nature/pull/120)
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- `OperationReviewError` 与 `OperationReviewRequest::validate`：Port 前置校验空标识、
  空白审查者、空白证据、非法 epoch 表示与 512 字节边界；不隐式截断。
- `runtime::operation_review_host::OperationReviewHostService`：验证请求后仅调用一次
  Repository；Repository 错误透传，不重试、不执行状态迁移。
- `composition_root.rs`：在唯一装配点构造 `SqliteOperationReviewRepository` 并暴露
  `Composition::operation_review_host()`。
- 幂等与拒绝回归测试：失败事务可重试且不留记录；提交后重复 `review_id` 拒绝且不替换首次
  记录；已核验 Operation 换新 `review_id` 拒绝且不回放首次结果；拒绝后状态与资源不变。
- 架构相位：根 `Cargo.toml` 声明 `phase = 9`，`PHASE_SCOPES` 与语料同步扩展。

## 验收矩阵

| 项目 | 结果 | 证据 |
| --- | --- | --- |
| A-01 合法请求校验通过 | PASS | 本地 B-04 + PR #118 Linux CI |
| A-02 空标识 / 空白审查者 / 空白证据拒绝且不进 Repository | PASS | 本地 B-05/B-06 + PR #118 Linux CI |
| A-03 非法枚举 / epoch 溢出明确错误 | PASS | 强类型枚举约束 + 本地 B-07 + PR #118 Linux CI |
| A-04 长度边界不截断 | PASS | 本地 B-08/B-09 + PR #118 Linux CI |
| B-01 合法宿主请求委托 Repository | PASS | 本地服务测试 + PR #119 Linux CI |
| B-02 校验失败不调用 Repository | PASS | 本地服务测试 + PR #119 Linux CI |
| B-03 Repository 拒绝透传且不重试 | PASS | 本地服务测试 + PR #119 Linux CI |
| B-04 装配只在 composition root | PASS | `nature-archcheck` + PR #119 Linux CI |
| C-01 失败事务后重试无重复持久化 | PASS | 本地 C-06 + PR #120 Linux CI |
| C-02 成功后重复 review_id 拒绝且仅一条记录 | PASS | 本地 C-07 + PR #120 Linux CI |
| C-03 已核验 Operation 换新 review_id 拒绝 | PASS | 本地 C-08 + PR #120 Linux CI |
| C-04 拒绝回滚后状态与资源不变 | PASS | 本地 C-09 + PR #120 Linux CI |
| Phase 9 不新增禁止能力 | PASS | `nature-archcheck` + 代码审查 + PR #118/#119/#120 Linux CI |
| 文档事实与验证边界审查 | PASS | 本报告基于 main 源码、issue、PR、CI 与本地命令输出核对 |

## 验收命令

| 命令 | 结果 | 说明 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | PASS | 本地 Windows |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS | 本地 Windows |
| `cargo test --locked --workspace` | FAIL | 本地 Windows；`llm_effort` 5 例 loopback 超时，为既有环境噪声 |
| `cargo test --locked -p nature-core --test phase8_operation_review_repository` | PASS | 26 passed |
| `cargo test --locked -p nature-core operation_review_host` | PASS | 3 passed |
| `cargo run --locked --quiet -p nature-archcheck` | PASS | Phase 9 scope |

## CI

- PR #118 run [49813321005](https://github.com/dubbogo/nature/actions/runs/49813321005)：
  `fmt`、`clippy`、`test`、`architecture` 全部 PASS。
- PR #119 run [49815206954](https://github.com/dubbogo/nature/actions/runs/49815206954)：
  四项 PR 检查全部 PASS。post-merge main run
  [49815943347](https://github.com/dubbogo/nature/actions/runs/49815943347) 的 `test` job
  在测试与 SQLX offline metadata 步骤成功后，因 cache post-processing 失败；该 job 日志已
  不可下载，失败归因以 job step 记录为准。
- PR #120 post-merge main run
  [49817347427](https://github.com/dubbogo/nature/actions/runs/49817347427) 四项检查全部
  PASS；`test` job 的测试与 SQLX offline metadata 步骤成功，仅有 Cargo cache 上传
  annotation，不影响判定。
- Phase 9 契约合并 main run
  [49807633561](https://github.com/dubbogo/nature/actions/runs/49807633561) 四项检查 PASS。

## 已知验证边界

- 认证、授权、身份脱敏、宿主侧 `review_id` 生成与真实宿主集成未在运行时实现或验证，属于
  `NOT_RUN`；Phase 9 明确不把这些能力引入运行时。
- 未新增或验证 HTTP API、CLI、SDK、外部身份存储、认证协议、权限模型、外部副作用、
  Agent Engine、存储驱动或部署能力。
- 本地 Windows 全量测试的 `llm_effort` loopback 超时是既有环境噪声；PR Linux CI 是该路径的
  权威验证。
- Repository 测试使用受控 SQLite 数据与内存/事务夹具，不证明真实外部副作用已由人工查询核实。
