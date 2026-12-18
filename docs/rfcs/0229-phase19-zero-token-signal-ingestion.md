---
title: "RFC 0229: Phase 19 — 0-Token Signal Ingestion"
description: "Phase 19 提案：定义确定性目录与 Feed 信号感知契约，不消耗模型 Token。"
---

简体中文 | [English](0229-phase19-zero-token-signal-ingestion.en.md)

- Proposal Name: `phase19_zero_token_signal_ingestion`
- Start Date: 2026-12-18
- RFC PR: [dubbogo/nature#229](https://github.com/dubbogo/nature/pull/229)
- Tracking Issue: [dubbogo/nature#219](https://github.com/dubbogo/nature/issues/219)

# Summary

Phase 19 提案定义一个确定性的本地轮询器 `SignalWatcher`：它按固定周期观察受控目录
与 HTTPS Feed，把变化写成持久化的 `ExternalSignal`，然后停止。整条路径不创建 Engine
Session、不调用模型、不调用工具、不发送通知、不创建 Task，因此 Token 用量为零。

本 RFC 固定信号模型、`SignalSourcePort`、目录与 Feed 两个 Adapter 的安全边界、轮询与
取消语义、SQLite 游标与去重，以及 0-Token 的证明方式。实现由后续 issue 承接。

# Motivation

用户希望 Runtime 能“注意到”外部变化（一个目录里出现新文件、一个 Feed 有了新条目），
但不希望为此持续消耗模型 Token，也不希望一个未经审视的信号直接触发动作。Phase 19
把“感知”和“理解 / 行动”拆开：感知是确定性的、可审计的、零 Token 的；显著度、静默、
通知与 Task 创建属于 Phase 20 及之后。

两个信号源都面向用户可控的输入，因此各有一个必须关死的边界：

- 目录：路径逃逸与符号链接逃逸，否则“观察一个目录”会变成“读取任意文件”。
- Feed：SSRF，否则“订阅一个 URL”会变成“让服务访问内网或云元数据端点”。

# Guide-level explanation

配置声明若干信号源。每个源有一个稳定的 `source_id`、一个类型（`directory` 或 `feed`）
和类型相关的参数。服务启动时校验全部配置，任一非法则启动失败，不带病运行。

`SignalWatcher` 为每个源独立计时：默认每 5 分钟轮询一次，最小 10 秒。一次轮询依次
是“取出该源的游标 → 源 Adapter 返回“未变化”或“新游标 + 条目列表” → 在一个写事务里
写入信号并推进游标”。轮询未结束时下一次计时不会开始，所以慢请求不会重入。

同一条目被重复看到时（重启、游标回退、多个源指向同一文件）不会产生第二条信号：
信号的唯一键由源、条目标识与内容摘要组成。

关闭时取消令牌中断休眠与进行中的轮询；未提交的批次整体丢弃，下次启动从上一个已提交
游标继续，不产生半批状态。

# Reference-level explanation

## 1. 信号模型与 Port

契约位于 `contracts/signals.rs`，只使用领域类型与基础类型（规格 §4.6）：

```rust
pub enum SignalSourceKind { Directory, Feed }

pub struct SignalSourceId(String);   // 配置中的稳定标识，`[a-z0-9_-]{1,64}`
pub struct ExternalSignal {
    pub source_id: SignalSourceId,
    pub key: String,                 // 源内稳定的条目标识
    pub content_digest: [u8; 32],    // 内容字节流的 SHA-256
    pub headline: String,            // ≤ 512 字节的人读摘要；不含正文
    pub observed_at_millis: i64,     // 首次观察到的 epoch 毫秒
}

pub struct SourceCursor {
    pub value: String,               // 源自定义的不透明游标
    pub validators: ConditionalValidators, // Feed：ETag / Last-Modified；目录为空
}

pub enum SourcePoll {
    Unchanged,
    Changed { cursor: SourceCursor, entries: Vec<ExternalSignal> },
}

#[async_trait]
pub trait SignalSourcePort: Send + Sync {
    async fn poll(&self, cursor: Option<&SourceCursor>) -> Result<SourcePoll, SignalSourceError>;
}
```

`SignalSourceError` 是分类错误：`InvalidConfig`、`ForbiddenTarget`（逃逸 / SSRF）、
`TooLarge`、`Timeout`、`Transport`、`Malformed`、`BudgetExhausted`、`Cancelled`。
控制流不依赖字符串匹配。

Phase 19 不持久化条目正文。正文如何进入上下文（是否摘要、是否再读取原文件）由
Phase 20 的 RFC 决定；本阶段只保证“哪条内容变了”可被去重地识别。

## 2. 目录信号源

- 配置：`root`（绝对路径）。启动时对 `root` 做 `canonicalize`，并要求它是一个真实目录；
  `root` 本身若是符号链接则拒绝（`symlink_metadata`），祖先不做限制，因为部分系统的
  临时目录本身就位于符号链接之下。canonical 路径是运行期唯一的比较基准。
- 遍历只跟随目录项，**不跟随任何符号链接**：每个条目先取 `symlink_metadata`，是符号
  链接即计为 `skipped_symlink` 并跳过；随后对“规范根 + 相对路径”做 `canonicalize` 并
  要求结果仍以规范根为前缀，否则计为 `skipped_escape`。因为遍历从不解引用链接、
  从不拼接 `..`，路径逃逸没有可达路径。
- 预算：每次轮询最多 10,000 个文件、单文件最多 1 MiB、合计最多 64 MiB；三个上限均可
  配置。超限文件计为 `skipped_too_large`，不产生信号；合计预算耗尽时本次轮询停止并
  返回 `BudgetExhausted`，已处理部分照常提交，剩余文件留到下次。
- 游标：`value` 为当前文件清单（排序后的相对路径）的 SHA-256；SQLite 另存每个文件的
  `(rel_path, mtime_millis, len, digest)` 状态。每次轮询对清单内的文件**都重新计算
  摘要**，不依赖 mtime + 长度判断变化，所以“mtime 相同、内容不同”必然被识别。
- 条目键为相对路径（`/` 分隔、UTF-8）。首次轮询没有游标，当前所有非空文件各产生一条
  信号作为基线。文件被删除不产生任何事实；同名重建时摘要相同则被去重，不同则产生
  一条新信号。内容为空的文件不产生信号。
- `headline` 取文件名，超过 512 字节截断。

## 3. Feed 信号源

### 3.1 协议与格式

- 只接受 `https` 且带主机名的 URL；拒绝 userinfo、fragment 与非 443 端口，除非端口
  在配置里显式给出。`http` 一律拒绝。
- 格式只支持 **JSON Feed 1.1**（`application/feed+json`，或带该媒体类型的
  `application/json`）。Atom / RSS 需要引入 XML 解析依赖并承担实体展开等 XML 特有
  攻击面，本阶段不引入新依赖，留待单独 RFC。
- 响应体上限 1 MiB。`Content-Length` 超限时直接以 `TooLarge` 拒绝；没有
  `Content-Length` 时按流读取并在超过上限时中止。

### 3.2 SSRF 边界

- 客户端构建时 `redirect(Policy::none())`、`no_proxy()`、`https_only(true)`，
  DNS 解析通过 `dns_resolver` 注入一个校验解析器：它先解析，再对**每一个**返回地址
  做拒绝判断，任一地址非法则整个解析失败（不“挑一个合法的连”），连接只会使用已通过
  校验的地址，因此不存在“校验后再解析”的竞态。
- 主机是 IP 字面量（含 IPv4 映射的 IPv6 字面量）时不会经过解析器，所以配置加载与每个
  重定向跳转都先直接对字面量做同一套拒绝判断；主机名与 IP 字面量两条路径共用一个
  `is_forbidden_address` 判定，表驱动测试同时覆盖两者。
- 拒绝集合：未指定地址、回环、私有（10/8、172.16/12、192.168/16）、链路本地
  （169.254/16，含云元数据地址）、CGNAT（100.64/10）、组播、保留段，以及 IPv6 的
  `::1`、`fc00::/7`、`fe80::/10`、组播与 IPv4 映射地址（先解出 IPv4 再判断）。
- 重定向：不自动跟随。3xx 最多手动跟随 3 跳，每个 `Location` 先解析为绝对 URL，再
  完整重做协议、主机与 DNS 校验；任一跳失败即 `ForbiddenTarget`。条件请求头只在与
  保存校验器的 URL 完全相同时发送，跨源跳转不携带。

### 3.3 条件请求与超时

- 每个源持久化 `ETag` 与 `Last-Modified`；请求携带 `If-None-Match` / `If-Modified-Since`，
  `304` 即 `Unchanged`。
- `200` 时保存新的校验器。没有校验器的源退化为比较响应体摘要，摘要不变即 `Unchanged`。
- 每次请求（含重定向跳转与读体）总超时 8 秒，`RequestBuilder::timeout` 与连接超时
  同时设为 8 秒；超时是 `Timeout`，不重试，下次轮询再试。

### 3.4 条目

- 条目键优先 `id`（JSON Feed 要求 `id` 全局唯一且不变），缺失时退化为 `url`，再缺失
  则以 `content_html`/`content_text` 的 SHA-256 作为键；三者皆无的条目计为
  `skipped_no_identity`。
- `content_digest` 为条目对象规范序列化后的 SHA-256；同一 `id` 内容被修改会得到新摘要，
  从而产生一条新信号。
- `headline` 取 `title`，截断到 512 字节。正文不进入信号，也不进入日志。

## 4. 轮询、重入与取消

`runtime/signal_watcher.rs`，配置结构 `WatcherTiming` 沿用 `PublisherTiming` 的构造方式：
默认 `poll_interval = 300 s`；低于 10 秒、或为 0，构造即返回 `InvalidTiming`，启动失败。

```text
loop {
    select! { _ = token.cancelled() => break, _ = sleep(interval) => {} }
    select! {
        _ = token.cancelled() => break,          // 丢弃未提交的批次
        outcome = source.poll(cursor) => persist(outcome),
    }
}
```

每个源一个任务。计时在轮询完成之后才开始，所以同一源不会重入。取消时正在进行的
HTTP 请求随 future 一起丢弃。目录的读取与哈希是同步文件 IO，放在 `spawn_blocking` 里
按文件执行，不在 Runtime 工作线程上阻塞；取消时等待正在读的那一个文件结束（≤ 1 MiB），
所以退出上界是一次有界读取。取消后定时器不再唤醒任何任务。

## 5. 持久化、游标与去重

迁移 `0010_signal_ingestion.sql`：

```sql
CREATE TABLE external_signals (
  source_id    TEXT NOT NULL,
  key          TEXT NOT NULL,
  content_digest BLOB NOT NULL,
  headline     TEXT NOT NULL,
  observed_at_millis INTEGER NOT NULL,
  token_class  TEXT NOT NULL DEFAULT 'zero' CHECK (token_class = 'zero'),
  PRIMARY KEY (source_id, key, content_digest)
) WITHOUT ROWID;

CREATE TABLE signal_source_state (
  source_id   TEXT PRIMARY KEY,
  cursor_value TEXT NOT NULL,
  etag         TEXT,
  last_modified TEXT,
  body_digest  BLOB,
  last_polled_at_millis INTEGER NOT NULL
);

CREATE TABLE signal_source_files (
  source_id TEXT NOT NULL, rel_path TEXT NOT NULL,
  mtime_millis INTEGER NOT NULL, len INTEGER NOT NULL, digest BLOB NOT NULL,
  PRIMARY KEY (source_id, rel_path)
) WITHOUT ROWID;
```

Port `SignalRepository::commit_poll(source_id, signals, cursor_state)` 在一个
`BEGIN IMMEDIATE` 事务内插入信号（`ON CONFLICT DO NOTHING`）并替换源状态与文件状态，
返回新插入条数。信号与游标同事务提交：重启后要么都生效，要么都不生效，不会重复生成
已确认信号，也不会丢失已写入的信号。查询全部为运行期查询，`.sqlx/` 保持为空，与
Phase 4 以来的做法一致。

`token_class` 在 Phase 19 只允许 `zero`；Phase 20 若引入会消耗 Token 的信号类型，必须
通过迁移放宽约束，不能静默写入。

## 6. 依赖

不新增 crate。唯一变化是 `nature-core` 对 `tokio` 启用 `net` feature：校验解析器需要
`tokio::net::lookup_host`，而该 feature 目前只在 dev-dependencies 中。`reqwest` 自身已
通过 hyper 启用 `net`，因此 `Cargo.lock` 不变，`nature-archcheck` 的依赖允许清单不受
影响；实现 PR 仍须在规格 §15.2 的 Phase 19 行注明这一 feature 变化。

已对照本机 `reqwest 0.12.28` 源码核实：`redirect::Policy::none()`、
`ClientBuilder::{dns_resolver, no_proxy, https_only, connect_timeout}`、
`RequestBuilder::timeout`、`Response::{content_length, bytes_stream}` 与
`reqwest::dns::{Resolve, Name, Addrs, Resolving}` 均为公开 API（核实日期 2026-12-18）。

## 7. 生产装配与可观测

- `build_persistent` 在配置了至少一个信号源时构造 `SignalWatcher` 并通过
  `ServiceLifecycle::with_task` 接入；零个源时不启动任务。
- 日志只出现 `source_id`、耗时、各类计数（`inserted` / `unchanged` / `skipped_*`）与错误
  分类；不出现文件内容、Feed 正文、URL 的 query 部分、凭据或敏感路径。
- 路由、Task、Operation、Outbox 在 Phase 19 不因信号而发生变化；信号只是表里的新行。

## 8. 测试映射（规格 §17.19）

计划测试文件 `tests/phase19_signal_ingestion.rs`，用可注入的 `WatcherTiming` 与可控时钟，
不等待生产间隔：

| 规格用例 | 计划测试 |
| --- | --- |
| 轮询默认值、10 秒最小值 | `defaults_are_five_minutes`；`nine_seconds_is_rejected` |
| 慢请求防重入 | `slow_source_is_not_polled_concurrently`（源内计数器，断言最大并发为 1） |
| 取消 | `cancel_during_poll_discards_the_batch`；`cancel_while_idle_exits_promptly` |
| 重启恢复 | `restart_resumes_from_committed_cursor`（重建 watcher，断言无重复行） |
| 目录逃逸 | `escape_via_parent_segment_is_skipped`；`root_through_symlink_is_rejected` |
| 符号链接 | `symlinked_entry_is_skipped` |
| 超限文件 | `oversized_file_is_skipped_without_signal` |
| 删除 / 重建 | `recreated_same_content_is_deduplicated`；`recreated_new_content_is_new_signal` |
| 相同 mtime 不同内容 | `same_mtime_different_content_is_detected` |
| Feed 304 | `not_modified_is_unchanged` |
| ETag 更新 | `changed_etag_yields_entries` |
| 超时 | `slow_feed_times_out_without_retry` |
| 响应过大 | `oversized_body_is_rejected`（含无 `Content-Length` 的流式用例） |
| 重定向 | `redirect_is_revalidated_per_hop`；`redirect_to_private_host_is_rejected` |
| 内网 / 元数据地址、非法协议 | 表驱动用例覆盖回环、私网、链路本地、`169.254.169.254`、IPv4 映射、`http`、`file` |
| 重复输入 | `duplicate_input_yields_one_row`；`two_sources_same_file_yield_two_rows` |
| 0-Token | `watcher_never_touches_engine_or_tools` |

0-Token 证明由两部分组成：

1. 行为：组合根注入探针 Engine / Router / Tool Registry（任何调用都记录并 panic），
   运行若干轮询后断言探针零调用，`sessions`、`operations`、`outbox` 行数不变，
   `external_signals.token_class` 全部为 `zero`。
2. 结构：`runtime/signal_watcher.rs` 与两个 Adapter 的 `use` 列表不包含 engine、
   模型提供方或工具注册表；评审以此为准。

# Drawbacks

- 每次轮询重新哈希目录内全部文件：对 10,000 × 1 MiB 的上限而言最坏约 64 MiB 读取
  （受合计预算约束）。换来的是不依赖 mtime 的确定性，代价可接受。
- 只支持 JSON Feed：大部分现有 Feed 是 RSS / Atom，首版可订阅的范围有限。
- 启用 `tokio` 的 `net` feature 让产品 crate 多出一块网络原语，尽管它只被校验解析器使用。
- 内容改回曾经出现过的摘要（A → B → A）不会产生新信号：唯一键把“回到旧内容”也视为
  已确认信号。Phase 19 接受这一点，换取严格去重。

# Rationale and alternatives

- **用 inotify / ReadDirectoryChangesW 替代轮询**：拒绝。两平台语义不同，且事件丢失后
  仍需要全量对账；轮询更简单，也更容易证明确定性。
- **用 mtime + 长度判断变化**：拒绝。规格明确要求识别“相同 mtime 不同内容”。
- **解析后校验 IP、再由客户端自行解析**：拒绝。存在校验与使用之间的竞态；校验必须在
  解析器内部完成。
- **允许最多 N 次自动重定向**：拒绝。重定向是最常见的 SSRF 绕过点，逐跳校验成本很低。
- **引入 XML 解析依赖以支持 Atom / RSS**：推迟。收益明显，但它是一个新依赖与一类新
  攻击面，应在独立 RFC 中评审。
- **存储条目正文**：推迟。Phase 19 的消费者只需要“变了什么”，正文的摘要与 DLP 规则
  属于 Phase 20。

# Prior art

轮询循环、可注入计时与“后台任务随取消令牌有界退出”沿用 Phase 18 Outbox Publisher 的
做法；SQLite 写事务沿用 Phase 4 的 `BEGIN IMMEDIATE` 规则；迁移编号顺延 Phase 18。

# Unresolved questions

- Atom / RSS 支持：需要决定是否引入 XML 解析依赖，以及对应的实体展开防护。
- Feed 的条件校验器按源保存；若同一 Feed 被配置为两个 `source_id`，两者各自请求。
  是否合并为同一上游的共享缓存不在本 RFC 范围。

# Future possibilities

Phase 20 在本契约之上定义显著度、静默与 Inbox；后续 RFC 可以增加 Atom / RSS、按平台的
文件系统事件通知作为轮询的“提前唤醒”提示，以及把信号暴露为只读查询。
