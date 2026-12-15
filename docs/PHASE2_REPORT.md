# Phase 2 交付报告

## 状态

Phase 2 实现与测试交付完成。本报告不把进程内测试表述为真实外部工具、持久化撤销状态或
生产 ToolExecutor 验证。

- 验证 commit：待本 PR 合并后回填
- 收口 PR：待本 PR 合并后回填
- CI run：待本 PR 合并后回填
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- `InternalToolRegistry`：注册名称、描述、Lane 范围、权限级别、副作用与所需 scopes；
  拒绝非法名称、重复注册与不符合 Chat 只读约束的 side-effect 声明。
- `ScopedTokenManager`：CSPRNG 生成不透明 Bearer Token；Task / Lane / scopes / TTL 绑定；
  支持 Task / Chat 撤销与 Task 状态驱动撤销；定义后续持久化撤销查询边界。
- `McpServer`：基于官方 `rmcp` SDK 的本地 IPv4 loopback Server；通过请求元数据携带
  Scoped Token；暴露阶段按 Lane、scope 与 HardDeny 过滤；执行阶段验证 Token、工具注册、
  Lane、scope 并调用 Permission Handler。
- 请求身份：Task / Lane 绑定取自 Token 记录，不信任客户端传入的 `taskId`；工具参数仅
  保留 `sessionId` 与 `arguments`。
- 关闭语义：`McpServerHandle::shutdown` 先取消 accept 循环与连接令牌，再等待 accept 任务
  与所有已接受连接任务退出。

## 验收矩阵

| 项目 | 结果 | 证据 | 边界 |
| --- | --- | --- | --- |
| 工具元数据与非法 scope 拒绝 | PASS | `tool_registry.rs` 单元测试 | 不执行工具 |
| Token 生成 / 过期 / 撤销 / Task-Lane-scope 隔离 | PASS | `scoped_token.rs` 单元测试 | 撤销状态仍在进程内，持久化留 Phase 4 |
| 匿名 listing / 调用拒绝 | PASS | `mcp_server.rs` 集成测试 | 内存 duplex 传输 |
| Task / Chat scope 过滤 | PASS | `mcp_server.rs` 集成测试 | 内存 duplex 传输 |
| 暴露与执行双重权限 | PASS | `mcp_server.rs` 集成测试 | Permission Recorder 测试桩 |
| Chat Token 可调用只读工具并进入权限层 | PASS | `mcp_server.rs` 集成测试 | 允许后显式返回未配置执行 |
| 跨 Lane 工具调用拒绝 | PASS | `mcp_server.rs` 集成测试 | 内存 duplex 传输 |
| 无效 Token 不泄露工具注册状态 | PASS | `mcp_server.rs` 集成测试 | 错误文案统一 |
| 真实 MCP Client / 外部工具执行 | NOT_RUN | 未接入生产 ToolExecutor | Phase 2 规格边界 |
| 持久化 Token 撤销 | NOT_RUN | `RevocationState` 仅定义 Port | Phase 4 存储 Adapter |

## 验收命令

- `cargo fmt --all -- --check`：PASS（本 PR 本地）
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：PASS（本 PR 本地）
- `cargo test --locked -p nature-core --test mcp_server -- --test-threads=1`：PASS（5 个测试）
- `cargo run --locked --quiet -p nature-archcheck`：PASS（本 PR 本地）
- `cargo test --locked --workspace`：FAIL（本 PR 本地）——仅既有 `llm_effort` 回环测试在
  Windows 当前命令环境 5 秒超时；其余测试通过。该失败与本次 MCP 改动无关，不能作为
  阶段通过证据，待 CI 以干净环境复核。

## Phase 3 入口结论

上述完整验收命令在 CI 通过前，不得声明 Phase 2 收口完成。生产 ToolExecutor 与持久化
撤销状态本来就是规格中的后续阶段边界，不是 Phase 2 的验收阻塞项。Phase 3 仍不得提前
实现持久化、审批流或后续阶段模块。
