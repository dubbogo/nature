# Phase 1 交付报告

## 状态

Phase 1 实现与测试交付完成。固定验收命令以收口分支实际运行为准；本报告不把 mock / shell
夹具的通过表述为真实 Engine 或真实模型供应商验证。

## 交付物

- `EngineRegistry`：注册、id 形态校验、重复注册拒绝与按 id 查找。
- `RouterEngine`：Chat / Task Lane 路由，显式配置 fallback，仅创建路径降级并发布事件。
- ACP Engine：子进程隔离、握手超时、stderr 有界捕获、秒退诊断、TERM→KILL 进程回收。
- ModelProviderEngine：OpenAI 兼容流式解码、工具调用循环、`reasoning_effort` 能力协商。
- 统一取消：LLM 请求、流式响应、Tool Loop、Session Turn 与 ACP 命令通道传播。
- 装配：`composition_root.rs` 登记 ACP preset 与命名 LLM provider；无审批流时权限 fail-closed。

## 验收矩阵

| 项目 | 结果 | 证据 | 边界 |
| --- | --- | --- | --- |
| ACP 子进程秒退 | PASS | `tests/acp_process.rs` | Unix shell 夹具 |
| ACP 握手超时 | PASS | `tests/acp_process.rs` | Unix shell 夹具 |
| ACP stderr 捕获 | PASS | `tests/acp_process.rs` | 8 KiB 截断边界在单元测试 |
| ACP 超时后子进程清理 | PASS | `tests/acp_process.rs` | Unix shell 夹具 |
| 工具名归一化 | PASS | `tests/tool_name.rs` | Phase 2 权限执行点尚未接入 |
| SSE 跨 Chunk UTF-8 | PASS | `stream.rs` 单元测试与 `llm_turn_semantics.rs` | FakeProvider |
| Tool Loop | PASS | `tests/llm_tool_loop.rs` | 脚本化 ToolExecutor |
| Cancellation 传播 | PASS | `llm_turn_semantics.rs`、`engine_router.rs` | FakeProvider / Mock Engine |
| 失败 Turn 历史隔离 | PASS | `llm_turn_semantics.rs` | FakeProvider |
| `length` / `content_filter` | PASS | `llm_turn_semantics.rs` | FakeProvider |
| `reasoning_effort` 降级 | PASS | `llm_effort.rs`、`mock_engine_set_effort.rs` | Mock / 配置声明 |
| 真实 ACP Engine | NOT_RUN | 未启动 Claude Code / Codex ACP | 需要真实宿主与凭据 |
| 真实模型供应商 | NOT_RUN | 未调用真实 OpenAI 兼容端点 | 需要供应商凭据与费用授权 |

## 验收命令

以下结果以收口 PR 的 CI 与本地实际输出为准：

- `cargo fmt --all -- --check`
- `cargo clippy --locked --workspace --all-targets -- -D warnings`
- `cargo test --locked --workspace`
- `cargo run --locked --quiet -p nature-archcheck`

已知本机差异：Windows 本机 `llm_effort` 曾出现 FakeProvider loopback 5 秒超时，CI 同套件
通过。该差异按环境问题记录，不作为阶段验收通过证据；最终以 CI 与至少一个干净本地环境为准。

## Phase 2 入口结论

在上述四条验收命令全部通过，且团队接受真实 Engine / 供应商 `NOT_RUN` 边界后，Phase 1 可
关闭并进入 Phase 2 设计与实现。Phase 2 仍不得引入本报告未批准的依赖或提前实现后续阶段模块。
