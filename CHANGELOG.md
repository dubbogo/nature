# 变更日志

本项目所有重要变更都会记录在此文件中。格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

## [Unreleased]

### Added

- 引入项目规格 [docs/PROJECT_SPEC.md](docs/PROJECT_SPEC.md)：18 节中文规格，定义双引擎、双 Lane、Task 状态机、确定性资源锁、审批与安全恢复、SQLite 事件账本 / Outbox / Operations 副作用账本、崩溃对账与 Phase 0～6 交付计划。
- 引入 [docs/MATE_REUSE.md](docs/MATE_REUSE.md)：从 `reference/mate/` 借用实现的逐文件结论（直接移植 / 改造移植 / 仅参考 / 不适用）与各 Phase 落点，含 rusqlite → sqlx 的逐 API 对照。
- 引入 `reference/mate/`：OceanBase Mate 项目的只读源码快照（Apache-2.0，92 个文件 / 55 个 `.rs`），排除 `target/`、`.git/`、`.workbuddy/`，逐字节比对一致。规则见 `reference/README.md`。
- 引入 [docs/MIGRATION.md](docs/MIGRATION.md)：快照来源、提交、排除项、许可处理与复核方式。
- 重写 [AGENTS.md](AGENTS.md) 为 nature 的协作与执行规则：规格单一事实源、六边形依赖方向、Ports 纯度、原子事务、副作用账本、Phase 0 禁止项、`reference/` 只读规则与验收命令。`CLAUDE.md` 仍只导入该文件。
- 建立 `.github/`：`ci.yml`（fmt / clippy / test + 架构检查，workspace 落地前自动跳过构建类步骤）、`CODEOWNERS`、issue / PR 模板、`dependabot.yml`、`workflows/AGENTS.md`。
- 新增 `.gitattributes`：仓库文本统一 LF，`reference/**` 标记为非文本以保证快照逐字节保真。
- 引入 [docs/rfcs/](docs/rfcs/README.md)：重大设计提案的流程与模板。

### Changed

- 存储驱动定为 **`sqlx 0.9`**（`sqlite-bundled`），写事务统一 `BEGIN IMMEDIATE`；规格 §11.1 给出连接配置、迁移与 `SQLX_OFFLINE` 要求。
- `PROJECT_SPEC.md` 移入 `docs/`，规格 §3.1 目录树同步更新。
- 根许可证落款改为 `nature Authors`；`NOTICE` 记录快照归属与移植清单。
- 根级与 `.github` 的 CRLF 文件统一为 LF（`LICENSE`、`CODE_OF_CONDUCT.md`、`CLAUDE.md`、`.github/dependabot.yml`）；快照 `reference/` 保持原样。

### Removed

- 移除从上游迁入的 `Cargo.toml` / `Cargo.lock`：前者指向不存在的 `pc-mate/` 成员，后者锁定 `rusqlite` 等与本项目技术决策冲突的依赖。两者由 Phase 0 按规格 §3.1 重新创建。

### Notes

- Phase 0 尚未开始：仓库当前不含任何 Rust 源码，`cargo` 检查在 CI 中被显式跳过。Phase 0 交付物与验收命令见规格 §18。
