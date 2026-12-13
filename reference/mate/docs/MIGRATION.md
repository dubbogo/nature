# 上游代码迁入记录：`pc-mate`

`pc-mate/` 不是本仓库原创代码。它是从上游项目逐字节迁入的应用 crate，作为 P0 阶段的验证载体：
Agent Harness 若要替换或包裹既有执行链路，必须先有一个真实、可构建、可测试的调用方。本文件记录
迁入来源、迁入方式、与来源的差异清单，以及任何人复现校验的方法。

迁入只做搬移：不改业务逻辑、不改模块名、不改包名与二进制名、不升级依赖、不重排目录。需要修改
`pc-mate/` 行为时，走正常的 RFC 与 PR 流程，并在 `CHANGELOG.md` 记录。

## 来源

| 项 | 值 |
| --- | --- |
| 仓库 | [oceanbase/powercontext](https://github.com/oceanbase/powercontext) |
| 提交 | `33d5bd32e85cb43f093f503a104e9997a8d4b954` |
| 路径前缀 | `pc-mate/` |
| 文件数 | 57（其中 50 个 `.rs`），另含 `Cargo.toml`、`Cargo.lock`、`rust-toolchain.toml`、`settings.example.yaml`、`docs/rfc-conformance.md`、`README.md`、`.gitignore` |
| 许可 | Apache License, Version 2.0；每个源文件保留原始版权头（`Copyright (c) 2026 OceanBase.`） |
| 迁入日期 | 2026-12-09 |

`pc-mate/Cargo.toml` 声明 `rust-version = "1.95.0"`，`edition = "2021"`；上游 `pc-mate/` 目录下没有
path 依赖，可独立解析、独立构建。

## 迁入方式

从干净检出复制，不做内容变换：

```bash
git clone --filter=blob:none --no-checkout https://github.com/oceanbase/powercontext.git
git -C powercontext checkout 33d5bd32e85cb43f093f503a104e9997a8d4b954

# 源码与配置：逐文件复制，排除构建产物与成员锁文件
rsync -a --exclude 'Cargo.lock' --exclude 'target/' \
  powercontext/pc-mate/ /path/to/mate/pc-mate/

# 锁文件：交回工作区根，内容不变
cp powercontext/pc-mate/Cargo.lock /path/to/mate/Cargo.lock
```

该流程是幂等的：重复执行不产生任何差异。`git` 历史不随迁入保留，来源追溯以本文件记录的提交
SHA 与逐文件 blob OID 为准。

## 记录在案的差异（白名单）

来源提交里存在的每个文件，除下表列出的两项改写与一项移位外，都在本仓库逐字节一致。
`src/agent_cli/app_server/` 下的 5 个文件来自 PR #19，来源提交里没有对应文件，不参与这项比对。

| 文件 | 差异 | 原因 | 证据 |
| --- | --- | --- | --- |
| `pc-mate/Cargo.lock` | 内容不变，位置改为仓库根 `Cargo.lock` | Cargo 工作区只使用根锁文件，成员目录下的锁文件会被忽略；保留两份会让解析结果出现两个可编辑入口 | 提交进仓库的 LF 内容 sha256 为 `05b3f3f21053125327cc8a3c25990a4a640ddbadf42e86c9513cf76007c76c49`（52,555 字节），git blob OID `2c27a4e57030a6ab013397e96c2ccbc874f273b5` 与来源提交 `33d5bd32` 的 `pc-mate/Cargo.lock` 相同。复核要取提交 blob，不能取工作区文件，见「校验」一节 |
| `pc-mate/Cargo.toml` | 删除文件末尾的 `[profile.release]`（`lto = "thin"`、`strip = "symbols"`），同值移入根 `Cargo.toml` | Cargo 只认工作区根 manifest 的 profile；成员 manifest 里的 profile 会被忽略并逐次告警。留在成员里等于 release 构建静默失去 LTO 与 strip | `diff` 只有这 4 行；修复前根目录 release 产物 16,406,672 字节，修复后 13,300,920 字节，与上游同提交产物（13,288,440 字节）相差不足 0.1%，`--help` / `--version` 输出逐字相同 |
| `pc-mate/src/agent_cli/mod.rs` | 新增 1 行 `pub mod app_server;` | 让父模块声明 PR #19 带来的 `agent_cli/app_server/` 适配层。没有这一行，整个模块不被编译，适配层的测试（Linux 45 个、macOS 43 个）都进不了工作区 | `diff` 只有这 1 行；适配层代码本身全部来自 PR #19，不来自本仓库的上游来源 |
| 其余 54 个文件 | 无 | — | 逐文件 blob OID 与来源一致（见「校验」一节） |

工作区根新增的本仓库自有文件不属于迁入内容：`Cargo.toml`、`rust-toolchain.toml`、`NOTICE`、
本文件。

来源提交下 `pc-mate/` 有 57 个文件。迁入后该目录有 61 个文件：其中 56 个来自来源提交（去掉成员
锁文件），54 个逐字节一致，2 个按上表改写；另有 5 个文件（`src/agent_cli/app_server/`）来自 PR #19，
不属于本次迁入内容。

## 工作区结构

```toml
# Cargo.toml
[workspace]
resolver = "2"
members = ["pc-mate"]

[profile.release]
lto = "thin"
strip = "symbols"
```

- 根 `rust-toolchain.toml` 固定 `1.95.0`，并声明 `rustfmt` / `clippy`，与 `pc-mate/Cargo.toml` 的
  `rust-version` 一致。`pc-mate/rust-toolchain.toml` 原样保留；rustup 取最近的一层配置，两者内容一致，
  不产生分歧。
- 依赖解析基线是上游 `Cargo.lock`。`--locked` 失败时不允许 `cargo update` 掩盖问题：先记录差异，
  再由维护者决定是否接受新的解析结果。
- 发布配置只在根 `Cargo.toml`：`lto = "thin"` 与 `strip = "symbols"` 与迁入前逐项相同。校验方式是比较
  `cargo build --release` 的产物体积：迁入提交上本机（macOS）为 13,300,920 字节，上游同提交为
  13,288,440 字节，差 12 KB（不足 0.1%，来自构建路径等因素，未定位到行为差异）；行为一致性由测试与
  `--help` / `--version` 输出对照覆盖，不靠体积相等来断言。当前工作区在 Linux x86_64 上为
  13,275,160 字节，与上面的数字不可直接比较：平台不同，且工作区多了 PR #19 的适配层代码。
- 构建产物只在根 `target/`（已在 `.gitignore` 中忽略）。

## 校验

```bash
# 逐文件与来源比对：比 git blob OID，不比工作区文件的 sha256
# （Windows/CRLF 检出会让每个文件的 sha256 都对不上，OID 不受换行影响）
git -C /path/to/powercontext ls-tree -r 33d5bd32e85cb43f093f503a104e9997a8d4b954 -- pc-mate \
  | awk '{print $4" "$3}' | sort > /tmp/source.oids
git ls-tree -r HEAD -- pc-mate | awk '{print $4" "$3}' | sort > /tmp/mate.oids
diff /tmp/source.oids /tmp/mate.oids
# 预期只有四类差异：来源独有 pc-mate/Cargo.lock（已移到根）、
# Cargo.toml 与 src/agent_cli/mod.rs 的 OID 变化（白名单两项）、
# 本仓库独有的 5 个 src/agent_cli/app_server/*.rs（来自 PR #19，不属于本次迁入）。

# 锁文件未变：对提交 blob 取值，不要对工作区文件取——Windows/CRLF 检出会得到另一个 sha256
git show HEAD:Cargo.lock | shasum -a 256    # 05b3f3f21053125327cc8a3c25990a4a640ddbadf42e86c9513cf76007c76c49
git rev-parse HEAD:Cargo.lock                # 2c27a4e57030a6ab013397e96c2ccbc874f273b5

# 构建、测试、格式与 lint
cargo +1.95.0 build --locked
cargo +1.95.0 test --locked
cargo +1.95.0 fmt --all --check
cargo +1.95.0 clippy --all-targets --locked -- -D warnings
```

适配层接入前的基线是 317 个测试全绿（309 个库测试 + 7 个 `tests/command_smoke.rs` + 1 个
`tests/settings_example.rs`），`fmt --check` 与 `clippy -D warnings` 无差异、无告警。迁入提交本身
已经带上 `pub mod app_server;`，所以这组数字在提交上跑不出来：把 `pc-mate/src/agent_cli/mod.rs`
里的那一行去掉再跑 `cargo +1.95.0 test --locked`，才会得到 309 + 7 + 1 = 317，且没有忽略项。带上
适配层的数字按平台见下。

适配层随 PR #19 落地后，同一组命令在当前工作区仍然全部通过。测试数取决于平台，按平台核对：

- Linux x86_64：库测试 354 个通过、1 个忽略（309 个来自上游，`agent_cli::app_server` 下 45 个通过、1 个忽略），加 `tests/command_smoke.rs` 7 个与 `tests/settings_example.rs` 1 个，合计 362 个通过、1 个忽略。
- macOS x86_64：库测试 352 个通过、1 个忽略（适配层 43 个），合计 360 个通过、1 个忽略。
- 差的 2 个来自 PR #19 适配层的平台门控，不是少了测试：`tests.rs` 的 `shutdown_kills_descendants_of_the_engine` 带 `#[cfg(target_os = "linux")]`，只在 Linux 编译；`process.rs` 的 Linux 测试模块有 4 个用例，非 Linux unix 的对应模块是 3 个。
- 忽略的是 `agent_cli::app_server::preflight::tests::probe_a_real_build`：它需要一份真实的 Codex
  构建，属于实测证据而非单元测试，运行环境见下文。

## 本地验证的前置条件

- 工具链 `1.95.0`（`rustup toolchain install 1.95.0`）。仓库根的 `rust-toolchain.toml` 会让 `cargo`
  自动选中它，无需额外指定 `+1.95.0`。
- **平台：Unix（Linux / macOS）**。在 Windows 上 `cargo build --locked` 编译失败，原因是上游
  `pc-mate/src/util.rs:216` 的 `#[cfg(windows)]` 分支把 `process_alive(pgid)` 的 `bool` 返回值交给了
  返回 `()` 的函数——这是上游 `33d5bd32` 自带的缺陷，与本次迁入和 PR #19 的适配层无关，因此按
  “只做搬移”的边界不在此处修。适配层自身的进程组围栏同样以 Unix 为前提：`pc-mate/src/agent_cli/app_server/process.rs`
  的 Unix 专用导入在 Windows 上会触发未使用告警。两处都应在独立 PR 中修，改动前不得据此声称
  Windows 受支持。
- 运行测试时不要走 HTTP 代理。`src/powercontext.rs` 的
  `a_probe_names_an_unreachable_server` 会绑定并立即关闭一个本地端口，然后断言错误信息里带有探针
  路径；经由代理时请求会拿到代理自身返回的 `502`，断言失败。直接连接时测试通过。这是测试对网络
  环境的假设，不是代码缺陷：

  ```bash
  env -u http_proxy -u https_proxy -u HTTP_PROXY -u HTTPS_PROXY cargo +1.95.0 test --locked
  ```

## 边界

- 迁入不证明 App Server 路径可行，也不证明安全边界。上游既有的防御原样保留，没有新增或删除，可用
  以下位置抽查：`src/util.rs` 的 `AttemptLease`（进程组 lease）、`src/store.rs` 的 `reserve()` 与
  `MAX_ATTEMPTS`（尝试上限与转人工）、`src/approvals.rs` 的 `ready_to_send()`（发送前状态机）、
  `src/agent_cli/codex.rs` 的 `--ignore-user-config` / `--ignore-rules`（不受用户配置影响的只读运行）。
- 适配层（PR #19）现在能被工作区编译并跑测试，但它仍没有接入 `AgentRunner`：CLI 走的还是
  `codex exec`，适配层不参与任何真实执行路径。把它接进执行闭环是另一个任务（P0-04）。
- 拆分 crate（例如 `crates/harness`）、统一风格、升级依赖都不属于迁入范围；这些改动需要独立 RFC 或
  独立 PR，并重新跑上面的校验。
- 本仓库是公开仓库，`settings.example.yaml` 只包含占位符。真实凭据不入库。
