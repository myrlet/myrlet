# 运维

读完本指南，你将能够检查 Hub 与 Worker 是否健康、观察集群、找到日志与数据、安全地 drain 或停止 Worker，并诊断最常见的故障。底层状态模型由[架构契约](../../architecture/README.md)定义；完整命令由 [CLI 参考](../../../skills/myrlet/references/cli.md)定义。

## 健康与就绪

`GET /health` 和 `GET /v1/health` 是未认证的存活探针。它们在 Hub 开始提供服务后应答。

调度就绪是另一项事实。只有当 Worker 在线且已批准时，它才准备好接收工作：

```bash
myrlet --json list workers
myrlet --json show worker:<worker-id>
```

待批准的 Worker 可以健康且已连接，同时不领取任何工作。断开的 Worker 不能证明其正在运行的 Harness 已停止。

## 观察集群

```bash
# 只读运维概览
myrlet --json stats

# 全局观察
myrlet --json list tasks --status queued
myrlet --json show '<task-id>'
myrlet --json eligibility '<task-id>'

# 跟踪失效事件
myrlet --json watch
```

`stats` 报告在线/离线/待批准的 Worker 数量、各状态的任务数量，以及 queued 积压（`count`、`oldestQueuedForMs`、`dependencyReady`）。`dependencyReady` 只表示依赖条件；它忽略连接性、批准、Slot 和 capability，因此不是可领取性判定。

SSE 行是失效提示，不是权威状态。行动前重新读取 Snapshot 或任务详情。`410 CursorExpired` 表示请求的事件游标落在保留窗口之外；CLI 会重新读取 Snapshot 并从其 `eventCursor` 继续。内置 Web UI 渲染相同的只读集群与任务视图，用于可视化监控和 Admin 管理；任务变更和飞行中的 `append` 仍保留在 `myrlet` 上。

## 恢复 Admin 访问

