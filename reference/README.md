# reference/ — 外部实现参考快照

本目录存放**不参与编译**的外部项目快照，仅用于给 `nature` 的实现提供可借鉴代码。
它不是 `nature` 的源码，不得被 `cargo` 构建、格式化、lint 或架构检查覆盖。

## 当前内容

| 目录 | 来源 | 提交 | 许可证 | 文件数 |
| ---- | ---- | ---- | ------ | ------ |
| `mate/` | `D:\test\github\mate`（Mate / 原 `pc-mate`） | 上游 `pc-mate` 固定于 `33d5bd32e8`；见 `mate/NOTICE` | Apache-2.0 | 92 |

快照自带上游的 `AGENTS.md`、`README.md`、`Cargo.toml`、`Cargo.lock`、`.github/`、`docs/`——**这些都是上游内容**，描述的是另一个项目，不是本仓库的结构或规则。仓库根目录同名文件已按 nature 重写，对照表见 [../docs/MIGRATION.md](../docs/MIGRATION.md)。

`reference/mate/` 是 `D:\test\github\mate` 的原样拷贝，排除 `target/`（构建产物，约 4 GB）、
`.git/`、`.workbuddy/`。除这三项外，目录结构、文件名、文件内容（含每文件 Apache-2.0 版权头）
均与源仓库一致，未做任何改写。

## 许可与归属

复制的代码来自 OceanBase 的 Mate 项目，Apache License 2.0：

- `reference/mate/LICENSE`：许可证全文。
- `reference/mate/NOTICE`：上游归属声明（PowerContext / `pc-mate`，commit `33d5bd32`）。
- 每个 `.rs` 文件保留其原有版权与许可头。

从快照移植代码进 `crates/` 时：

1. 保留文件头的 OceanBase 版权与 Apache-2.0 声明；
2. 在 `NOTICE` 中追加被移植文件的清单；
3. 改造后的文件在头注释中写明「derived from Mate `pc-mate/src/<path>`」以及改动摘要。

Apache-2.0 允许商用与修改，但**不允许去掉版权声明**，也不允许用 `nature` 的名义重新署名。

## 硬性规则

1. **不编译**：`reference/` 不在 Cargo workspace `members` 内。根 `Cargo.toml` 必须
   显式写出 `members = ["crates/nature-core", "tools/archcheck"]`，并加上 `exclude = ["reference"]`，防止
   `reference/mate/Cargo.toml` 被 cargo 当成游离 package 而报 workspace 归属错误。
2. **不修改**：快照只读。需要改造时复制到 `crates/` 再改，不要就地编辑快照。
3. **不纳入验收**：`cargo fmt --all`、`cargo clippy --workspace`、`cargo test --workspace`
   只作用于 workspace 成员；`tools/archcheck` 只扫描 `crates/` 下每个产品 crate 的
   `src/`，天然跳过 `reference/`，不要为了让它扫描这里而放宽扫描范围。
4. **不当作事实来源**：mate 的架构与本项目规格不同（单 crate、工单领域、`rusqlite`）。
   能否借鉴以 [../docs/MATE_REUSE.md](../docs/MATE_REUSE.md) 的逐文件结论为准。

## 移植清单

逐文件的「直接移植 / 改造移植 / 仅参考 / 不适用」判定，以及各自对应的 nature 目标模块与
阶段，见 [../docs/MATE_REUSE.md](../docs/MATE_REUSE.md)。
