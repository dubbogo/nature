---
title: "RFC 19: Codex App Server stdio 适配层（实验性）"
description: "为 Mate 增加最短路径的 App Server 客户端：协议指纹预检、有界事件交付、进程组围栏、无人值守请求 fail-closed。"
---

- Proposal Name: `codex_app_server_stdio_adapter`
- Start Date: 2026-12-10
- RFC PR: [dubbogo/mate#19](https://github.com/dubbogo/mate/pull/19)

# Summary

面向 P0 目标版本 Codex `0.175.0`，在不引入 Codex 内部 Rust 类型的前提下，为 Mate 实现一个实验性 Codex App Server 客户端：通过 `codex app-server --stdio` 建立长连接，只覆盖 P0 必需的四类请求、四类服务端请求与六类通知，并用**协议指纹预检**代替硬编码版本号，用**进程组静默校验**保证旧执行被证明隔离后才允许替代尝试启动。

# Motivation

当前工作树没有 App Server 客户端：`pc-mate` 执行 Codex 的方式是 `codex exec --json` 一次性调用，因此没有事件流、没有 turn 取消、没有审批往返、没有 Thread 恢复。P0 的三个必答问题（收益、Harness 厚度、跨引擎边界）都要靠这条连接才能测。

现有 `codex exec` 路径能验证的只是"跑完拿最后一条消息"，它证明不了这些能力：结构化事件、中断、审批拒绝、断连恢复、进程残留。这些恰好是 RFC 0010 要求"固定版本实测"的部分。

本 RFC 的目标是让第一阶段的可测面先跑起来，同时不提前冻结 Adapter 的通用接口——接口只为这一个真实消费者存在。

# Guide-level explanation

对贡献者的可见变化：

- 新增一个**实验性**模块，只有显式选择 `appServer` 运行路径时才会加载，`codex exec` 基线路径行为不变。
- 新增 `protocol/codex-app-server/<version>.json`：每个 Codex 构建一份协议快照，记录它声明的方法清单与指纹。升级 Codex 后跑 `scripts/protocol-snapshot.sh` 生成新文件，diff 就能看出上游增删了什么。
- 启动时新增两道闸门，都在 `start()` 内、任何进程被拉起来之前：环境里没有 `CODEX_HOME` 就拒绝（不允许继承父进程的 `~/.codex`）；构建自述的协议缺 P0 必需方法也拒绝，并报出缺的方法名，而不是等到 turn 中途反序列化失败。
- 新增两类可观测失败：**不兼容的构建**（缺方法时列出缺的方法名并拒绝启动，指纹不符则降级为 `Untested` 并记录指纹）与**残留进程**（关闭后组内仍有存活，错误里带 pgid 与成员 pid，调用方不得启动替代尝试）。后者在**任何**关闭路径上都成立，包括连接先断、调用方直接 drop 的路径。

用法示例（实验性，尚未接入 CLI）：

```text
let mut client = AppServer::start(options).await?;      // 预检 + CODEX_HOME 必需 + 握手 + 回读
let thread_id = client.start_thread(&cwd).await?;       // 返回 thread id
let turn_id = client.start_turn(&thread_id, prompt).await?;  // 触发事件流
let baseline = client.dropped_events();                 // turn 前取基线
while let Some(event) = client.next_event().await { .. }
client.interrupt(&thread_id, &turn_id).await?;          // turn 级取消
client.shutdown().await?;                               // SIGTERM 组 → SIGKILL 组 → 静默校验
```

`start()` 只接受安全的调用：需要显式环境（含 `CODEX_HOME`）且通过协议预检。行为测试要驱动一个冒充引擎的 shell 脚本，两者都满足不了，因此另有一个显式的 `start_unchecked()`，它跳过这两道闸门——名字本身就是警告，而不是让 `start()` 悄悄留后门。

# Reference-level explanation

## 范围：从 191/10/88 里只取 4/4/6

协议面按 P0 目标版本 **Codex `0.175.0`** 实测（`scripts/protocol-snapshot.sh` 跑 `0.175.0` 发行二进制，488 个 schema 文件）：

| 面 | 上游规模 | 本期采纳 | 说明 |
| --- | --- | --- | --- |
| 客户端请求 | 191 | **4**：`initialize`、`thread/start`、`turn/start`、`turn/interrupt` | 其余（`plugin/*`、`fs/*`、`account/*`、`marketplace/*`…）不在一期范围 |
| 服务端请求 | 10 | **4**：`item/commandExecution/requestApproval`、`item/fileChange/requestApproval`、`item/tool/requestUserInput`、`mcpServer/elicitation/request` | 一律 fail-closed；其余 6 类直接回 `-32601` |
| 服务端通知 | 88 | **6**：`thread/started`、`turn/started`、`turn/completed`、`item/completed`、`item/agentMessage/delta`、`error` | 其余按未知通知丢弃并计数，不中断连接 |

未采纳的方法不是"以后再说"，而是**明确拒绝**：客户端收到未登记的服务端请求时回错误，避免"看起来支持、实则半懂"的行为。

同一份脚本对开发机上的 `0.137.0` 给出的对比是 112/10/64（312 个 schema 文件）。两个版本之间客户端请求 **+79**，其中 2 个是被改名的方法：`thread/rollback` → `thread/revert`、`thread/turns/items/list` → `thread/items/list`——这类改名在版本号不变的重建里也可能发生，但不可能逃过指纹。服务端请求 10→10 没有变化，服务端通知 64→88 的 24 个增量全部落在 Mate 不采纳的那 82 类里。

> 这组数字必须来自**该版本的发行二进制**，不能来自源码树的预计算导出：源码 checkout 的 `master` 比 `0.175.0` 发布多 4 个客户端请求（`fs/createUniqueDirectory`、`thread/environment/attach`、`thread/images/read`、`thread/metadata/list`，多 9 个 schema 文件）。两者都写 `"codexVersion": "0.175.0"` 时，快照就会声称发布版具备它根本没有的方法——详见 §版本判定 的 `--from-exports` 条目。

对同一个发行包实跑过一次握手，确认形状而不是只看 schema：`initialize` → `thread/start` → `turn/start` 依次被接受，`thread/start` 的 thread id 落在 `result.thread.id`，`turn/start` 的落在 `result.turn.id` 且状态为 `inProgress`（未等终态）。这与客户端解析处 `.get("thread")` / `.get("turn")` 的假设一致。另有一个反面观察：客户端发未登记的方法时上游回 `-32600` 并列出它接受的 variant，而本 RFC 在对侧（Mate 回答服务端请求）用的是标准 `-32601`——两者方向相反，不要混用。

## 协议类型来源：自有 serde 类型，不依赖上游 crate

上游 `codex-app-server-protocol` 是可复用的，但它把类型钉在某个 git revision（本次评估对象钉在 `0.150.1` 对应的 rev），而 Mate 只承诺跟随一个目标版本。因此本 RFC 采用：

- **自有类型**：只为上述 14 个方法写 `Deserialize`/`Serialize` 结构体，字段按快照生成，不 import 上游 crate。
- **前向兼容**：所有枚举带 `#[serde(other)] Unknown`，上游新增 variant 时降级为 `Unknown` 事件而不是解析失败。
- **未知字段忽略**：`deny_unknown_fields` 不用于入站消息（上游新增字段不应击穿客户端），仅用于出站配置。
- **出站帧不带版本成员**：上游 `JSONRPCRequest` 只声明 `id` / `method` / `params` / `trace`，`JSONRPCResponse` 是 `{id, result}`、`JSONRPCError` 是 `{id, error}`，其模块文档写明"neither send nor expect" `"jsonrpc": "2.0"`（`0.137.0` 的 `jsonrpc_lite.rs` 与 `0.175.0` 的 `rpc.rs` 逐字一致）。因此出站帧**不写**该成员：它此前能工作只是因为上游没有 `deny_unknown_fields`，而发送一个对端从未声明的字段，等于把可用性押在"对端将来也不会变严"上。入站方向相反——读到带该成员的帧照常处理，不拒绝。
- **禁止泄漏**：这些类型不暴露给应用或插件层；`AppServer` 对外只返回 `ThreadId`、`Event` 这类 Mate 自有概念（RFC 0010：不把 Engine 内部类型当 API）。

## 版本判定：结构指纹预检，不是版本号比对

目标版本固定为 **`0.175.0`**（`protocol/codex-app-server/0.175.0.json`）。参照实现把 `0.150.1` 写死并做两次相等校验，这有两个问题：同版本重建无法识别；跨版本只报一行"unsupported"，不告诉你缺什么。

本 RFC 改为：

1. 运行 `codex --version`，得不到可解析版本即拒绝（保留 `-alpha.N` 这类后缀，它改变协议面）。版本取 banner 里**第一个**版本形 token：脚本与 `preflight.rs::parse_version()` 必须取同一个 token，否则 `codex-cli 0.175.0 (rustc 1.90.0)` 这种带编译器版本的 banner 会让一侧记 `0.175.0`、另一侧记 `1.90.0`，快照被归到错误版本名下、实测构建从 `Known` 掉成 `Untested`，`--version` 钉子也会误报。
2. 运行 `codex app-server generate-json-schema --experimental --out <tmp>`，得到该构建自述的协议（`0.137.0` 实测 0.55 s / 312 个文件；`0.175.0` 为 488 个）。
   - 二进制装不上时（离线机、发行版未覆盖的平台），可改为读 Codex 自己签入的 `app-server-protocol/schema/precomputed/*.json.zst`：那是同一个导出器的产物，上游 CI 断言它等于重新生成的结果。快照里的 `source` 字段记录用的是哪一种（`binary` / `precomputed-exports`）。
   - **这个退路只在 checkout 正好位于发布 tag 上时才等价**。源码树通常跟的是 `master`：`3ce49efb2` 的预计算导出比 `0.175.0` 发行版多 9 个 schema 文件、4 个客户端请求（`fs/createUniqueDirectory`、`thread/environment/attach`、`thread/images/read`、`thread/metadata/list`），因为那 4 个方法在发布之后才合入。用这样的导出生成快照，指纹与 `codexVersion` 都会标错版本；`probe_a_real_build` 一跑就暴露成"同版本不同指纹"。结论：`--from-exports` 可以救急，但发布版快照必须由发布版二进制产出，或先 `git checkout` 到对应 tag 再导出。
3. 对快照计算 **结构指纹**：逐文件提取"键路径 + 数组形状 + `enum`/`const` 词表"，排序后整体哈希。
   - **不能用字节哈希**：实测同一构建连续生成两次，`codex_app_server_protocol.v2.schemas.json` 就会不同（上游从内存 map 生成，键序与数字格式不稳定）。字节指纹会把每次重启都判成"协议变了"。
   - 也不把 `description` 与数值纳入指纹：它们变动频繁但不影响兼容性，纳入只会制造噪声。
4. 与 `protocol/codex-app-server/*.json` 比对：
   - **先查必需方法**：任一缺失 → `Incompatible`，**列出缺失的方法名**，拒绝启动。
   - 方法齐全且**版本与指纹都命中**某条记录 → `Known`；
   - 方法齐全但没有任何记录命中 → `Untested`（允许运行，记 warn 与指纹，供后续补快照）。

   "先查方法"不是顺序洁癖：命中记录只说明"这个构建被测量过"，不说明"它完整"。若 `Known` 直接放行，一条缺 `turn/interrupt` 的记录会把指纹的权威借给一个不能中断的构建。同理，快照解析失败必须显式失败而不是被 `.ok()` 丢掉——否则仓库存了一份坏快照的唯一后果，是那个版本悄悄从 `Known` 降级成 `Untested`，没有任何信号。

预检由 `start()` 自己调用，不是调用方的可选步骤：把它留给调用方，等于把"文档承诺的强制点"变成"记得写就有的检查"。成本是一次 `--version` 加一次 schema 生成（`0.175.0` 约 0.4 s），摊在进程启动上，不进 turn 热路径。

生成 schema 的成本按进程启动摊一次，不进 turn 热路径。指纹的脚本实现与 Rust 实现必须给出同一结果，两条记录现在都是二进制实测：`0.137.0` 为 `sha256:10619542…`，`0.175.0` 为 `sha256:2210d8c4…`。同一构建连续生成两次得到同一个摘要（`0.175.0` 实测两轮均为 `sha256:2210d8c4…`），这是结构签名相对字节哈希的意义所在。两侧实现现在对同一个 `0.175.0` 发行包给出**同一摘要**：脚本报 488 个文件 / `sha256:2210d8c4…`，`probe_a_real_build` 报 `version=0.175.0 files=488 fingerprint=sha256:2210d8c4… outcome=Known`。方法清单按文件名在整棵 bundle 里**合并全部同名文件**后再排序去重，因此结果不依赖 `read_dir` 的返回顺序——这条对**生产者同样成立**：`protocol-snapshot.sh` 只读第一份同名 union 时，bundle 里存在版本化子目录就会整份丢掉方法，记录下来的方法清单与 `methodCounts` 变成不完整子集，而指纹摘要不受影响，于是"两侧一致"这件事本身不会报警。

## 事件交付：有界队列 + 丢失计数

参照实现的事件通道无界（命令通道有界 128），长时间 turn 下内存随事件增长。本 RFC 定为：

- 事件通道容量固定（默认 1024，可配）。
- **不阻塞读取**：读 stdout 的循环永不因消费端慢而停下——停下会让子进程写满管道后卡死。
- 溢出策略**不是丢弃了事**，也不是在流里插一条"我丢了 N 条"的标记事件。标记事件需要占用一个槽位，而它占用的正是它要通报的那个事件的位置：实测这样会导致"为了报告丢 1 条，又丢了 1 条"。改为**侧信道计数器**：
  - worker 在 `try_send` 返回 `Full` 时原子自增，不占用任何槽位；
  - 计数器**自进程启动单调累加，不按 turn 重置**——重置会把上一轮溢出的事实擦掉，也会在并发消费时丢计数；
  - 为此 API 分两半：`dropped_events()` 读累计值，`dropped_since(baseline)` 读增量。调用方在 turn 开始前取一次基线，结束时看增量；直接对累计值判非零会把历史某轮的溢出算到当前 turn 上，并让后续每个 turn 都"永久失败"。
- **语义后果**：事件缺失会让"完成"与"部分完成"不可区分，因此某轮增量非零时该 turn 必须按失败处理，不能凭剩余事件判定成功。
- **读不出来的通知也算丢失**：本层只对 6 类通知建模，标识字段（`threadId` / `turn.id` / `turn.status` / `itemId` 等）读不到时不许用空串冒充一个正常事件——空 `turn_id` 会让"turn 正常完成"与"这个负载的形状我们根本没读对"在调用方看来一模一样，而且这种偏差连丢失计数都记不到。此类通知降级为 `Event::Unknown` **并计入同一个丢失计数器**，于是"增量非零即失败"这条规则同样能拦住它。
- **未建模的通知不计入丢失**：上游新增通知是预期流量，记成丢失会让每个 turn 都判失败。区分靠"是否属于本层建模的 6 类"，两者都以 `Event::Unknown` 送达，语义差别只在计数器上。

## 请求与回复：有界等待

`write_frame` 已有 10 s 上限，回复等待原先没有：一个"接受了请求、保持存活、stdout 不关、但永不回话"的构建不会产生 EOF 也不会产生读错误，worker 会一直停在 `select!` 里，于是 `start()` 卡在 `initialize` 上、调用方卡在 `thread/start` 上，没有任何内部上界。无人值守启动承诺的是"有界"，这条路径必须有界：

- 每个客户端请求的回复等待受 `StartOptions::request_timeout`（默认 30 s）约束，超时即失败，错误点名是哪个方法没等到回复。
- 握手路径上的超时与其它启动失败走同一条路：先跑进程组围栏再把错误返回，调用方不会拿到一个"失败但进程还活着"的结果。
- 超时只放弃等待，不改写 worker 的 pending 表：迟到的回复在 worker 侧因接收端已关闭而被丢弃，超时的那次调用因此不可能被当成成功。

## 进程边界：进程组 + 静默校验（本期必须项）

参照实现的关闭路径只有 `child.start_kill()` 与 `kill_on_drop(true)`——只对直接子进程成立。而 app-server 自己会派生 shell、MCP server，孙进程在父进程退出后继续持有 Workspace 写权限。

RFC 0010 的执行契约要求"旧执行无法证明已隔离时不启动替代尝试"，所以本期把围栏做进客户端关闭路径：

1. spawn 时 `process_group(0)`（unix），让整棵子进程树落在一个可整体寻址的组里。
2. 关闭顺序：`SIGTERM` 组 → 等 `grace`（默认 5 s）→ `SIGKILL` 组 → 等 `reap`（默认 5 s）。
3. **升级条件按组判定，不按直接子进程**：leader 在 `grace` 内退出，不代表组空了——一个挂住的工具或 MCP server 完全可以忽略 `SIGTERM`。因此 `wait()` 成功之后仍要查一次组，非空就补 `SIGKILL`。把"leader 退出"当作"组已清空"，正是本层最容易写错、且专门要挡的那类推断。
4. **静默校验**：轮询确认组内无存活进程（Linux 读 `/proc/*/stat` 的 pgrp 字段；其它 unix 用 `killpg(pgid, 0)` 探测）。超时仍有存活 → 返回错误，消息里带 pgid 与存活成员列表，调用方不得启动替代尝试。
   - 非 Linux 上**只有 `ESRCH` 算"组已空"**。`EPERM` 表示组存在但本进程无权向它发信号，那是"无法证明"，必须按失败返回——把 `EPERM` 并进"没有存活成员"，等于在无法证明时给出证明，正好是 RFC 0010 要挡的情形；其它 errno 同样按"查不了"失败，而不是按"不存在"成功。
   - 非 Linux 的存活列表是**组级**判断：这条路径拿不到成员 pid，返回的是 pgid 本身，错误文案必须照实说，不能让人去找一个并不存在的进程。Linux 才是成员级列表。
5. **结论必须送达**：worker 可能先于调用方停止（引擎关掉 stdout、写帧失败、调用方直接 drop）。关闭结论因此写进一个只写一次的槽位，`shutdown()` 与内部关闭路径都从槽位读，而不是依赖"调用方还在等 reply"——槽位为空本身即判失败，绝不当作成功。

非 Linux 的静默校验按平台分别实现，不能降级为"只 kill 不再验证"——那等于把不变量降级成注释。

## 环境与凭据边界

- 复用现有 `AgentConfig::environment()` 的**白名单**语义（未知变量默认不传递），不继承父进程全量环境。参照实现默认继承 worker 环境，仅为让凭据穿过进程边界，这一点不照搬。
- `CODEX_HOME` 必须由调用方显式给出；未给出则**在 spawn 之前**拒绝启动，不隐式使用 `~/.codex`。这条闸门放在 `start()` 里而不是文档里：最自然的调用 `StartOptions::new(binary, cwd)` 默认 `env: None`，若只在"恰好传了 `CODEX_HOME` 时"才校验，缺省路径就是零检查，子进程会读到操作者自己的 `config.toml` 里的 MCP server 与 hooks。**空值等同未给出**：`CODEX_HOME=""`（配置里写了空字段，或白名单由未设置的可选变量拼出来）会被引擎当成"没有 home"而回落到 `~/.codex`，所以只判断键存在不够，值必须指向一个配置根。
- **回读校验**：`0.175.0` 的 `initialize` 响应会带回服务端自己的 `codexHome`。客户端把它与调用方给定的值比对，不一致则关闭进程并拒绝启动——这样"环境白名单真的传到位了"从假设变成观察结果，能挡住被继承的变量、`-c` 覆盖以及忽略环境的 wrapper 脚本。实测 `CODEX_HOME=/tmp/codexhome-probe` 时响应原样回显该路径，`userAgent` 同时带回 `mate-preflight/0.175.0 (…; mate-preflight; 0.1.0)`，即服务端版本与客户端自报的版本。（`0.137.0` 不返回该字段，此时跳过校验而不是拒绝启动。）
- **`-c` 不是配置隔离手段**，这一点必须写清楚，因为它最容易被当成隔离手段：`app-server --help` 原文是 "Override a legacy configuration key"，它覆盖某一个键，**不会阻止 `config.toml` 被加载**；`--ignore-user-config` 只存在于 `exec`，`app-server` 没有这个开关（`0.175.0` 实测：`app-server --help` 里 0 处、`exec --help` 里 1 处）。所以真正能控制"读到哪个配置文件"的强制点只有受控 `CODEX_HOME`；`-c` 只用于在受控 home 之上再钉具体键值。
- **引擎 stderr 是一条脱敏边界外的通道**：不 piping 是刻意的（没有 drain 任务时管道写满会卡住子进程），剩下的选择只有继承或丢弃。**默认丢弃**（`StderrOutput::Discard`），因为继承意味着 Codex 打什么就落什么，绕过 Harness 对自己的日志做的全部过滤。要看引擎诊断必须显式写 `stderr: Inherit`——与 `CODEX_HOME` 同一条理由：不安全的选项要在调用点被写出来，不能靠字段默认值碰上。

## 服务端请求策略

无人值守模式下四个服务端请求一律 fail-closed，按各自 schema 的拒绝形态回：命令审批 `{"decision":"decline"}`、文件变更审批 `{"decision":"decline"}`、用户输入 `{"answers":{}}`、MCP elicitation `{"action":"decline"}`。**不做自动批准**；参照实现存在自动审批逻辑，那属于应用策略，不能成为 Harness 默认值（RFC 0010：运行模式由调用方显式选择，不从部署位置推断）。

有两件事需要在实现里显式对待，它们不是 `0.175.0` 的新增（`0.137.0` 的快照里已经如此），而是这一层的取舍：

- 审批决定里有 `acceptWithExecpolicyAmendment` / `applyNetworkPolicyAmendment`，语义是"写入持久允许规则"。客户端只发送 `decline`/`cancel`，**永不构造带 amendment 的响应**——那等于由 Harness 代替人类给出一条长期策略。拒绝词本身也是查表得来的：`decline` 而不是直觉上的 `denied`，写错会在真实 turn 里被上游拒收。
- 未采纳的 6 类服务端请求里有 `item/permissions/requestApproval`、`item/tool/call`、`account/chatgptAuthTokens/refresh`、`attestation/generate`。一律回 `-32601` 的后果要说清：需要动态工具调用的场景跑不通（明确不支持，而不是半懂）；用 ChatGPT 账号鉴权且 token 过期时，回合会失败而不是被静默续期——这是刻意的，凭据刷新属于应用层的责任。

# Drawbacks

- 只覆盖 14 个方法，一旦 P0 场景需要恢复（`thread/resume`）或 `turn/steer`，就要扩表并重跑快照。
- 结构指纹只证明"形状与词表没变"，不证明行为没变：同一份 schema 下语义仍可能改变，所以真实 turn 的实测不能被预检替代。
- 自有类型意味着上游每加字段都要人工比对快照；这是刻意的：宁可显式升级，不要静默漂移。
- 协议生成依赖二进制自带能力。若未来构建移除 `generate-json-schema`，预检要退化为方法探测（`initialize` 握手 + 试调用）。当前实现是 fail-closed：不能自述协议的构建根本不会被 `start()` 接受。
- 引擎 stderr 默认丢弃，所以失败时看不到 Codex 自己的诊断。要看就必须显式 `Inherit`，而那等于把这条通道移到脱敏边界之外、由调用方自己承担后果。取舍是刻意的：宁可默认丢诊断，也不要默认泄字节；需要诊断的场合应当用受控 `CODEX_HOME` + 复现脚本，而不是长期打开继承。
- 同一个版本字符串下的重建（同版本、不同协议面）无法用文件名区分：`protocol-snapshot.sh` 不会静默覆盖，只能人工决定是改用别的版本号记录还是确认旧记录作废。这是刻意留给人判的一步——自动二选一会把"两个协议并存"这件事掩盖掉。
- 进程组围栏在非 Linux 上需要额外实现与实测，会推迟 macOS 支持：那条路径只能给出组级判断（`killpg(pgid, 0)`），拿不到成员 pid，且 `EPERM` 只能按"无法证明"失败。
- P0 依赖的 14 个方法在 `0.175.0` 里**都未被标 `#[experimental]`**（逐项核过 `app-server-protocol/src/protocol/common.rs`），`--experimental` 只影响客户端请求面（110 → 191），服务端请求与通知两面完全不变（10/88）。所以快照记 191 是"该构建能干什么"，而 Mate 不声明 `capabilities.experimentalApi`，"它实际被允许干什么"是 110——这两者不等，见 §Unresolved questions。快照只能说明形状现在长这样，不能保证下一版还在：真实 turn 的实测必须随每次升级重跑。
- 发行包下载受出口带宽支配：`registry.npmjs.org` 实测约 64 KB/s，411 MB 的包下到 35 MB 就超时；换 `cdn.npmmirror.com` 后 7.5 MB/s、140 s 内取完（tgz 154 MB，解包 393 MB，其中 `bin/codex` 单文件 293 MB，musl 静态链接）。`0.175.0` 的快照因此是二进制实测的；这条路径对离线机不成立，仍要靠 tag 上的预计算导出。
- 5 个实现文件位于 `pc-mate/src/agent_cli/app_server/`，而 `pc-mate` crate 本身（`Cargo.toml`、`Cargo.lock`、父模块）尚未迁入本仓库。因此在 `main` 上单独检出本 PR **无法编译**，测试证据来自"本 PR 的三个 commit 叠加待迁入的迁移代码"这一棵树；适配层接入 CI 要等迁移落地。这也是本案件只标"实验性"、且不接 CLI 的原因。

# Rationale and alternatives

| 方案 | 取舍 |
| --- | --- |
| **本 RFC：自有类型 + 结构指纹预检 + 组围栏** | 版本切换成本可控；边界可证；参照实现实测 2,152 行（含 27 个测试，其中 1 个需真实 Codex 构建）+ 2 份协议快照 |
| 直接移植参照实现的客户端 | 最快，但它把协议类型钉在 `0.150.1` rev，且关闭路径不保证后代退出，会带入两个已知缺陷 |
| 依赖上游 `codex-app-server-protocol` crate | 类型完整，但把 git revision 变成 Mate 的构建依赖，且升级要跟上游节奏 |
| 继续只做 `codex exec` | 无法回答问题；P0 结论永远拿不到 |

不做这件事的后果：P0 的 12 个 case 里，凡涉及事件、取消、审批、恢复的都无法执行。

# Prior art

- 参照实现（Apache-2.0）的 stdio 客户端：JSON-RPC 关联、乱序响应、重复 request id、断开时失败所有 pending。本 RFC 采纳这些测试场景，但替换其类型来源、事件通道与关闭路径。
- Codex 官方 `generate-ts` / `generate-json-schema`：上游自己把协议当契约发布，说明"按版本快照协议"是上游鼓励的用法。
- Codex 把导出结果签入 `codex-rs/app-server-protocol/schema/precomputed/*.json.zst`，并用 CI 断言它等于重新生成的结果。这说明"不跑二进制也能拿到权威协议面"是上游自己维护的性质，本 RFC 的 `--from-exports` 只是在复用它。
- MCP 的 stdio transport：同样是长连接 + 关联 id，但没有 turn 生命周期与审批往返，不足以覆盖。

# Unresolved questions

- **目标版本已定：`0.175.0`**。这一步落实 #3 里的版本钉子，但 #3 还包含受控 `CODEX_HOME` 的其余部分，不由本 RFC 关闭。剩余问题是要不要同时为 P0 评估机上的其它构建补快照，还是让它们走 `Untested` + 必需方法检查。
- `0.175.0` 的快照已由发行二进制产出，且 Rust 侧已复核：`probe_a_real_build` 对该二进制返回 `Known`，摘要与脚本一致，27 个测试全过（含 1 个需真实构建的）。版本升级时这件事实测仍要重跑，但"两侧算法一致"不再是假设。
- 快照要不要改用 stable 面：Mate 的 `initialize` 不带 `capabilities.experimentalApi`，服务端只会放行 stable 方法，所以记 191 个客户端请求是"构建具备"，不是"协商可得"（stable 为 110/10/88）。改成 stable 更贴事实，但必须同时去掉 `protocol-snapshot.sh` 与 `preflight.rs` 里的 `--experimental`，否则两侧摘要永远不等、真实构建只会掉进 `Untested`。P0 的 14 个方法在两面里都在，因此这是个可延后的一致性选择，不影响能否启动。
- 恢复语义（`thread/resume`）是否进 P0：影响 §范围表的第 5 个方法。
- 事件通道容量的默认值：1024 是经验值，缺真实 turn 的事件量数据。

# Future possibilities

- 多 Engine：本 RFC 的 `Event` 与围栏逻辑可以成为 `AgentEngine` 能力的第一个真实消费者，但接口冻结要等第二个引擎出现。
- 协议快照可接入 CI：升级 Codex 的 PR 自动跑 `protocol-snapshot.sh`，diff 里直接看到方法增删。
- 若上游 app-server 支持 `unix://` 传输，可评估用本地 socket 替代 stdio，以便多进程共享一个 app-server。
