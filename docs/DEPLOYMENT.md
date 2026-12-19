# nature 部署与回滚

本文描述 Phase 7 的本地部署准备与 Phase 18～20 的主服务路由装配状态。它不是云厂商生产部署手册；
未在本机验证的目标一律记为 `NOT_RUN`，不得宣称生产可用。

## 发布工件

1. 固定提交与平台：

   ```powershell
   git rev-parse HEAD
   rustc --version
   ```

2. 在仓库根目录构建发行版二进制：

   ```powershell
   cargo build --locked --release
   ```

3. 记录输出：
   - `target/release/nature.exe`（Windows）
   - `target/release/nature-archcheck.exe`（Windows）
   - Linux/macOS 对应文件没有 `.exe` 后缀。
4. 工件必须与以下三处一致：
   - `Cargo.toml` 的 `version`；
   - `git rev-parse HEAD` 输出的提交号；
   - `config/nature.example.env` 声明的配置入口。

## 启动

```powershell
$env:NATURE_DATA_DIR = "D:\nature\data"
$env:NATURE_SERVICE_BIND = "127.0.0.1:8080"
$env:NATURE_SERVICE_SHUTDOWN_TIMEOUT_MS = "10000"
.\target\release\nature.exe
```

默认只绑定 `127.0.0.1`。不要把服务暴露到公网；仓库尚未交付 TLS、认证或反向代理配置。

## 主服务路由（Phase 18～20 装配）

主服务只有 `bootstrap::build_persistent` 一个装配入口；下表的状态以该入口实际合并的路由为准，
不以库级测试为准。四种状态的含义：**contract** 规格已定义；**library** 代码已实现并有库级测试；
**wired** 已从 `build_persistent` 构建的主 Router 可达；**real integration** 已用真实外部系统验证。

| 能力 | 路由 | contract | library | wired | real integration |
| --- | --- | --- | --- | --- | --- |
| 存活 / 就绪 | `GET /healthz`、`GET /readyz` | 是 | 是 | 是 | 本地进程 `NOT_RUN` |
| Task API 与 Schema | `/api/tasks`、`/api/schema/tasks` | 是 | 是 | 是 | 本地进程 `NOT_RUN` |
| 运行状态快照 | `GET /api/status` | 是 | 是 | 是 | 本地进程 `NOT_RUN` |
| Task Watchdog SSE | `GET /api/watchdog/events` | 是 | 是 | 是 | 本地进程 `NOT_RUN` |
| Phase 20 Inbox | `GET /api/inbox`、`POST /api/inbox/{intent_id}/close`、`POST /api/inbox/{intent_id}/ignore` | 是 | 是 | 是 | 本地进程 / 真实通知通道 `NOT_RUN` |
| trusted-host status / outcome | `/api/trusted-host/retention-orchestration/...` | 是 | 是 | 是（fail-closed） | `NOT_RUN` |
| trusted-host 审计 | `GET /api/trusted-host/retention-orchestration/audit` | 是 | 是 | 是（fail-closed） | `NOT_RUN` |
| trusted-host Schema | `GET /api/schema/trusted-host/retention-orchestration` | 是 | 是 | 是 | 本地进程 `NOT_RUN` |
| 真实认证 / 授权提供方 | — | 否 | 否 | 否 | `NOT_RUN` |
| TLS 终止、反向代理、公网暴露 | — | 否 | 否 | 否 | `NOT_RUN` |
| Docker Sandbox | L2 工具验证（`[evolution]` 已配置时由 Composition 为 `L2ToolValidator` 装配，此外无任何生产入口） | Phase 21（RFC 0268 v2） | 是（库与装配；仅 fake Sandbox 的本地测试） | 仅 L2 验证；Docker 不可用即 `Failed`，无宿主回退 | 真实 Docker 集成 `NOT_RUN` |

需要如实说明的边界：

- **trusted-host 路由 fail-closed**：主服务没有认证器，装配时授权状态固定为 `Unauthorized`。
  这些路由可达（不是 404），但每个受保护请求都返回统一的 `401 {"error":"unauthorized"}`，并且在
  解析请求体、查询参数或访问仓库之前拒绝。要让宿主真正使用这些路由，必须先交付一个把认证结果映射为
  `TrustedHostAuthorizationExtractor::Authorized` 的装配，那是后续任务，不是现状。
