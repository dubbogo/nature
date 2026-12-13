# 变更日志

本项目所有重要变更都会记录在此文件中。格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

## [Unreleased]

### Added

- 编写 `README.md`，明确项目定位、架构、核心概念、一期范围、状态与恢复语义、路线图与当前状态。
- 采用 Apache License, Version 2.0 替换原有 BSD 2-Clause 许可证。
- 新增 `CONTRIBUTING.md`、`CODE_OF_CONDUCT.md`、`SECURITY.md`、`CHANGELOG.md`。
- 按 Rust 项目规范重写 `.gitignore`（`target/`、`*.rs.bk`、`*.pdb` 等）。
- 建立 `docs/` 文档体系：`docs/README.md` 索引、`docs/rfcs/README.md` RFC 流程、`docs/rfcs/0000_example.md` 模板、`docs/rfcs/0010_rust_agent_harness.md`（项目总体设计 RFC）。
- 建立 `.github/` 常用资料：`CODEOWNERS`、bug / feature issue 模板与 `config.yml`、`pull_request_template.md`（含 AI 使用声明）、`dependabot.yml`、`workflows/AGENTS.md` CI 规则。
- 新增 `AGENTS.md`（单一事实源，含"先 RFC 后实现"、架构不变量、公开内容与安全规则）、`CLAUDE.md`（仅导入 AGENTS.md）、`REVIEW.md`（评审规则）；README / CONTRIBUTING 同步接入文档体系。
- 新增 RFC 19《Codex App Server stdio 适配层（实验性）》与配套的协议快照工具 `scripts/protocol-snapshot.sh`、快照 `protocol/codex-app-server/{0.137.0,0.175.0}.json`（方法清单 + 结构指纹，`0.175.0` 由发行二进制实测）。
- 新增实验性 Codex App Server stdio 客户端（`pc-mate/src/agent_cli/app_server/`）：协议指纹预检在启动前拒绝不兼容构建、`CODEX_HOME` 未显式给出即拒绝启动、有界事件交付与丢失计数、进程组围栏（SIGTERM→SIGKILL→组静默校验）、服务端请求一律 fail-closed。尚未接入 CLI，`codex exec` 基线路径行为不变。
- 新增根 `Cargo.toml` 工作区（`members = ["pc-mate"]`、`resolver = "2"`）与根 `rust-toolchain.toml`（固定 `1.95.0`，含 `rustfmt` / `clippy`）。
- 迁入上游 `pc-mate` 应用 crate（来源提交固定为 `33d5bd32e8`，Apache-2.0），作为工作区唯一成员与 P0 验证载体。`pc-mate/` 下 56 个文件来自该提交，其中 54 个逐字节一致；白名单差异为锁文件移至工作区根、release profile 移至根 manifest、`agent_cli/mod.rs` 增加一行 `pub mod app_server;`。
- 新增 `NOTICE`（上游归属与许可）与 `docs/MIGRATION.md`（来源仓库、提交 SHA、迁入方式、差异白名单与复现校验）。
- `.github/CODEOWNERS` 增加 `/pc-mate/` 归属行。
- 新增 CI 基线 `.github/workflows/ci.yml`：PR 在 `ubuntu-latest` 上运行 `fmt`、`clippy`、`test` 三个检查，固定 Rust `1.95.0`，`macos-latest` 仅通过 `workflow_dispatch` 手动运行；权限只读，第三方 action 固定到 commit SHA。

### Changed

- 明确仓库当前阶段为文档与项目骨架，并补充：Cargo 工作区与 `pc-mate` 已落地，Harness Core 与 Mate Bundle 仍未落地。
- 清理全部历史 Docusaurus / PikiwiDB 站点文件（541 个文件）：`docs/`、`blog/`、`src/`、`static/`、`build/`、`.docusaurus/`、`package.json`、`package-lock.json`、`babel.config.js`、`docusaurus.config.js`、`sidebars.js`、`gmon.out` 及文档站部署 workflow。

### Planned (P0)

以下为设计方案中的 P0 验收项，**尚未实现**：

- 实现实验性 Codex App Server Adapter，保留 `codex exec` 作为对照与备选（RFC 19 已落地传输层切片与协议快照，尚未接入 CLI，见 Unreleased）；
- 固定 Codex 版本与受控 `CODEX_HOME`，验证 Thread / Turn、结构化结果、事件、取消、审批与 MCP；
- 覆盖无人值守失败处理、个人终端交互、旧执行 fencing、Workspace 清理、`unknown` 对账；
- P0 验证 Local MCP Bridge 与一可写尝试一 stdio App Server 进程候选；
- 产出版本化能力清单、失败场景对照报告与 Go / No-Go 决策。

[Unreleased]: https://github.com/dubbogo/mate/commits/main
