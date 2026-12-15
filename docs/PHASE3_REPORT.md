# Phase 3 交付报告

## 状态

Phase 3 原始实现已合入；后续复核发现 Chat 取消传播、Engine panic 后 Session 释放、
TaskLane 克隆生命周期与 Scheduler 停止语义存在缺口，由后续修复 PR
[#44](https://github.com/dubbogo/nature/pull/44) 跟踪。本报告区分原始验收记录与后续复核，
不把 mock Engine / TaskRunner 表述为真实外部工具或生产宿主验证。

- 验证 commit：`37cb4d96f8856ecb61defdacd5a9446446430967`
- 收口 PR：[#36](https://github.com/dubbogo/nature/pull/36)
- 合并 commit：`23781310bf45fe59366ad90d01aaa83083f05230`
- CI run：[49468715513](https://github.com/dubbogo/nature/actions/runs/49468715513)（fmt / clippy / test / architecture 全部 SUCCESS）
- 本地验证环境：Windows，`rustc 1.95.0`

## 交付物

- `ChatSessionPool`：复用既有 Chat Session；同一 Session 的第二个活动 Prompt 立即返回
  `SessionBusy`，不排队；不同 Session 可并发。
- `ChatLane`：执行层拒绝 Task-only 或有副作用的工具；允许派发 Task 到 Task Lane。
- `TaskLane`：Fast / Workspace / Heavy 三级队列，默认并发上限 4 / 2 / 1；FIFO +
  资源冲突跳过；后续非冲突任务不被阻塞；`CancellationToken` 支持。
- 原始报告的调度清理声明：任务完成释放资源与并发名额；取消任务出队并返回 `Cancelled`；
  Scheduler 不 abort 已运行任务，取消由 Runner 协作传播。后续探针证明原始 Head 的停止与
  排队取消行为不符合该声明，详见「后续复核更正」。

## 验收矩阵

| 项目 | 结果 | 证据 | 边界 |
| --- | --- | --- | --- |
| Chat 写操作执行层拒绝 | PASS | `phase3_lanes.rs` | Mock ToolExecutor |
| Chat 到 Task 派单 | PASS | `phase3_lanes.rs` | Mock TaskRunner |
| 同 Session 第二个 Prompt 立即 SessionBusy | PASS | `phase3_lanes.rs` | Mock Engine |
| SessionBusy 不排队 | PASS | `phase3_lanes.rs` | Mock Engine |
| 前一个 Prompt 结束后可继续 | PASS | `phase3_lanes.rs` | Mock Engine |
| 不同 Session 并发 | PASS | `phase3_lanes.rs` | Mock Engine |
| Chat / Task 取消 | 原结论被证伪 | 后续探针：Chat 未调用 Engine `cancel()`；驻留 Scheduler 时排队取消不唤醒 | Mock Engine / Runner |
| Scheduler 停止不 abort 已运行任务 | 原结论被证伪 | 后续探针：停止或 drop 最后一个 lane 后运行任务结果被丢失 | Mock Runner |
| 三类队列并发上限 | PASS | `phase3_lanes.rs`（可配置上限 1 验证同路径） | Mock Runner |
| 冲突任务跳过 | PASS | `phase3_lanes.rs` | Mock Runner |
| 防饥饿 | PASS | `phase3_lanes.rs` | Mock Runner |
| 四条静态验收命令 | PASS | CI 49468715513 | Linux CI |

## 验收命令

- `cargo fmt --all -- --check`：PASS（CI）
- `cargo clippy --locked --workspace --all-targets -- -D warnings`：PASS（CI）
- `cargo test --locked --workspace`：PASS（CI）
- `cargo run --locked --quiet -p nature-archcheck`：PASS（CI）

本地 Windows 全量测试中既有 `llm_effort` 回环测试仍超时；Phase 3 聚焦测试、clippy 与
架构门禁本地通过。全量验收以 CI 为准。

## Phase 4 入口结论

原始报告据此进入 Phase 4。后续复核证明上述行为验收存在缺口，因此「完整验收通过」只保留为
原始 CI 记录，不再作为行为正确性的结论；修复与复验由 PR #44 跟踪。Phase 4 仍不得提前实现
Phase 5+ 的 Context、Memory 或 Worktree 管理模块。

## 后续复核更正

以下结论针对原始验证 commit `37cb4d96f8856ecb61defdacd5a9446446430967`，不是对修复后
Head 的重新判定：

- Engine Turn panic 后，Session 活动标记未释放，后续 Prompt 永久返回 `SessionBusy`。
- Chat Prompt 取消只让调用方观察到 `Cancelled`，没有调用 Engine 的 `cancel()`。
- 任一并存的 `TaskLane` 克隆被 drop 都会发送停止命令；最后一个 lane 被 drop 或 Scheduler
  停止时，运行中任务会被中止，结果调用方收到通道关闭错误。
- 排队任务在驻留 Scheduler 中被取消时没有唤醒调度器，`run_until_idle` 可能持续等待。

PR #44 增加对应回归测试，并把 Scheduler 停止定义为协作式语义：不再启动排队工作，运行中任务
由 Runner 响应取消或自然完成，调度器等待其交付结果后再退出。PR #44 合并前 Head
`38c45c10cdf30b1dd650653fdc0f4819b3b48305` 的本地针对性 Phase 3 测试与 CI 通过；
全仓验收命令与 CI 归属见对应 PR 记录。更早的绿色运行不替代当前 Head 的验收。

## 调度与取消的第二轮复核

PR #44 合入后的 main `be4117c3c88e87e3e2e06ba5540c0c0c8dafcc72` 仍有以下缺口。
新增回归测试先在该基线的产品代码上独立执行，而不是只验证修复后的实现：

- 普通空闲会让仍在持有句柄的 Scheduler 退出，后续提交直接报告 `task scheduler is stopped`。
- `submit()` 后立即调用 `run_until_idle` 时，已接受但尚未被 Scheduler 接收的工作可能被停止并返回
  `Cancelled`。
- 同一启动批次只读取既有类别占用；两个非冲突 Heavy 任务的实测峰值并发为 2，而配置上限为 1。
  同资源任务在该基线保持峰值 1，因此对应测试是既有资源修复的防回归保护，不是该缺陷的 RED。
- Runner panic 后只回收运行表项；相同 Task ID 与资源的后续任务仍被旧占用拒绝。
- Linux CI run [49559519885](https://github.com/dubbogo/nature/actions/runs/49559519885)（main
  `be4117c`）与 [49560221498](https://github.com/dubbogo/nature/actions/runs/49560221498) 均复现
  `chat_cancellation_cancels_the_engine_turn_once`：取消与结果同时就绪时，`ChatPrompt::wait`
  可能返回 Engine 结果而非 `Cancelled`。

对应修复由 PR [#46](https://github.com/dubbogo/nature/pull/46) 跟踪：Scheduler 普通空闲保持存活；
提交在发送前登记 pending，并由接收命令精确消费；排空 pending、队列与运行表后才发送停止命令；
同批选择计入类别占用但不为未启动任务预占真实名额；Runner panic 转换为 `EngineUnavailable`，
在交付结果前释放全部调度占用；`ChatPrompt::wait` 使用取消优先的 `select!`，不改变 `result()` 语义。
运行中任务的 shutdown 取消仍由 Runner 协作响应，停止路径不 abort 或脱离内部 Runner 任务。

PR #46 的修复 Head `5434fff6d2e4efe1d6f3437c591fd3541d7f3cec` 又经多线程复审发现两条收尾竞态：
旧任务的运行表 guard 可能删除观察结果后重新提交的同 ID 新任务；Stop 最后一次接收与退出之间也可能接受一个
未结算的 Submit。后者在该 Head 上用 64 个独立 lane 的有界回归测试复现：已接受提交收到通道关闭导致的
`EngineUnavailable`，而不是规定的 `Cancelled`。后续修复让运行表 guard 校验 `Arc` 实例身份，并在观察到
Stop 时立即关闭接收侧、继续结算所有已缓冲 Submit；关闭后的发送失败会精确回滚 pending。