Admin 凭据是每设备且可吊销的。如果最后一个 Admin CLI 凭据丢失，或共享 Web 登录凭据丢失或泄露，请在 Hub 主机上通过 `$MYRLET_HOME/hub/admin.sock` 使用 Hub Local Root 恢复（只接受操作系统管理员；受支持主机上的 UID 0）：

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list devices --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet approve device:<request-id> --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate webtoken --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate password --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke --all --local
```

`revoke --all --local` 会移除所有远程 Admin CLI 凭据、清除共享 Web 登录凭据和所有浏览器会话，并使待处理的 Device Authorization 请求失效；它不会触及 Worker 凭据。`rotate password --local` 会在回显关闭的情况下读取两次新 passphrase，可替换 token 或 passphrase。之后通过运行 `myrlet login` 并通过 Local Root 批准来重新配置远程 Admin 访问。在容器中，请在 Hub 容器内以 UID 0 运行相同命令，例如 `docker exec --user 0 --env MYRLET_HOME=/var/lib/myrlet <hub-container> myrlet revoke --all --local`。在一体化镜像中，入口自己的 Admin 凭据保存在仅 root 可访问的 `MYRLET_ADMIN_HOME`（`/var/lib/myrlet-operator`）中，而不是共享数据根中。

## 数据所在位置

| 要检查 | 查看位置 |
| --- | --- |
| 任务、Activity、Progress、最新 Result | `MYRLET_HOME` 下 Hub 的 `hub/hub.sqlite` |
| Admin CLI 凭据 | Hub 的 `hub/hub.sqlite`（`admin_credentials`）只保存 SHA-256 验证器；明文凭据只存在于操作者的 `$MYRLET_HOME/credentials.json`（`0600`）、显式的 `MYRLET_ADMIN_TOKEN` 或 CLI 内存中 |
| 共享 Web 登录凭据 | Hub 的 `hub/hub.sqlite`（`hub_settings.web_admin_token_hash`）只保存其验证器——随机 token 为 SHA-256，选定 passphrase 为加盐 PBKDF2；Myrlet 从不持久化或记录明文 |
| 浏览器会话凭据 | Hub 的 `hub/hub.sqlite`（`web_admin_sessions`）只保存每个 opaque 会话的 SHA-256 验证器；会话值本身只存在于浏览器的 HttpOnly `myrlet_admin` cookie 中 |
| 原始 Harness stdout/stderr | 领取的 Worker，`worker/tasks/<taskId>/events.jsonl` 和 `stderr.log` |
| Worker 身份和凭据 | 领取的 Worker，`worker/credentials.json`（`0600`） |
| 配置 | `hub/hub.yaml`、`worker/worker.yaml` |

Hub 和 Worker 把日志写入 `stdout`/`stderr`，交给 supervisor（`systemd`、`launchd`、Docker）。布局和文件权限由[存储、配置与运行时状态](../../architecture/storage.md#data-root-myrlet_home)定义。

## Drain 与关闭

**Drain** 会让 Worker 退出轮转而无需停止它。向 Worker 进程发送 `SIGUSR1`。在 drain 状态下，Worker 忽略唤醒且不接受新 claim，但保留其 WSS 会话、心跳、取消处理和飞行中的任务，直到它们完成。Drain 仅存在于内存中；重启会清除它。规则由 [Drain 模式](../../architecture/worker-protocol.md#drain-mode)定义。

**关闭**会停止进程。收到 `SIGTERM` 或 `SIGINT` 时，Hub 停止接受变更并最多用 `shutdownTimeoutMs` 排空飞行中的请求；Worker 关闭 WSS、停止接受 claim、最多用 `shutdownTimeoutMs` 排空活动工作、回收自己拥有的进程组，并在不伪造 `finished` 报告的情况下退出。当你只想停止接收新工作时，drain 是更温和的步骤。

## 故障排查

| 症状 | 检查 |
| --- | --- |
| 刚配对的 Worker 从不领取工作 | 批准仍处于待处理状态。运行 `list workers`，然后 `approve worker:<id>`；用 `show policy` 确认门禁策略。 |
| Worker 离线 | 检查 Worker 进程及其 Supervisor 日志。Hub 在缺失帧超过固定租约 TTL 后将 Worker 标记为离线；缺失心跳不能证明执行已停止。 |
| 任务一直处于 `held` | `show <task-id>` 列出 `blockedBy`。完成前置条件或编辑依赖。取消前置条件不会释放依赖者。 |
| 任务一直处于 `queued` | `eligibility <task-id>` 报告缺失的 capability、在线且符合条件的 Worker 数量，以及软偏好匹配情况。Slot 数量和 capability 是硬约束；偏好不是。 |
| 没有 Progress 或 Result | Hub Prompt 要求 Progress，并把 Result 视为可选，但两者都不是存活信号或成功/失败判定。检查 Worker 本地的 `stderr.log`、运行记录和 `activity <task-id>`。 |
| Worker 报告出现 `409 StaleWrite` | Worker 使用了已被取代的连接 token。它会用当前 token 重新连接并重试；参见[当前连接](../../architecture/worker-protocol.md#current-connection)。 |
| `409 StaleObservation` | Progress 或 Result 写入携带的 `observedAtMs` 比已存储值更旧。较新的值保留；Worker 推进其时间戳。 |
| `410 CursorExpired` | SSE 游标早于保留的事件窗口。从当前 Snapshot 的 `eventCursor` 重新开始。 |
| Hub 无法启动 | 另一个进程持有 `hub/hub.lock`。错误会指出其 PID。不要删除活动锁；停止另一个进程。 |
| Worker 无法启动 | 另一个进程持有 `worker/worker.lock`，或 `MYRLET_HOME`/`worker.yaml` 未通过路径、符号链接或权限检查。Myrlet 会安全失败，而不是更改操作者文件。 |
| `SECURITY ERROR: Co-located Hub detected` | Worker 的 `MYRLET_HOME` 也持有 Hub 状态。请在独立的数据根上运行 Worker，或设置 `MYRLET_WORKER_EXECUTION_BOUNDARY=shared` 接受共享主机风险；参见[安全运维 — 让 Hub 与 Worker 使用独立的数据根](security.md#让-hub-与-worker-使用独立的数据根)。 |
| `403 NotTaskOwner` | Worker 不是该任务或某个祖先的有效 owner。取得所有权或以 Admin 身份操作；参见 [任务所有权](../../architecture/authorization.md#task-ownership)。 |
| `myrlet append` 返回 `unavailable` 或 `rejected` | 实时 `append` 只能到达活动的 `dispatched` Harness 执行，且其领取 Worker 仍持有原生 stdin 管道。Worker 重启后（`controlChannelLost`）或处理开始关闭后（`closing`），`append` 会被拒绝；检查 `show` / `activity`，并在需要时提交后续任务。 |

### Harness 退出后任务仍为 dispatched

检查 `myrlet show <task-id>`、`myrlet activity <task-id>` 和领取任务的 Worker 日志。若出现 `Activity replay blocked`、`incomplete accepted Activity prefix` 或 `events.jsonl read failed`，Worker 仍需完成最后一次 Activity 上报，会继续重试。不能仅凭心跳消失判断执行结束。

1. 确认原进程组已退出。保留整个任务目录，先做受访问控制的[备份](backup-and-recovery.md)。原始输出可能含有敏感信息。
2. 检查存储卷、`$MYRLET_HOME/worker/tasks/<task-id>/` 下文件的属主和读取权限。恢复对原 `events.jsonl` 的访问，或从同一次执行的备份恢复经核实完整的文件。保持 `task.json` 和检查点不变。不要用空文件替代日志，也不要拼接其他执行的输出。
3. 下一次成功轮询会继续上报。核对末尾 Activity、已知的执行结局和任务状态。归档可以在 Finish 后独立完成确认。
4. 如果证据确定无法恢复，任务所有者或 Admin 可以用 `myrlet cancel <task-id> --reason "原始 Activity 日志无法恢复"` 明确终止协调，并检查取消回执。依赖该任务的其他任务仍会被阻塞。取消不代表交付已完成，Worker 会保留尚未交付的本地证据并继续尝试恢复。另行授权重试前，先核实原执行已经产生的副作用。

## 保持 Hub 与 Worker 一致

预发布版本不提供混合版本的线上兼容性。请一起升级 Hub 与 Worker：停止 Worker、停止 Hub、备份状态、部署新二进制、先启动 Hub 再启动 Worker，并验证握手以及一个提交的任务达到 `finished`。参见[备份与恢复](backup-and-recovery.md)。
