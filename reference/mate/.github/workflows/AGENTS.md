# Writing CI workflows

本仓库为 Rust 项目，CI 基线已由 `.github/workflows/ci.yml` 落地。新增或改动 workflow 时遵守以下约定：

- **先有、后自动化**：CI 只自动化已经存在的本地命令。命令尚不存在时，先建立命令和文档，再加 workflow。
- **复用 setup 与 cache**：共享的 Rust toolchain / cargo cache 步骤集中维护，不在每个 job 复制粘贴安装逻辑。保留依赖版本与 hash，支持 cache miss 与上游回退。
- **固定工具链**：Rust 构建、测试与 lint 固定同一工具链版本；Cargo 工作区落地后须提交 `Cargo.lock`，会解析依赖的 `cargo build` / `test` / `clippy` 带 `--locked`（`cargo fmt` 不支持该选项）。
- **本地可复现**：CI 里的每个检查都应能在本地用同一条命令跑出相同结果。报告验证时说明 commit 与具体 job；更早的绿色运行不代表当前改动通过。
- **失败要诊断，不要绕开**：区分排队、依赖下载、进程启动与测试执行时间。不要靠反复重跑、削弱断言、盲目加超时或加并发上限来掩盖问题。
- **不提交凭据**：密钥只走 GitHub Secrets / OIDC，不进脚本、日志或 artifact。workflow 中调用的第三方 action 固定到版本或 commit SHA。
- **权限最小化**：`permissions` 显式声明，默认只读；部署类 workflow 单独提升。
- **推迟安全边界判断**：CI 的绿色结果只证明被测命令通过，不代表真实 Engine、真实宿主或外部服务已被验证；在 PR 中如实说明实际验证范围。
