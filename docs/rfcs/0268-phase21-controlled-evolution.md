---
title: "RFC 0268: Phase 21 — Controlled Evolution L1 / L2 / L3"
description: "Phase 21 提案：定义不可自我扩权的 L1/L2/L3 能力进化契约——数据目录内的原子 Skill 写入、离线受限的工具验证、Worktree 隔离的核心变更与人工审批。"
---

简体中文 | [English](0268-phase21-controlled-evolution.en.md)

- Proposal Name: `phase21_controlled_evolution`
- Start Date: 2026-12-19
- RFC PR: [dubbogo/nature#268](https://github.com/dubbogo/nature/pull/268)
- Tracking Issue: [dubbogo/nature#221](https://github.com/dubbogo/nature/issues/221)

# Summary

Phase 21 把"能力变更"按风险分为三级，并为每一级固定一条**不能给自己扩权**的路径：

- **L1 Skill**：只写数据目录内的 Skill 文件；路径与 slug 严格校验、拒绝符号链接、
  临时文件 + 原子 rename、数据目录内独立 Git 审计仓库记录每次变更、回滚即 revert。
- **L2 Tool**：工具文件先经文件类型与入口白名单，再在**默认断网**、资源与时间受限的
  既有 Sandbox 中验证；验证前后内容摘要必须一致；显式注册与撤销。
- **L3 Core**：只在 Runtime 创建的独立 Worktree 内修改核心代码；固定 stable commit、
  变更路径策略、fmt/clippy/test/archcheck 四重门禁、人工审批；**Runtime 无权合并默认分支**。

请求的等级在创建时固定。等级变化是显式审计事件，并需要**新的**人工授权；失败或不确定
结果不得静默升级等级。所有请求、验证结果、人工决定与最终状态进入只追加的审计账本。

本 RFC 不引入新依赖，不改根 `Cargo.toml` 的依赖集合（仅把 `phase` 提升到 21 以扩展
archcheck 的已实现相位范围），不实现 Phase 22。

# Motivation

规格 §16 Phase 21 要求"优先在数据目录内完成可审计的 L1/L2 变更；只有必须修改 Runtime
核心时才进入 L3"。没有契约时，三个风险点是开放的：

1. 模型可能把一次"写 Skill"解释为"改产品源码"，从而绕过审批。
2. 工具文件在验证后可能被替换（TOCTOU），注册的就不是验证过的内容。
3. 失败的重试可能"升级"到更高等级去碰运气。

本 RFC 把规格 §17.21 的每一行固定为可测试的边界，使实现 PR 只需对照本文。

# Guide-level explanation

1. 调用方提交一个 `EvolutionRequest`，带 `tier`（L1/L2/L3）和目标描述。Runtime 校验
   目标与等级匹配（L1 的目标必须在 `skills_dir` 内；L2 的目标必须是一个待验证的目录；
   L3 的目标必须是一个补丁与路径清单），不匹配直接 `Rejected`，不写任何文件。
2. 每个等级有一条固定流水线：**校验 → 执行/验证 → 记录审计 → 终态**。任何一步失败
   都停在该步的失败终态，不进入下一步，也不改变等级。
3. L3 在门禁全部通过后进入 `AwaitingApproval`，释放资源锁，等待人工决定。批准后
   重新抢锁、校验 Worktree 快照、原子消费一次性票据，然后标记 `Applied`。
   `Applied` 的含义是"已批准且已过门禁"，**不是**"已合并"。
4. 等级变化只能由人工发起：请求携带新的授权引用，Runtime 记录 `TierEscalated` /
   `TierDeescalated` 审计事件，并让请求回到新等级的 `AwaitingApproval`。

# Reference-level explanation

## 1. 等级与状态

```rust
pub enum EvolutionTier { L1, L2, L3 }

pub enum EvolutionStatus {
    Requested,
    Validating,
    AwaitingApproval,
    Applied,
    Rejected,
    RolledBack,
    NeedsHumanCheck,
    Failed,
}

pub struct EvolutionRequest {
    pub request_id: RequestId,
    pub tier: EvolutionTier,
    pub target: EvolutionTarget,     // tier-specific payload, validated against tier
    pub stable_commit: Option<String>, // L3 only, 40-hex, captured at creation
    pub authorization_ref: String,    // non-empty; the authority that allowed this tier
    pub created_at_millis: i64,
}
```

- `target` 与 `tier` 不匹配（例如 L1 请求带了补丁）→ 创建即 `Rejected`。
- `authorization_ref` 为空 → 创建被拒绝，不写审计。
- `stable_commit` 仅 L3 允许且必须存在；L1/L2 携带 `stable_commit` → `Rejected`。

## 2. L1：数据目录内的原子 Skill 写入

- **slug**：`^[a-z0-9][a-z0-9-]{0,62}$`。不含路径分隔符、不含 `..`、不为空。
- **相对路径**：目标路径 `skills_dir/<slug>/...` 的每一段都不得为 `..`、不得为绝对路径、
  不得含 NUL；规范化后必须仍以 `skills_dir` 为前缀（逐段比较，不做字符串前缀比较）。
- **符号链接拒绝**：对目标路径的每个已存在分量做 `symlink_metadata`；任何分量是符号链接
  （Unix）或带 reparse point 属性（Windows，通过 `std::fs::metadata` 的
  `file_attributes()` 判断，不使用 `unsafe`）→ `Rejected`，不触碰目标。
- **原子写**：在目标所在目录创建同前缀临时文件（`.<name>.tmp-<request_id>`），写入内容，
  `sync_all`，`rename` 到目标。任何一步失败：删除临时文件，目标保持原样，审计 `Failed`。
- **摘要**：写入前计算内容摘要（SHA-256，与规格 §10 Canonical JSON 摘要同一 crate），写入后
  重新读取目标文件计算；不一致 → `NeedsHumanCheck`。
- **Git 审计**：`audit_repo_dir` 是位于数据目录内的独立 Git 仓库，首次使用时 `git init`。
  每次成功 L1 写入提交一个 commit `l1: <slug>`，消息体含 request_id 与摘要。
  审计仓库**只**包含审计提交，不包含产品源码；产品仓库的 `src/` 永远不是写入目标。
- **回滚**：`git revert --no-edit <commit>`，只作用于审计仓库；随后把 Skill 内容恢复为
  回滚前记录的旧摘要对应的内容（旧内容在审计仓库的上一个 commit 中）。回滚本身是
  第二个审计事件 `RolledBack`。

## 3. L2：默认断网的受限工具验证

- **文件类型白名单**：只允许 `.py`、`.sh`、`.ps1`、`.js`。任何其他扩展名（含无扩展名、
  `.exe`、`.dll`、`.so`、`.rs`、符号链接）→ `Rejected`，不启动进程。
- **入口白名单**：请求声明一个入口相对路径；该文件必须存在于待验证目录内，且在类型
  白名单内；入口不存在或越界 → `Rejected`。
- **验证**：通过既有 `Sandbox` Port 执行；`SandboxConfig.allow_network = false`，
  `cpu_count` / `memory_bytes` / `process_limit` 来自 `[evolution.l2]`，外层
  `tokio::time::timeout(timeout_millis)`。超时 → `Failed` 并清理容器（`create` 尚未返回容器 ID 的情况见 §7）。
  - 容器参数：镜像为 `SandboxConfig` 的默认值 `nature-sandbox-image`（不设配置键）；待验证目录以读写
    方式挂载为 `/workspace`，根文件系统只读、`no-new-privileges`、`--network none`；入口按扩展名固定
    解释器（`.py` → `/usr/bin/python3`、`.sh` → `/bin/sh`、`.ps1` → `/usr/bin/pwsh`、`.js` → `/usr/bin/node`）。
    镜像由运维提供，必须包含上述四个解释器并支持既有 Adapter 的启动命令 `/bin/sh -c "sleep infinity"`；
    缺少解释器表现为非零退出码，请求 `Failed`。
    目录可写是既有 Port 的能力，验证后的摘要一致性是对它的补偿控制。
  - 挂载边界：待验证目录必须位于 `data_dir` 内；Runtime 在 `create` 之前对请求给出的目录做规范化路径
    校验，不在 `data_dir` 内 → `Rejected`，不创建容器。威胁模型是误操作与非恶意脚本的越界写入，不是
    对抗恶意代码；读写挂载的风险由验证前后摘要一致性承担，摘要不一致即不注册。
  - 审计：`ValidationStarted.gate = "l2_sandbox"`；通过时 `ValidationFinished.detail` 记录通过的目录摘要，
    注册时重新计算当前目录摘要并与它比较。
- **不可用**：`SandboxError::Unavailable` → `Failed`；**没有**宿主回退。
- **摘要一致**：验证前对待验证目录做规范化摘要（相对路径排序 + 每文件内容摘要），
  验证后再算一次；不一致 → `ValidationFinished` 记录 `detail = "tampered"`，请求进入 `NeedsHumanCheck`，不注册。
- **注册与撤销**：注册条目写在数据目录内的 `tools/registry.json`（规范化 JSON），
  **只在**验证成功且摘要一致后写入。撤销删除条目。注册失败（例如磁盘错误）不留下条目。
  撤销：删除注册条目并记录 `Applied → RolledBack`（`RolledBack{commit}`，`commit` 为被撤销条目的摘要）。

## 4. L3：Worktree 隔离的核心变更

- **Worktree**：由既有 `GitWorktreeAdapter` 创建，分支 `evolution/<request_id>`，
  基于 `stable_commit`。Worktree 目录为 `worktree_root/<request_id>`（位于数据目录下），不在用户源仓库的工作区内。
  创建前若 `worktree_root/<request_id>` 已存在则 `Rejected`，不创建。创建 Worktree 必然在源仓库 `.git` 中写入两类元数据：`refs/heads/evolution/<request_id>` 与
  `.git/worktrees/<allocated>`——该目录名由 Git 分配，同名冲突时可能带后缀（如 `request11`），Runtime 不得假定它等于 `<request_id>`，而必须在创建后用 `git worktree list --porcelain` 读出实际路径并记录到请求上，后续校验与清理都用这个实际路径；Runtime **只**允许写这两处（外加 Git 自身为新引用写的 reflog `.git/logs/refs/heads/evolution/`），绝不触碰源仓库的 index、工作区文件或 `HEAD`。
- **stable commit**：创建请求时捕获，40 位十六进制。在补丁提交之前（创建 Worktree、应用补丁、运行门禁），Worktree
  `HEAD` 必须等于 `stable_commit`，否则 `NeedsHumanCheck`；补丁提交之后，审批绑定的是 `evolution/<request_id>` 这个 commit，并要求它的第一父提交仍等于 `stable_commit`。
- **补丁应用**：补丁只应用在该 Worktree；应用失败 → `Failed`。
- **路径策略**：补丁触及的每个路径必须匹配 `[evolution.l3] allowed_paths` 之一；任何
  不匹配 → `Rejected`，**门禁不运行**。Phase 22 的 Supervisor 路径
  （Supervisor crate 路径——由 Phase 22 的 RFC 固定，当前预留为 `crates/nature-supervisor/**`——以及 `tools/archcheck/tests/fixtures/v5[5-9]_*`、
  `tools/archcheck/tests/fixtures/v6*_*`）在策略层永远禁止，即使配置列出它们也拒绝。
- **门禁**：在 Worktree 内按序执行 `cargo fmt --all -- --check`、
  `cargo clippy --locked --workspace --all-targets -- -D warnings`、
  `cargo test --locked --workspace`、`cargo run --locked --quiet -p nature-archcheck`，
  每条带 `gate_timeout_millis`。任一失败 → `Rejected`，审计记录失败的门禁名。
- **提交补丁**：门禁全部通过后，把补丁以单个 commit 提交到 `evolution/<request_id>`（作者为 Runtime 标识），这样 Worktree 保持干净，后续 `git worktree remove` 不会因未提交变更而失败；审批针对的就是这个 commit。提交失败（例如 git 身份或 hook 拒绝）→ `Failed`，审计记录为 `ValidationFinished` { passed: false, detail: "commit_failed" }。
- **人工审批**：补丁提交后走既有 `ApprovalRepository::enter_waiting`（释放资源锁）；
  批准后重新抢锁、`WorktreeStateValidator` 校验快照、原子消费一次性票据（TTL 30 秒）。
  人工拒绝 → `Rejected`；快照漂移 → `NeedsHumanCheck`；两种情况 Worktree 都保留供检查。
- **不自动合并**：Runtime 没有任何通往默认分支的合并路径。`Applied` 后由人工决定
  是否开 PR / 合并。

## 5. 审计

审计账本只追加（adapter 没有 UPDATE/DELETE 路径）。事件类型：

| 事件 | 触发 | 必填字段 |
|---|---|---|
| `RequestCreated` | 请求通过校验 | request_id、tier、authorization_ref |
| `TierEscalated` / `TierDeescalated` | 人工发起等级变化 | 旧/新 tier、**新** authorization_ref |
| `ValidationStarted` / `ValidationFinished` | L1 写入、L2 验证、L3 门禁与补丁提交 | 结果（含失败门禁名）；L2 另含 `gate = "l2_sandbox"` 与通过时的目录摘要 |
| `AwaitingApproval` / `HumanDecided` | L3 审批 | decision、approver |
| `Applied` | 终态成功 | 摘要 / commit |
| `RolledBack` | 回滚完成 | 回滚到的 commit；L2 撤销时为被撤销条目的摘要 |
| `Failed` / `NeedsHumanCheck` | 失败或不确定 | 脱敏原因 |

审计内容不含 Prompt、模型输出、凭据或完整路径；路径只记录数据目录内的相对路径。

## 6. 配置

```toml
[evolution]
skills_dir = "skills"          # 相对 data_dir；规范化后必须仍在 data_dir 内
audit_repo_dir = "evolution-audit"
tools_registry = "tools/registry.json"
worktree_root = "worktrees"          # L3 Worktree 的根；规范化后必须在 `data_dir` 内且向上找不到任何 `.git`

[evolution.l2]
cpu_count = 1.0
memory_bytes = 268435456
process_limit = 128
timeout_millis = 120000

[evolution.l3]
stable_commit = "<40-hex>"      # 启动时校验格式；不校验存在性（由请求绑定）
allowed_paths = ["crates/nature-core/src/runtime/"]
gate_timeout_millis = 1800000
worktree_retention_millis = 604800000   # 终态后 Worktree 的保留时长（默认 7 天）
```

- `worktree_root` 必须同时满足两条：位于 `data_dir` 内，且从它向上查找 `.git` 必须找不到任何 `.git`（即不在任何 Git 工作区内）。当 `data_dir` 本身位于源仓库内（例如本地开发把 `data_dir` 设为仓库下的 `workspace/`）时，这两个条件无法同时满足，启动即 `InvalidConfig`，服务不进入主循环；这是刻意的 fail-fast——§4 的 Worktree 隔离承诺优先于本地开发便利，开发者必须把 `data_dir` 放在仓库外。
- 未知键、缺键、越界路径（解析后不在 `data_dir` 内）、非法 `stable_commit` → 启动即
  `InvalidConfig`，不进入服务循环。
- `allowed_paths` 不得为空；包含 Supervisor 路径 → `InvalidConfig`。

## 7. 构件归属与清理

| 构件 | 所有者 | 清理 |
|---|---|---|
| L1 临时文件 | L1 流水线 | 失败即删；成功后不存在 |
| L1 目标文件 | 数据目录 | 由回滚恢复；不自动删除 |
| 审计仓库提交 | 数据目录 | 不删除；回滚追加 revert commit |
| L2 待验证目录 | 请求方（数据目录内） | 请求终态后由调用方清理 |
| L2 Sandbox 容器 | Sandbox Port | 超时/失败/完成后先 `stop` 再 `cleanup`；Runtime 在验证期间崩溃，或 `create` 超时未返回容器 ID 时，遗留容器不做自动对账，请求停留在 `Validating`，由人工处理（见「遗留容器的人工识别与恢复」） |
| L2 注册条目 | 数据目录 | 撤销删除 |
| L3 Worktree | Runtime | 终态后保留到 `worktree_retention_millis` 到期，再由 `GitWorktreeAdapter` 清理；补丁已提交到分支，因此 Worktree 是干净的；**不删除**任何未提交内容——若 Worktree 仍有未提交变更则跳过清理并记 `NeedsHumanCheck` |
| L3 分支引用 `refs/heads/evolution/<request_id>` 与 Git 分配的 `.git/worktrees/<allocated>` | Runtime | 与 Worktree 同步清理（`worktree_retention_millis` 到期后）：先 `git worktree remove`（删除 `.git/worktrees/<allocated>`），再 `git branch -D evolution/<request_id>`（删除引用及其 reflog）；不触碰其他引用 |
| 审计行 | 数据目录 | 不删除 |

## 8. 可观测性

- 计数器 `evolution_requests_total{tier,status}`、`evolution_gate_failures_total{gate}`。
- 日志只含 request_id、tier、status 与脱敏原因。

## 9. 测试映射（规格 §17.21）

| §17.21 条目 | 测试 |
|---|---|
| L1 路径穿越 | `l1_rejects_parent_traversal_and_absolute_paths` |
| L1 符号链接 | `l1_rejects_symlinked_component_without_touching_target` |
| L1 原子替换失败 | `l1_rename_failure_removes_temp_and_leaves_target_untouched` |
| L1 Git 审计与回滚 | `l1_apply_commits_audit_and_rollback_reverts_content` |
| L1 不写产品 `src/` | `l1_never_writes_outside_skills_dir` |
| L2 默认断网 | `l2_passes_allow_network_false_to_sandbox` |
| L2 超时 | `l2_timeout_fails_and_cleans_up_without_registering` |
| L2 资源上限 | `l2_passes_configured_limits_to_sandbox` |
| L2 非法文件类型 / 入口 | `l2_rejects_disallowed_file_type_or_missing_entry_before_spawn` |
| L2 验证后篡改 | `l2_tampered_after_validation_needs_human_check_and_does_not_register` |
| L2 注册失败回滚 | `l2_failed_registration_leaves_no_registry_entry` |
| L3 stable commit | `l3_stable_commit_mismatch_needs_human_check`（同时断言提交后第一父提交不等于 `stable_commit` → `NeedsHumanCheck`） |
| L3 Worktree 隔离 | `l3_patch_applies_only_inside_runtime_worktree` |
| L3 禁止路径 | `l3_rejects_forbidden_path_before_running_gates` |
| L3 门禁失败 | `l3_gate_failure_rejected_without_requesting_approval` |
| L3 人工拒绝 | `l3_human_rejection_preserves_worktree_and_never_merges` |
| L3 未经批准合并 | `l3_has_no_runtime_path_to_merge_default_branch` |
| L1/L2 不升级 | `l1_l2_failure_never_escalates_tier` |
| 等级变化审计与重新授权 | `tier_change_requires_new_authorization_and_is_audited` |
| 不改用户源仓库 | `evolution_never_writes_user_source_checkout`（断言：除 `refs/heads/evolution/*`、其 reflog 与 `.git/worktrees/*` 外，源仓库 index、工作区与 `HEAD` 无变化）；`evolution_config_rejects_worktree_root_inside_any_git_worktree`（§6 的 fail-fast 规则） |
| Phase 22 不可变边界 | `l3_rejects_supervisor_paths_even_if_configured`；archcheck 语料 `v55_phase21_allowlist` / `v56_phase21_denied` 钉住门禁相位 |
| L2 挂载边界 | `l2_rejects_directory_outside_data_dir_before_sandbox_create` |
| 注册时重算摘要 | `l2_register_rejects_directory_changed_after_validation` |
| 仅在 `[evolution]` 已配置时装配 Docker Sandbox Adapter，且其他生产入口不可达 | `composition_assembles_l2_only_when_evolution_is_configured`、`composition_does_not_expose_sandbox_outside_l2` |

# Drawbacks

- L3 仍然需要人合并；这是刻意的，自动化合并会抹掉"人工审批"的意义。
- 审计仓库与注册表都是数据目录内的新持久化构件，需要备份策略覆盖。
- `worktree_root` 不得位于任何 Git 工作区内，因此把 `data_dir` 放在源仓库内（如 `workspace/`）的本地开发部署将无法启动；这是刻意的 fail-fast，见 §6。
- Windows 上 reparse point 判断依赖 `file_attributes()`，不使用 `unsafe`，但无法区分
  所有 reparse 类型；本 RFC 选择"一律拒绝"而不是精确分类。

# Rationale and alternatives

- **等级固定 vs 运行时自适应等级**：自适应让模型能在失败后"换个等级试试"，正是本 RFC
  要禁止的行为；固定等级 + 显式审计变化更简单、更可审计。
- **L2 宿主回退 vs 失败**：宿主回退会把验证变成"在用户机器上跑任意脚本"；失败更安全。
- **L3 自动合并 vs 人工合并**：自动合并需要 Runtime 持有默认分支写权限，与规格 §9 权限强制点
  冲突；人工合并保留最终强制点。

# Prior art

- 规格 §10 Worktree 快照与审批票据；§12 Operations Ledger 的人工核验模型；Phase 6 的
  `Sandbox` Port（Docker CLI，无宿主回退）。

# Unresolved questions

- 审计仓库的备份/导出格式留待部署 RFC；本文只固定"位于数据目录内、只追加"。

# Future possibilities

- L1 的 Skill 发现与热加载（需要与 Phase 13 Memory 目录布局对齐，另开 RFC）。
- L2 的多入口签名校验。
- L2 的只读挂载与遗留容器的命名 / 启动对账（需要扩展 `Sandbox` Port）。

# 遗留容器的人工识别与恢复

既有 Adapter 不给容器命名或打标签，`create` 超时时 Runtime 也拿不到容器 ID，因此遗留容器只能由运维按下述步骤处理：

1. 确认没有 L2 验证在进行（账本中没有状态为 `Validating` 的 L2 请求处于活动验证中，服务日志中没有正在执行的验证）。
2. `docker ps -a --filter ancestor=nature-sandbox-image` 列出该镜像的全部容器。该镜像在生产中只被 L2 使用，
   所以第 1 步成立时列出的每个容器都是遗留容器。
3. 用 `docker inspect <id> --format '{{json .Mounts}}' 读取挂载源目录，与账本中停留在 `Validating` 的 L2 请求的目标目录对照，只用于圈定"可能受影响的请求"；多个请求共用同一目录时，无法断言某个容器属于哪个请求，不要按时间就近猜测。
4. 第 1 步成立时列出的容器全部按遗留容器处理：`docker rm -f <id>` 删除；随后把所有可能受影响的请求记为 `NeedsHumanCheck`（detail = `"interrupted"`），由人工确认目录内容后决定重新请求或 `Rejected`。

# 注册表与账本不一致的人工对账

注册条目与审计账本在一次中断的注册/撤销之后可能不一致（Runtime 在补偿失败时返回
`RecoveryRequired`；进程在 rename 与账本提交之间停止时不会返回任何值）。Runtime 不自动重放、
不自动执行孤立条目；由人工按下列步骤处理，每一步都留下审计：

1. 条目存在而请求不是 `Applied`：从 `tools/registry.json` 删除该条目，并把请求记为 `Rejected`。
2. 请求是 `Applied` 而条目不存在：把请求记为 `NeedsHumanCheck`，由人决定重新注册（重新验证后再
   注册）或撤销。

# Amendments

- v1（2026-12-19）：初始提案。
- v2（2026-12-19）：作为规格 §14.1 / §17.6 所要求的修订，明确 L2 验证是 Docker Sandbox Adapter 唯一允许的生产装配，且以 `[evolution]` 已配置为前提；补充容器参数、挂载边界与威胁模型、固定解释器、审计 `gate` 与摘要绑定、遗留容器与 `Validating` 请求的人工处理语义。
- v3（2026-12-19）：L2 撤销是带审计的状态迁移：删除注册条目并记录 `Applied → RolledBack`，`RolledBack{commit}` 的 `commit` 为被撤销条目的摘要。
- v4（2026-12-19）：补充「注册表与账本不一致的人工对账」附录：条目无 `Applied` → 删除条目并记 `Rejected`；`Applied` 无条目 → 记 `NeedsHumanCheck` 后重新注册或撤销；不自动重放。
