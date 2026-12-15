# 贡献指南

感谢你关注 nature。本项目当前 **Phase 0 与 Phase 1 已交付、Phase 2 待开工**。本指南说明如何参与贡献，以及贡献必须遵守的边界。

## 贡献前必读

- **先读规格**：[docs/PROJECT_SPEC.md](docs/PROJECT_SPEC.md)。它是唯一需求事实源：状态机、资源锁、审批、副作用账本与恢复语义的权威定义都在这里，任何涉及这些边界的改动都必须与规格一致。
- **阶段门禁**：Phase 0～6 必须按顺序实施，前一阶段验收通过才能进入下一阶段（规格 §16）。不要提交属于后续阶段的实现。
- **当前阶段范围**：Phase 2 交付 MCP 与 Scoped Token 权限；SQLite Repository、Scheduler、ResourceLockManager、ApprovalGate、Chat/Task Lane 仍属于后续阶段。Phase 1 的收口证据见 [docs/PHASE1_REPORT.md](docs/PHASE1_REPORT.md)，当前进度与落点见 [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md)，依赖允许清单以根 `Cargo.toml` 的 `[workspace.metadata.nature] phase` 为准。
- **不提前固化抽象**：扩展机制由真实消费者驱动。没有消费者的通用接口、为假想第二引擎预留的抽象，通常不会被合并。
- **重大设计先记录**：涉及公共接口、持久化格式、恢复语义、信任边界或权限强制点的改动，先在 [docs/rfcs/](docs/rfcs/README.md) 提交设计，再进入实现。

## 如何贡献

| 类型 | 方式 |
| --- | --- |
| 事实纠错 / 文档改进 | 直接提 PR，说明依据（链接到规格章节或实测结果） |
| 规格歧义或漏洞 | 提 issue，引用具体章节（如 `spec §9.3`），说明歧义点与建议修法 |
| 代码贡献 | 先开 issue 对齐目标 Phase 与验收项，再提 PR |
| 借用 `reference/mate/` 的实现 | 先在 PR 中说明落点与改造点，按 [docs/MATE_REUSE.md](docs/MATE_REUSE.md) 的结论执行 |
| 安全问题 | **不要**公开 issue，按 [SECURITY.md](SECURITY.md) 私下报告 |

协作规则以 [AGENTS.md](AGENTS.md) 为单一事实源（AI 宿主共用，`CLAUDE.md` 仅导入它）；评审按 [REVIEW.md](REVIEW.md) 执行；PR 按 [.github/pull_request_template.md](.github/pull_request_template.md) 填写，含 AI 使用声明。

涉及行为变更的 PR，请在描述中回答：

1. 对应规格的哪一节、哪个验收项？
2. 属于哪个 Phase？是否越过了当前允许的范围？
3. 在哪种运行模式（个人交互 / 无人值守 / 有人值守）下验证？
4. 失败、取消、超时、`Unknown` 对账与旧执行隔离分别如何处理？
5. 是否新增权限强制点、Port 或数据库迁移？没有可验证强制点的配置应被拒绝或缩小承诺。

## 语言规则

完整规则见 [AGENTS.md](AGENTS.md)「语言规则」，投稿时至少要满足：

- **代码注释一律英文**（含文档注释、日志、错误文案、测试断言消息），源码里不写中文注释；
- **PR 标题与正文一律英文**，commit message 同样用英文；
- 改 `README.md` 必须同步改 `README.en.md`；新增或修改 RFC 必须同时提交中文与英文两份；
- 其余文档以中文为主，但结论要能被英文读者读懂。

## 开发规范（Rust）

workspace 已落地（`Cargo.toml` + `crates/nature-core`），提交代码时遵循以下约定：

- `cargo fmt --all -- --check` 无差异；`cargo clippy --locked --workspace --all-targets -- -D warnings` 无告警。
- 新增文件头两行：`// Copyright (c) 2026 nature Authors.` 与 `// SPDX-License-Identifier: Apache-2.0`（完整正文见 `LICENSE`）；从 mate 移植的文件保留原 OceanBase 版权头，并注明 `derived from Mate pc-mate/src/<path>` 与改动摘要，同时在 `NOTICE` 登记。
- 公共 API 必须有文档注释；涉及审批、权限、凭据、恢复的分支必须注明强制点与失败语义。
- 错误分类明确：领域错误用 `thiserror`，边界层用 `anyhow` 补充上下文；不用字符串匹配传递控制流。
- 外部副作用必须遵循规格 §11.5 的持久化顺序：先提交 `Executing`，才能调用；结果未知进入 `Unknown`，不自动重放。
- 日志、事件与 Trace 不得包含凭据、Token、完整 Prompt、模型输出或敏感路径。

## 提交与 PR 流程

1. Fork 仓库并创建特性分支，例如 `phase0/contracts`。
2. 保持提交聚焦：一个提交解决一个问题；提交信息说明动机而不只是改动。
3. PR 描述关联对应 issue 或规格章节，并附上实际执行的验证命令与结果。
4. 声明任何可能影响安全边界、资源归属或凭据传递的改动。
5. 合并前需通过评审；涉及信任边界的改动需要更严格的复核。

## 行为准则

参与本项目即表示同意遵守 [行为准则](CODE_OF_CONDUCT.md)。

## 许可证

贡献默认按 [Apache License 2.0](LICENSE) 授权；提交即表示你有权如此授权，且不附加额外条款。详见 LICENSE 第 5 节。
