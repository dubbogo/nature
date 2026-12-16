# nature 部署与回滚

本文描述 Phase 7 的本地部署准备。它不是云厂商生产部署手册；未在本机验证的目标一律记为
`NOT_RUN`，不得宣称生产可用。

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

默认只绑定 `127.0.0.1`。不要把服务暴露到公网；Phase 7 尚未交付 TLS、认证或反向代理配置。

## 健康检查

```powershell
Invoke-RestMethod http://127.0.0.1:8080/healthz
Invoke-RestMethod http://127.0.0.1:8080/readyz
```

`/healthz` 只证明进程仍能执行路由；`/readyz` 额外验证存储可用。返回 503 时不要转发流量。

## 验证

1. 创建、查询、取消 Task：调用 `POST/GET /api/tasks`。
2. 观察运行状态：读取 `RuntimeStatusMonitor` 快照。
3. 读取 SSE：连接 Task Watchdog 事件流。
4. 跑四条固定门禁：

   ```powershell
   cargo fmt --all -- --check
   cargo clippy --locked --workspace --all-targets -- -D warnings
   cargo test --locked --workspace
   cargo run --locked --quiet -p nature-archcheck
   ```

## 回滚

1. 停止进程并发送 Ctrl+C，等待 graceful shutdown timeout。
2. 不要删除 `NATURE_DATA_DIR`；SQLite 数据、Memory 和 Worktree 都在该目录下。
3. 替换二进制为上一个已验收提交的构建产物。
4. 用旧二进制重启并检查 `/healthz`、`/readyz`。
5. 若启动对账失败，停止扩容并保留数据目录供人工检查，不得自动重放副作用。

## 已知边界

- 外部容器平台、云部署、TLS 终止、公网 DNS 与负载均衡：`NOT_RUN`。
- 真实 ACP Engine、真实模型供应商与真实长时间运行任务：以各阶段报告为准，未运行的项目必须
  记为 `NOT_RUN`。
- 本仓库不提供容器镜像；Phase 7 契约未批准该交付物。