- **SSE**：Watchdog 每次按状态机把 Task 迁移为 `Failed` 后，向所有已连接的订阅者广播
  `task_timeout` 事件，载荷只有 Task id。优雅停机时流会被服务主动结束，不会被空闲连接拖住。
  事件流对慢消费者是尽力而为：每个订阅者有有界缓冲，落后的订阅者会跳过错过的事件（不重排、不回放），
  需要精确状态的客户端应通过 Task API 重新同步。
- **运行状态快照**：只包含 Task 状态计数、队列、Engine 标识、脱敏后的资源键与最近错误；不含 Prompt、
  模型输出、凭据或路径。快照失败返回不带原因的 503。
  其中 Task Lane 的队列状态尚未接入生产装配，`queue` 块里的容量是配置常量、计数恒为 0，属于占位；
  Task 状态计数、资源与最近错误来自真实持久化状态。
- **Phase 20 Inbox**：主 Router 已装配查询、关闭与忽略路由；默认没有外部通知通道，真实通道投递
  不属于 Phase 20 验收范围。服务仍没有认证或 TLS，只能按本文的 loopback 边界运行。
- 表中的“本地进程 `NOT_RUN`”指：路由可达性、SSE 真实回环监听与优雅停机由 Composition 级测试
  （`phase18_service_router_composition`，Linux 回环）证明，但本文没有以发行版二进制做过人工启动验证。
  该测试在回环 TCP 不可用的宿主上（例如被本机网络驱动拦截的 Windows 环境）会在 A-05 用例超时失败，
  这是环境限制，不是路由行为差异。

## 健康检查

```powershell
Invoke-RestMethod http://127.0.0.1:8080/healthz
Invoke-RestMethod http://127.0.0.1:8080/readyz
```

`/healthz` 只证明进程仍能执行路由；`/readyz` 额外验证存储可用。返回 503 时不要转发流量。

## 验证

1. 创建、查询、取消 Task：调用 `POST/GET /api/tasks`。
2. 观察运行状态：`GET /api/status`，返回脱敏后的 `RuntimeStatusMonitor` 快照。
3. 读取 SSE：连接 `GET /api/watchdog/events`，事件类型为 `task_timeout`。
4. 跑四条固定门禁：

   ```powershell
   cargo fmt --all -- --check
   cargo clippy --locked --workspace --all-targets -- -D warnings
   cargo test --locked --workspace
   cargo run --locked --quiet -p nature-archcheck
   ```

## 回滚

1. 停止进程并发送 Ctrl+C，等待 graceful shutdown timeout（`NATURE_SERVICE_SHUTDOWN_TIMEOUT_MS`，默认 10 秒）。
   若后台任务或 HTTP 服务超过该期限被强制中止，等待被中止任务完成取消、以及资源释放钩子
   各自再获得一份同样长度的有界预算，整个停机最多约为 3 倍 timeout，并以非零退出码报告
   `ShutdownTimeout`；运维脚本的等待上限应按此设置。
   该上界的前提是后台任务不在 runtime 线程上做同步阻塞调用（阻塞调用应放到专用线程或
   阻塞线程池）；同步阻塞的线程无法被抢占，会按阻塞时长推迟上述预算。
2. 不要删除 `NATURE_DATA_DIR`；SQLite 数据、Memory 和 Worktree 都在该目录下。
   迁移只追加、不改写已应用的版本：若目标旧二进制不包含数据目录里已应用的更高版本迁移，
   它会因缺少该版本（`VersionMissing`）拒绝启动（fail-closed）；若已应用版本的脚本被改写，
   则因校验和不一致（`VersionMismatch`）拒绝启动。回滚前先确认该版本的迁移清单。
3. 替换二进制为上一个已验收提交的构建产物。
4. 用旧二进制重启并检查 `/healthz`、`/readyz`。
5. 若启动对账失败，停止扩容并保留数据目录供人工检查，不得自动重放副作用。

## 已知边界

- 外部容器平台、云部署、TLS 终止、公网 DNS 与负载均衡：`NOT_RUN`。
- 真实 ACP Engine、真实模型供应商与真实长时间运行任务：以各阶段 Issue 的关闭评论为准，未运行的项目必须
  记为 `NOT_RUN`。
- 本仓库不提供容器镜像；Phase 7 契约未批准该交付物。
