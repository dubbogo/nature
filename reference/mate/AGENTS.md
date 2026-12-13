# Repository Guidelines

本文件是仓库协作规则的**单一事实源**，适用于所有 AI 宿主与人类贡献者。CLAUDE.md 只导入本文件；要改规则请改这里。

## Project Structure & Module Organization

`Mate` 是独立的 Rust Agent Harness 项目，以 Codex App Server 作为首个执行引擎。

- 根目录放项目级文档与工作区清单：`README.md`、`LICENSE`、`CONTRIBUTING.md`、`CODE_OF_CONDUCT.md`、`SECURITY.md`、`CHANGELOG.md`、`AGENTS.md`、`CLAUDE.md`、`REVIEW.md`、`NOTICE`、`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`。
- `docs/` 是文档的唯一存放位置：`docs/rfcs/` 放重大设计提案（含 `0000_example.md` 模板、流程说明与已提交 RFC）。
- `.github/` 放 CODEOWNERS、issue / PR 模板、dependabot 与 CI 规则（`.github/workflows/AGENTS.md`）。
- `protocol/` 放协议快照（`protocol/codex-app-server/<version>.json`），由 `scripts/protocol-snapshot.sh` 产出；快照是受版本约束的记录，不要手改。
- `scripts/` 放仓库级工具脚本。
- 根 `Cargo.toml` 是工作区定义（`resolver = "2"`），`rust-toolchain.toml` 固定工具链 `1.95.0`；`Cargo.lock` 只在根目录，成员目录不持有锁文件。
- `pc-mate/` 是从上游项目逐字节迁入的应用 crate（bin `pc-mate`、lib `pc_mate`，Apache-2.0，保留原版权头），是 P0 的验证载体。来源提交、迁入方式与差异白名单见 [docs/MIGRATION.md](docs/MIGRATION.md)。不要在 `pc-mate/` 里顺手重构、改名或升级依赖：改动其行为要独立 PR 并配回归测试。
- `pc-mate/src/agent_cli/app_server/` 是 RFC 19 的实验性 Codex App Server stdio 适配层（5 个文件），尚未接入 `AgentRunner`，CLI 走的仍是 `codex exec`。
- Harness Core、Mate Bundle **尚未落地**；拆分 crate 或冻结 Adapter 接口之前先有 RFC，不要凭想象描述不存在的模块。
- 工作区命令（根目录执行，Unix 平台）：`cargo build --locked`、`cargo test --locked`、`cargo fmt --all --check`、`cargo clippy --all-targets --locked -- -D warnings`。新增命令先确认可用再写入本节。Windows 当前编译不过（上游缺陷），见 [docs/MIGRATION.md](docs/MIGRATION.md) 的平台边界。

## Highest-Priority Rule: RFC Before Features

**添加任何新功能前，先在 `docs/rfcs/` 增加 RFC 设计并完成评审，再开始实现。** 这是本仓库最重要的规矩。

- 需要 RFC：新的公共 API / 集成边界 / 扩展机制；持久化格式、恢复语义、兼容性变更；信任边界或权限强制点变化；移除已发布功能；改变核心架构的大重构。
- 不需要 RFC：bug 修复、文档改进、小范围内部重构。
- 流程与模板见 [docs/rfcs/README.md](docs/rfcs/README.md) 和 [docs/rfcs/0000_example.md](docs/rfcs/0000_example.md)。RFC 描述设计意图，不是已发布行为。
- 一个 PR 直接实现重大功能却没有 RFC 时，维护者有权要求先补 RFC 再继续评审。
- 项目总体设计见 [RFC 0010](docs/rfcs/0010_rust_agent_harness.md)；新提案不得静默改写其中定义的实现契约，需提交新 RFC 或后续 PR。

## Architecture Invariants

以下是项目架构约束：

1. **App Server 优先，Core 复用兜底**：通过公开协议复用 Codex 执行能力，不以长期维护 Codex Fork 为主线。能力缺失先记录缺口与替代方案，再评估复用 Core 的成本。
2. **Harness / Plugin / Application 分工**：Harness 管执行生命周期、Workspace、事件、策略、观测；Plugin 提供能力；Application（Mate Supervisor）拥有 Case、Assignment、业务审批、对外动作与业务调度。
3. **Profile + Bundle 组装应用**：只有 Plugin 不够；必须通过 Profile 把多个 Bundle 组装成独立应用。
4. **从真实应用验证抽象**：先跑通 Mate 真实链路与失败场景，再固化通用接口；不为假定的第二引擎提前冻结接口。
5. **安全与恢复以实际强制点为准**：Prompt、manifest、Git worktree 或单独进程都不是完整安全边界。

执行与状态契约：

- 每项事实只有一个权威 owner：业务状态归 Supervisor；执行尝试与恢复元数据归 Harness；Thread 历史归 Engine；Workspace 资源归明确指定的管理者。
- 旧执行无法证明已隔离时，不启动写入同一 Workspace 的替代尝试（fencing）。
- 对外写入结果未知进入 `unknown`，由对账流程处理，不自动重发；不假定外部 API 支持恰好一次执行。
- 运行模式由调用方显式选择（个人交互 / 无人值守 / 有人值守），不从部署位置推断审批策略。
- 一期只承诺个人终端与单组织内部服务；多租户、不可信插件、租户级隔离不是一期范围。

