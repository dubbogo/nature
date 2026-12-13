# 快照迁入记录：`reference/mate/`

`reference/mate/` 不是 nature 的源码。它是外部项目的**只读源码快照**，用于查阅可借鉴的实现；它不参与编译，也不参与格式化、lint 与架构检查。

## 来源

| 项目 | 值 |
| --- | --- |
| 项目 | Mate（OceanBase），上游为 PowerContext 项目的 `pc-mate` 应用 crate |
| 来源路径（Windows） | `D:\test\github\mate` |
| 来源路径（WSL） | `/mnt/d/test/github/mate` |
| 上游提交（pc-mate 迁入时固定） | `33d5bd32e85cb43f093f503a104e9997a8d4b954`，见 `reference/mate/NOTICE` |
| 许可证 | Apache License 2.0（`reference/mate/LICENSE`、`reference/mate/NOTICE`） |

## 迁入方式

整目录复制，仅排除三类内容：

```bash
# 从来源复制到本仓库（--exclude 末尾的斜杠很重要）
rsync -a --exclude 'target/' --exclude '.git/' --exclude '.workbuddy/' \
  /mnt/d/test/github/mate/ reference/mate/
```

| 排除项 | 原因 |
| --- | --- |
| `target/` | 构建产物，约 4 GB |
| `.git/` | 上游版本库，不属于快照内容 |
| `.workbuddy/` | 上游本地工作记忆，不属于代码 |

结果：**92 个文件 / 1.8 MB**，其中 55 个 `.rs`、共 36 348 行。目录结构、文件名、文件内容（含每个文件头部的 OceanBase 版权与 Apache-2.0 声明）与来源一致，未做任何改写。

快照内包含 `pc-mate/`（应用 crate 及其测试）、`docs/`（含上游 RFC）、`protocol/`（协议快照）、`scripts/`、`.github/`、`AGENTS.md`、`Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml` 等——**这些都是上游内容，不代表 nature 的结构、规则或技术选型。**

## 根目录文件怎么处理

仓库根级文件最初从该快照复制而来，随后按 nature 重写或删除。对照如下：

| 文件 | 处理 | 说明 |
| --- | --- | --- |
| `README.md` | 重写 | 改为 nature 的定位、状态、阶段路线与文档入口 |
| `AGENTS.md` | 重写 | 上游描述的是单 crate + `pc-mate` + 业务 Supervisor，与规格的六边形分层和 Phase 门禁冲突 |
| `CLAUDE.md` | 保留 | 只做 `@AGENTS.md` 导入，内容与项目无关 |
| `CONTRIBUTING.md` | 重写 | 去掉上游三项架构决策与 Supervisor 业务描述，改为规格 / Phase 门禁 |
| `REVIEW.md` | 改写 | 保留通用评审方法，业务术语改为 nature 的锁 / 审批 / 账本语境 |
| `SECURITY.md` | 保留 | 内容通用，无上游专有信息 |
| `CODE_OF_CONDUCT.md` | 保留 | 通用行为准则 |
| `CHANGELOG.md` | 重写 | 上游历史不适用于本项目，替换为 nature 的 Unreleased 记录 |
| `LICENSE` | 改写落款 | Apache-2.0 正文不变，落款 `pc-mate Authors` → `nature Authors`；上游归属仍在 `NOTICE` |
| `NOTICE` | 重写 | 记录快照归属、排除项与被移植文件清单 |
| `rust-toolchain.toml` | 保留配置 | 固定 `1.95.0` + `rustfmt` / `clippy`（符合规格 §18.3 的工具链前提），注释改为 nature 语境 |
| `.gitignore` | 改写 | 去掉上游“Mate 二进制”描述，补充 SQLite 运行期文件 |
| `.gitattributes` | 新增 | 统一 LF；`reference/**` 标记为非文本，保证快照逐字节保真 |
| `.github/**` | 重写 | CI 改为 nature 的验收命令；issue / PR 模板、CODEOWNERS、dependabot 全部改为 nature |
| `docs/README.md` | 重写 | 改为 nature 文档索引 |
| `docs/MIGRATION.md` | 重写 | 即本文件 |
| `docs/rfcs/README.md`、`0000_example.md` | 改写 | 保留通用 RFC 流程与模板，标题与「额外要求」改为 nature 语境 |
| `docs/rfcs/0010_*.md`、`19-*.md` | 移出 | 上游设计记录，只保留在 `reference/mate/docs/rfcs/`，避免被误认为 nature 的设计记录 |
| `Cargo.toml`、`Cargo.lock` | **删除** | 见下节 |
| `protocol/`、`scripts/protocol-snapshot.sh` | 未迁入根目录 | 上游专属产物，仅存在于快照中 |

根级文件里原本带 CRLF 的四个（`LICENSE`、`CODE_OF_CONDUCT.md`、`CLAUDE.md`、`.github/dependabot.yml`）已统一为 LF；`reference/mate/` 保持原样，不做换行转换。

### 为什么删除根 `Cargo.toml` 与 `Cargo.lock`

上游工作区声明 `members = ["pc-mate"]`，而 nature 没有也不会有 `pc-mate/` 目录——保留会让 `cargo metadata` / `cargo clippy` 直接报错（空虚拟工作区同样会报 "workspace has no members"）。同时上游锁文件锁定 `rusqlite`、`reqwest`、`jsonwebtoken` 等依赖，与规格 §11.1 选定的 `sqlx 0.9` 冲突，留着会误导依赖解析。

两者由 **Phase 0** 按规格 §3.1 重新创建（`crates/nature-core` 与 `tools/archcheck` 为成员，`exclude = ["reference"]`）。CI 现在是 fail-closed：workspace 清单、架构门禁或 sqlx 离线元数据缺失时直接失败，不再自动跳过构建类检查。

## 校验

```bash
# 1. 逐文件与来源比对（无输出即一致）
diff -r --exclude=target --exclude=.git --exclude=.workbuddy \
  /mnt/d/test/github/mate reference/mate

# 2. 规模复核
find reference/mate -type f | wc -l          # 92
find reference/mate -name '*.rs' -exec cat {} + | wc -l   # 36348
```

快照是**一次性冻结的副本**：上游在复制之后新增、删除或修改的文件都不会同步过来。因此上面的 `diff -r` 可能出现 `Only in <来源路径>: <文件>` 这类条目（表示上游后来多了文件），属于预期结果；除非需要重新取一份快照，否则不必处理。重新取快照时，应同步更新本节的文件数与行数，并在 `CHANGELOG` 记录。

## 边界

- **不编译**：`reference/` 不在 Cargo workspace 成员内；Phase 0 创建根 `Cargo.toml` 时必须写 `exclude = ["reference"]`。
- **不修改**：需要改造时复制到 `crates/` 再改，不要就地编辑快照。
- **不纳入验收**：`cargo fmt --all`、`cargo clippy --workspace`、`cargo test --workspace` 只作用于 workspace 成员；`tools/archcheck` 只扫描 `crates/` 下每个产品 crate 的 `src/`，天然跳过 `reference/`。
- **不作为需求来源**：mate 的架构与 nature 不同（单 crate、工单领域、`rusqlite`）。能否借用、落到哪个模块、属于哪个 Phase，以 [MATE_REUSE.md](MATE_REUSE.md) 为准。
- **许可**：移植进 `crates/` 的文件必须保留原版权头、注明 `derived from Mate pc-mate/src/<path>`，并在根 `NOTICE` 登记。
