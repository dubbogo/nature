# Phase 6 交付报告

## 状态

Phase 6 已完成收口，可以进入 Phase 7 契约制定阶段。本报告覆盖 Axum HTTP/SSE、
Watchdog、Docker Sandbox、运行状态监控与任务管理 API，不宣称任何 Phase 7 目标已经存在。

- 验证基线 commit：`90508e637b13a24b5bd0688bbebb16dbabd84bb4`
- 合并后 main CI run：[49720438842](https://github.com/dubbogo/nature/actions/runs/49720438842)（SUCCESS）
- 收口 issue：[#74](https://github.com/dubbogo/nature/issues/74)
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- Axum Task HTTP API：创建、列表、查询与取消。
- TaskManagement Port，HTTP 层只做协议转换。
- TaskWatchdog 周期扫描、FSM 超时与取消停止。
- 顺序 Task Watchdog SSE 事件流边界。
- Docker Sandbox Adapter 与生命周期/安全约束测试。
- RuntimeStatusMonitor、运行状态快契约与持久化装配。
- TaskManager、任务校验、状态迁移与原子持久化。

## 验收矩阵

| 项目 | 结果 | 证据 |
| --- | --- | --- |
| 任务管理 API 创建/查询/列表/取消 | PASS | `phase6_task_api.rs`，PR #69 CI |
| Axum HTTP 协议转换与错误映射 | PASS | `phase6_http_task_api.rs`，PR #72 CI |
| Watchdog 周期运行、超时、错误与停止 | PASS | `phase6_watchdog_sse.rs`，PR #73 CI |
| SSE 事件顺序、类型与断开释放 | PASS | `phase6_watchdog_sse.rs`，PR #73 CI |
| Docker Sandbox 生命周期与限制 | PASS | `phase6_sandbox.rs`，PR #71 CI |
| 运行状态监控与敏感信息脱敏 | PASS | `phase6_runtime_monitoring.rs`，PR #70 CI |
| Phase 6 依赖范围与分层门禁 | PASS | `nature-archcheck`，PR #63 与各 PR CI |
| 全量静态验收 | PASS | main CI 49720438842 |

## 验收命令

- `cargo fmt --all -- --check`：PASS（main CI）
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：PASS（main CI）
- `cargo test --locked --workspace`：PASS（main CI）
- `cargo run --locked --quiet -p nature-archcheck`：PASS（本地与 main CI）
- 本地 Windows `llm_effort` loopback 测试存在既有环境超时；以同一 Head 的 CI 为行为验收依据。

## 已知验证边界

- Docker Sandbox 测试通过受控命令接缝断言实际 Docker 参数，不证明任意宿主 Docker daemon 已可用。
- HTTP API 测试使用 SQLite 与路由分发，不覆盖公网认证、TLS 或生产部署。
- Watchdog 测试使用内存仓储和短周期计时器，不覆盖长时间真实任务停摆。
- SSE 测试验证通道顺序与断开释放，尚未接入真实客户端网络断连。
- 运行状态监控读取持久化状态，不包含真实进程队列，因为生产 TaskRunner 尚未装配。

## Phase 7 入口结论

Phase 6 交付已验收。可以开始制定 Phase 7 契约，但在规格、README 与架构门禁明确
Phase 7 范围前，不得实现任何 Phase 7 模块或引入未批准依赖。