## Design and Implementation

- 从当前契约和相关 RFC 出发；只按任务需要改公共 API，不做无关重构。不要为了让实现走捷径而弱化行为测试。
- 领域规则留在拥有它的服务或应用层；适配层只做输入输出转换，不发明新的领域行为。
- 把不变量、算法、协议编码、状态转换等内聚职责提取为 helper。只有调用方共享同一契约与失败语义时才共享代码；相似语法或几行重复不足以抽取。
- 身份与状态转换必须显式。重试、持久化状态与恢复要与承诺的幂等和交付语义一致：成功的写入必须在其支持的读路径上可用。
- 刻意选择兼容策略：不支持的格式可在接收或写入前明确拒绝；支持的格式必须贯穿序列化、持久化、回读与复用。定义既有记录与版本冲突的处理。
- 权威记录与派生投影分开；重建派生状态必须保留精确身份与历史证据，不用今天的解释静默覆盖旧数据。
- 在预期规模下核算工作与存储成本；增量操作上的全集合扫描或重写要在声称性能收益前实测。
- 评审改动用 [REVIEW.md](REVIEW.md)。

## Coding Style & Naming Conventions

Rust 代码落地后遵循：

- `cargo fmt --all --check` 无差异；`cargo clippy --all-targets --locked -- -D warnings` 无告警。
- 每个 Rust 源文件带 Apache-2.0 头；不要跨 crate 伸手拿不属于本 crate 的职责。
- 公共 API 必须有文档注释；涉及审批、权限、凭据、恢复的分支要注明强制点与失败语义。
- 错误分类明确；不要用字符串匹配传递控制流，不要把 Engine 内部 Rust 类型暴露为应用或插件 API。
- 注释只写非显而易见的意图，不复述代码。

## Testing Guidelines

- 测试保护可观察行为或具体回归；复杂度本身不是加测试的理由。
- 聚焦的行为测试走公开接口；跨组件验收场景保持对内重写稳定。
- 修复可能复现的缺陷时加回归测试，保留先前错误的可观察行为。
- 不要冻结实现细节（import 图、模块归属、依赖列表、缓冲区大小、私有调用顺序或次数），除非它们表达外部预算或幂等保证。
- 运行聚焦检查后按受影响行为扩大范围。mock、桩和脚本直调只验证本地处理，不代表真实 Engine、真实宿主或外部服务已验证；在 PR 中如实说明验证边界。

## Public Documentation Content

这是公开仓库，合并的内容是永久公开记录。文档、RFC、示例、代码注释、PR 与 issue 文本都必须对外部读者可读：

- 不写客户、用户、合作方或内部项目名称，改用中性表述。
- 不链需企业 SSO 的内网文档、私有文档 ID、内部聊天或工单链接。
- 引用只用公开的 GitHub issue / PR / RFC 或上游公开文档；需求不公开时在文中概述相关部分。
- 若未来增加多语种文档，必须在措辞、字段标签与引用上保持同步，脱敏也要同步应用到所有语种。

## Security, Logs, and Observability

- 日志、事件与 Trace 排除凭据、提示内容、模型输出、向量与不必要的敏感路径；按需采集并控制基数。
- 配置和凭据经明确的执行上下文或凭据提供边界获取，避免隐式全局唯一凭据；子进程只获得完成任务所需访问能力。
- 从 P0 起关联 Task / Session / Execution / Workspace 与 Engine 事件；观测粒度以上游固定版本实际暴露的事件与 Harness 实际控制的调用为上限，不声称拥有无法获取的链路。
- 安全漏洞按 [SECURITY.md](SECURITY.md) 私下报告，不开公开 issue。
- 不提交密钥、本地虚拟环境、缓存或生成产物。

## Commit & Pull Request Guidelines

- 提交标题用约定式提交的短标题，例如 `feat: add rfc process`、`docs: import ai collaboration rules`、`chore(github): add issue templates`。
- PR 要链接相关 issue 或 RFC，说明动机，概述行为 / API / 文档 / 测试变化，指出面向用户或破坏性变更，列出验证命令，并填写 `.github/pull_request_template.md` 要求的 AI 使用声明。
- 报告验证时说明被测 commit 与具体检查；更早的绿色运行或上游失败后被跳过的 job 不代表当前改动通过。

## Generated Files and Deliverables

- 生成文件（如未来的 API 产物、锁文件派生内容）不要手改；改源头后重新生成。
- 交付物写成自包含的最终态工件：直接吸收反馈，不要提及草稿、版本、评审轮次或被推翻的决定，除非用户明确要求变更记录。
- 页面元数据与正文用字面 UTF-8 文本，中文直接写汉字，不用 Unicode 转义；序列化文档元数据到 JSON 时保留非 ASCII 文本。

## CI Workflows

新增或改动 CI job、runner 选择、依赖安装与缓存前，先读 [.github/workflows/AGENTS.md](.github/workflows/AGENTS.md)。CI 基线已建立：`.github/workflows/ci.yml` 在 PR 上使用 `ubuntu-latest` 运行 `fmt`、`clippy`、`test` 三个检查，固定 Rust `1.95.0`；`macos-latest` 仅通过 `workflow_dispatch` 手动运行。CI 只自动化本文件记录的本地命令。
