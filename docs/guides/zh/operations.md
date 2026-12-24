# 运维

读完本指南，你将能够检查 Hub 与 Worker 是否健康、观察集群、找到日志与数据、安全地 drain 或停止 Worker，并诊断最常见的故障。底层状态模型由[架构契约](../../architecture/README.md)定义；完整命令由 [CLI 参考](../../../skills/myrlet/references/cli.md)定义。

## 健康与就绪

`GET /v1/health` 是未认证的存活探针。它在 Hub 开始提供服务后应答。

调度就绪是另一项事实。只有当 Worker 在线且已批准时，它才准备好接收工作：

```bash
myrlet --json list workers
myrlet --json show worker:<worker-id>
```

待批准的 Worker 可以健康且已连接，同时不领取任何工作。断开的 Worker 不能证明其正在运行的 Harness 已停止。Worker 连接性（`workerOnline`）与控制可用性（`controlAvailable`）同任务生命周期分开报告；两者都不能证明远程进程已结束。心跳只承载存活与新鲜度，绝不改变任务状态。

### 运行本地诊断

`myrlet doctor` 对 CLI 环境、所选凭据的身份与权限层级、Hub `/v1/health` 连通性与延迟、相对 Hub 响应 `Date` 头的时钟偏差、本地 `worker/worker.yaml` 与各 Executor 可执行性（若存在）、`MYRLET_HOME` 各受管路径的所有权与权限、本地 Hub/Worker 数据占用（存在时包含 `hub.sqlite` 与 WAL 大小；WAL 超过 64 MiB 或可用磁盘空间极低时告警），以及有界的未认证 Remote MCP OAuth 可达性探测（当 Remote MCP 或 OAuth 未启用时，OAuth 元数据不可用，`404` 会作为跳过处理；否则校验 `authorization_servers`，并要求 issuer 的 OIDC discovery 返回匹配的 `issuer` 和有效的 `jwks_uri`）做一次只读体检。它绝不打印凭据或令牌。

```bash
myrlet doctor
myrlet --json doctor
```

每项检查会报告 `OK`、`WARN`、`FAIL` 或 `SKIP`。即使某项检查失败，体检完成时命令仍以 `0` 退出；脚本应读取 JSON 的 `ok` 与 `status` 字段。完整的检查项、字段与参数见 [CLI 参考](../../../skills/myrlet/references/cli.md#diagnostics-and-shell-completions)。

`myrlet version`（以及 `myrlet --version` / `myrlet -V`）打印已安装的包版本，并在从 Git checkout 构建时打印内嵌的 Git revision。它是只读的，绝不访问 Hub。

需要命令与参数补全时，可生成对应 Shell 的补全脚本。生成过程离线进行，绝不访问 Hub：

```bash
myrlet completions zsh > ~/.zfunc/_myrlet
myrlet completions bash
myrlet completions fish
```

## 观察集群

```bash
# 只读运维概览
myrlet --json stats

# 按空间和时间窗查看用量与延迟分析
myrlet --json stats --usage --space general --since 24h

# 全局观察
myrlet --json list tasks --status queued
myrlet --json list tasks --status idle
myrlet --json show '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json rounds '<task-id>'

# 只读全文搜索：Task、Space Chat 与协调文档
myrlet --json search 'auth refactor' --space general

# 跟踪失效事件
myrlet --json watch
```

`search` 是只读的 SQLite FTS5 查询，覆盖你的读取可见范围内的 Task 标题与 Result、Space Chat 消息和协调文档；`--space`、`--kind` 和 `--limit` 可缩小结果范围。

在 Web 界面中，**Overview** 显示已上报的进度、交付物和任务要求。没有交付物时，如果最近一次结算的轮次有输出，页面会单独标明其来源。打开 **Activity** 可以查看完整时间线，也可以选中一轮查看计划、输出和归属该轮的活动。选择 **All rounds** 返回完整时间线。

对于 `held` 任务，**Overview** 会列出每个上游任务需要满足的条件。对于 `queued` 任务，这里会显示符合条件的在线 Worker 数量。这些 Worker 的槽位可能仍被占满。选择 **Inspect workers**，在 **Runtime & access** 下检查任务所在空间的授权。在此切换空间会保留画布的筛选条件。

`stats` 报告在线/离线/待批准的 Worker 数量、各状态的执行任务数量，以及 queued 积压（`count`、`oldestQueuedForMs`、`dependencyReady`）。`dependencyReady` 只表示依赖条件；它忽略连接性、批准、Slot 和 capability，因此不是可领取性判定。`idle` 任务仍占用其 Slot：不要把它算作空闲容量。

`stats --usage` 报告任务终态数量（`finished`、`failed`、`cancelled`）、总 Round 数、Token 汇总与缓存命中率、已结算 Round 耗时分位数（`median`、`p90`、`max`）、观测到的工具耗时/调用/错误汇总及工具耗时占比与错误率，以及按 Worker 维度的任务数与 Token 汇总。`--space <id>` 和 `--since <duration|rfc3339>`（例如 `--since 24h` 或 RFC3339 时间戳）按 `createdAtMs` 筛选任务队列；两者都必须搭配 `--usage`。未观测的 Token 保持未知而不是零；空库或空时间窗返回零计数以及 `null` 分位数、工具指标和缓存命中率。`--json` 输出完整的结构化响应。

使用 Prometheus 抓取时，`GET /metrics` 返回只读文本格式的指标，包括在线 Worker 数、按状态的任务 Gauge、累计完成/失败任务数、累计 Round 数和 Token 计数。它与 `myrlet stats` 使用相同的 Owner/Admin 凭据（例如通过 `Authorization: Bearer` 或 Prometheus 的 `bearer_token_file` 提供 Admin CLI bearer token），且不包含任务或 Worker 标识、按实体维度的高基数标签、标题、Prompt、路径或密钥；唯一的标签是 `myrlet_tasks` 上固定的 `status` 取值。

用 `myrlet --json watch` 订阅更新。首次连接和重连后都要刷新 Snapshot 和正在查看的任务。事件带有 `eventSeq` 与 `epochId`；CLI 重连会从最后序列续传，`--after-event <seq>` 可重放仍保留的遗漏事件，而 `resyncRequired` 表示缺口超出内存环形缓冲或 Hub 已重启。行动前仍应通过 HTTP 重新读取当前状态。

Task 与 Round 的变化会发布 `task.lifecycle` 失效提示。把它当作重读任务和 `rounds` 的信号；它不是持久事件日志，不携带可重放的负载，漏掉一次提示也不会改变已存储的事实。

## 出站 Webhook

Hub 可以把 Myrlet 统一的六类高信噪比通知以 Standard Webhooks HTTP POST 投递到外部端点，并与动态 Remote MCP `events/*` 订阅共用同一套格式与内存投递器。端点既可以静态声明在 `$MYRLET_HOME/hub/hub.yaml`，也可以通过 Admin API 与 CLI 动态保存在 SQLite 中。事件集合、URL 安全规则、签名、重试边界与冲突规则由[Hub 出站 Webhook](../../architecture/webhooks.md) 定义；secret 与 bearer token 绝不会被记录到日志或通过 API 返回。

静态条目只在 Hub 启动时读取：修改 `hub.yaml` 后需要重启 Hub。它们在 CLI/API 中是只读的，动态条目也不能复用静态 id：

```yaml
webhooks:
  - id: ops-alerts
    url: https://hooks.example.com/myrlet
    secret: whsec_replace_with_base64_key
    events: [task.failed, task.finished, inbox.attention_required, chat.owner_mentioned, worker.offline, worker.pending_approval]
  - id: local-test
    url: http://127.0.0.1:9000/hook
    events: [inbox.attention_required]
  - id: bearer-example
    url: https://hooks.example.com/bearer
    bearerToken: replace-with-your-bearer-token
    events: [task.failed]
```

当接收端要求 `Authorization: Bearer` 鉴权时，可设置 `bearerToken`；它可单独使用，也可与 `secret` 并存，且绝不会被记录到日志或通过 API 返回。

动态 Webhook 修改后立即生效，无需重启 Hub。使用 Admin 凭据管理：

```bash
myrlet list webhooks
myrlet show webhook:ops-dynamic
printf '%s\n' "$MYRLET_WEBHOOK_SECRET" | myrlet create webhook:ops-dynamic \
  --url https://hooks.example.com/myrlet \
  --event task.failed --event task.finished \
  --space general --secret-stdin
myrlet update webhook:ops-dynamic --url https://hooks.example.com/v2 --enabled
myrlet update webhook:ops-dynamic --clear-secret
myrlet delete webhook:ops-dynamic
```

密钥只从标准输入读取（`--secret-stdin` 或 `--bearer-token-stdin`），使用 `$MYRLET_HOME/hub/mcp-events.key` 加密保存在 SQLite 中，接口只返回 `hasSecret`/`hasBearerToken` 布尔值。静态 `hub.yaml` 中的 id 为只读，动态写入冲突时返回 `409 WebhookStaticConflict`；重复的动态 id 返回 `409 WebhookExists`。完整参数见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

Admin 也可以查看并吊销动态 Remote MCP Events 订阅：

```bash
myrlet list event-subscriptions
myrlet delete event-subscription:sub_0123456789abcdef0123456789abcdef
```

每次投递都是 Standard Webhooks JSON `POST`（`{"eventId","name","timestamp","data","cursor":null}`），携带 `webhook-id`、`webhook-timestamp`；配置了 `secret` 时还会携带 `webhook-signature: v1,<base64>`（对 `"<eventId>.<timestamp>.<原始请求体>"` 计算 HMAC-SHA256）。请先校验签名再信任内容，并按 `webhook-id`（`eventId`）去重——同一次事件的重试会复用同一个 `eventId`。

接收端在 10 秒内返回 2xx 即完成；否则 Hub 会对临时错误（`408`/`425`/`429`/`5xx`/超时/传输失败）分别在 1 秒、5 秒、15 秒后重试（退避期间释放并发槽位，慢接收端不会饿死健康端点），之后丢弃该通知并在 Hub 日志中写入警告。投递会校验 TLS、忽略代理环境变量且绝不跟随重定向。投递是异步、**尽力而为**且无序的：通知只是轻量更新提示（“有变化了”），不保证送达，也不保证与当前最新状态严格一致，Hub 重启亦不保留在途投递。行动前请务必调用 Hub API（`show`、`list` 或 `owner brief`）读取权威状态。

需要按需检查单个端点并查看最近投递（Admin 凭据）：

```bash
myrlet webhook test ops-dynamic
myrlet --json list webhook-deliveries
```

`webhook test <id>` 会携带已配置的 bearer token 和/或签名，对静态或动态 Webhook 同步发送一条 `webhook.test` 事件，只尝试一次且不重试，并返回目标 HTTP 状态码、耗时及简要错误信息；对已禁用的条目同样可用。`list webhook-deliveries` 返回 Hub 内存中最近的已完成投递记录，最新在前且最多 50 条；每条记录包含 `eventId`、`webhookId`、`eventType`、`statusCode`、`attempts`、`latencyMs`、`timestampMs` 与 `error`，绝不包含密钥或事件正文，并在 Hub 重启后清空。完整规则由[Hub 出站 Webhook](../../architecture/webhooks.md#connectivity-test) 定义。

## 运行时设置

`archiveRetentionDays`、Remote MCP 的 `mcp.mode`、`mcp.allowAdminToken` 以及 OAuth 的 `allowedSubjects`/`allowedEmails` 可通过 Admin Hub API 修改，无需编辑 `hub.yaml` 或重启 Hub。`hub.yaml` 提供这些设置的启动默认值；`hub/hub.sqlite` 中保存的覆盖值优先，直到显式清除。

```bash
myrlet show settings
myrlet update settings --archive-retention-days 30
myrlet update settings --clear-archive-retention-days
myrlet update settings --mcp-mode light_actions
myrlet update settings --mcp-allow-admin-token true
myrlet update settings --mcp-allowed-subject alice --mcp-allowed-subject carol --mcp-allowed-email bob@example.test
```

`show settings` 打印每个生效值及其 `source`（`override` 或 `default`）和启动 `default`。归档保留覆盖在下一次维护扫描时生效；MCP 模式、Admin bearer 开关和 allowlist 变更在下一请求即生效，并立即触发活跃 SSE/MCP 流重鉴权。OAuth 启用时，不允许同时清空两个有效 allowlist，以保持 Resource Server fail-closed。`bindAddr`、`uiEnabled`、`shutdownTimeoutMs`、静态 `webhooks` 以及 OAuth 的 `issuer`/`publicResourceUrl`/`jwksUrl` 仍只能通过 `hub.yaml` 配置，修改后仍需重启 Hub。接口契约由 [Hub API](../../architecture/hub-api.md) 和[存储 — 可覆盖默认值](../../architecture/storage.md#overridable-defaults)定义。

## 恢复 Admin 访问

Admin 凭据是每设备且可吊销的。如果最后一个 Admin CLI 凭据丢失，或共享 Web 登录凭据丢失或泄露，请在 Hub 主机上通过 `$MYRLET_HOME/hub/admin.sock` 使用 Hub Local Root 恢复（只接受操作系统管理员；受支持主机上的 UID 0）：

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list credentials --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create credential --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate webtoken --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate password --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke --all --local
```

`revoke --all --local` 会移除所有远程 Admin CLI 凭据、清除共享 Web 登录凭据和所有浏览器会话。

## 数据所在位置

| 要检查 | 查看位置 |
| --- | --- |
| 任务、Round、每轮 Progress、Task Result、Activity | `MYRLET_HOME` 下 Hub 的 `hub/hub.sqlite` |
| Admin CLI 凭据 | Hub 的 `hub/hub.sqlite`（`admin_credentials`）只保存 SHA-256 验证器；明文凭据只存在于操作者的 `$MYRLET_HOME/credentials.json`（`0600`）、显式的 `MYRLET_ADMIN_TOKEN` 或 CLI 内存中 |
| 共享 Web 登录凭据 | Hub 的 `hub/hub.sqlite`（`hub_settings.web_admin_token_hash`）只保存其验证器——随机 token 为 SHA-256，选定 passphrase 为加盐 PBKDF2；Myrlet 从不持久化或记录明文 |
| 浏览器会话凭据 | Hub 的 `hub/hub.sqlite`（`web_admin_sessions`）只保存每个 opaque 会话的 SHA-256 验证器；会话值本身只存在于浏览器的 HttpOnly `myrlet_admin` cookie 中 |
| 原始 Harness stdout/stderr | 领取的 Worker，`worker/tasks/<taskId>/events.jsonl` 和 `stderr.log` |
| 每轮 Progress 与 Task Result | 领取的 Worker，`worker/tasks/<taskId>/rounds/<number>/progress.json` 和 `result.md` |
| Worker 生命周期报告 | 领取的 Worker，`worker/tasks/<taskId>/task.json` |
| Worker 身份和凭据 | 领取的 Worker，`worker/credentials.json`（`0600`） |
| 配置 | `hub/hub.yaml`、`worker/worker.yaml`；Hub 运行时覆盖值在 `hub/hub.sqlite`（`hub_settings`） |

Hub 和 Worker 把日志写入 `stdout`/`stderr`，交给 supervisor（`systemd`、`launchd`、Docker）。布局和文件权限由[存储、配置与运行时状态](../../architecture/storage.md#data-root-myrlet_home)定义。

要在清理前留存或检查某个 Space，`myrlet export --space <id> --output <path>` 会写出只读 JSONL 或 Markdown 摘要，包含该 Space 的 Tasks、Rounds、Usage、Links、Space Chat 与 Inbox 摘要且不含凭据。`myrlet backup --local --output <path.tar.gz>` 会归档 Hub 数据库快照、配置、Archive 与 Artifact 及 SHA-256 清单；参见[备份与恢复](backup-and-recovery.md#备份-hub-数据库与-artifact)。若要在不删除任务元数据的情况下回收旧终态任务归档与过期幂等键占用的空间，可使用 `myrlet prune --local --older-than <duration> [--dry-run]`；参见[备份与恢复 — 清理旧任务归档与过期幂等键](backup-and-recovery.md#清理旧任务归档与过期幂等键)。

## Drain 与关闭

**Drain** 会让 Worker 退出轮转而无需停止它。两个独立开关都可以实现：Hub 侧的 `myrlet update worker:<worker-id> --draining true`（由 `list workers` 和 `show worker:<id>` 显示，用 `--draining false` 清除；参见 [Hub 与 Worker 管理](hub-worker-management.md#维护前排空-worker)）让 Hub 不再唤醒该 Worker 或接受它的新 claim，同时已有任务继续运行；Worker 本地的 `SIGUSR1` 则在进程内忽略唤醒并拒绝新 claim。两种情况下 Worker 都保留其 WSS 会话、心跳、取消处理和飞行中的任务（包括 idle manual 执行），直到它们完成。Worker 本地信号仅存在于内存中，重启会清除它；Hub 侧开关则持续生效，直到 Admin 清除它或已吊销 Worker 重新配对。规则由 [Drain 模式](../../architecture/worker-protocol.md#drain-mode)和 [Hub 配置的 draining](../../architecture/worker-protocol.md#hub-configured-draining)定义。

**关闭**会停止进程。收到 `SIGTERM` 或 `SIGINT` 时，Hub 停止接受变更并最多用 `shutdownTimeoutMs` 排空飞行中的请求；Worker 关闭 WSS、停止接受 claim、最多用 `shutdownTimeoutMs` 排空活动工作、回收自己拥有的进程组、在网络提交前持久化任何待发送的生命周期报告，并在不伪造 `finished` 报告的情况下退出。当你只想停止接收新工作时，drain 是更温和的步骤。

## 重载 Worker 配置

修改 `worker.yaml`，用 `myrlet check config` 验证，然后向 Worker 进程发送 `SIGHUP`：

```bash
kill -HUP <worker-pid>
```

运行中的 Worker 会用相同规则重新验证文件，并应用可热更新的清单变更（`slots`、`capabilities`、`executors`，包括 `models` 以及供后续 claim 使用的 `path`/`args`），无需重连或重启。已有的 `running` 和 `idle` 任务（包括存活的 manual Harness）保持不变。扩容 `slots` 会让新 Slot 立即可领取；缩容会在已占用 Slot 达到或超过新数量时停止新 claim，并让已有任务自然排空，绝不终止它们。刷新后的清单会通过现有 Worker 会话立即同步到 Hub。

无效配置，或对 `hub`、`hubCaFile`、`shutdownTimeoutMs` 的修改，会原子拒绝整个重载并记录原因；原配置继续生效。这些字段需要先 drain 再重启 Worker。规则由[启动配置](../../architecture/worker-protocol.md#startup-configuration)定义。

## 故障排查

| 症状 | 检查 |
| --- | --- |
| 刚配对的 Worker 从不领取工作 | 批准仍处于待处理状态。运行 `list workers`，然后 `approve worker:<id>`；用 `show policy` 确认门禁策略。 |
| Worker 离线 | 检查 Worker 进程及其 Supervisor 日志。Hub 在缺失帧超过固定租约 TTL 后将 Worker 标记为离线；缺失心跳不能证明执行已停止。 |
| 任务一直处于 `held` | `show <task-id>` 列出 `blockedBy` 及每个依赖的状态和条件。完成前置任务、让 manual 前置任务结算持久的 `idle` Round 以满足 `idle` 条件，或编辑依赖。取消前置任务不会释放依赖者，除非持久的 `idle` Round 已满足该条件。 |
| 任务一直处于 `queued` | `eligibility <task-id>` 报告缺失的 capability、在线且符合条件的 Worker 数量，以及软偏好匹配情况。Slot 数量和 capability 是硬约束；偏好不是。 |
| 任务一直处于 `starting` | claim 已提交但尚未打开 Round。检查领取 Worker 的日志以及 `show` 中的 `workerOnline`、`controlAvailable`。启动被明确判定为失败时不产生 Round。 |
| 任务处于 `idle` 但 `controlAvailable` 为 false | 当前连接无法证明可用的实时控制通道。不要发送 `append`；等待新连接或提交后续任务。 |
| 没有 Progress 或 Result | Progress 与 Task Result 是可选观测，不是存活信号或成功/失败判定。检查 Worker 本地的 `stderr.log`、运行记录的可选 `endOutcome`（`completed`、`failed` 或 `interrupted`；缺失表示未知）、已结算的 Round Result 和 `activity <task-id>`。未上报的 `rounds.usage` 是未知，绝不是零。 |
| Worker 报告出现 `409 StaleWrite` | Worker 使用了已被取代的连接 token。它会用当前 token 重新连接并重试；参见[当前连接](../../architecture/worker-protocol.md#current-connection)。 |
| `409 StaleObservation` | Progress 或 Result 写入携带的 `observedAtMs` 比已存储值更旧。较新的值保留；Worker 推进其时间戳。 |
| 生命周期报告被判定为陈旧、缺口或冲突 | Worker 按从 1 开始、单调递增的 `seq` 上报有序生命周期事件。陈旧、有缺口或冲突的报告会被拒绝；Worker 从其已确认的 `seq` 和摘要重新发送。检查 Worker 日志中反复出现的生命周期拒绝。 |
| Hub 无法启动 | 另一个进程持有 `hub/hub.lock`。错误会指出其 PID。不要删除活动锁；停止另一个进程。不兼容或外来的数据库会在首次使用时因缺少表或列而失败；请将其导出并按[备份与恢复](backup-and-recovery.md#schema-变更)启动全新数据库。 |
| Worker 无法启动 | 另一个进程持有 `worker/worker.lock`；`worker.yaml` 无效（运行 `myrlet check config`）；`worker/credentials.json` 绑定的 Hub 来源与 `worker.yaml` 不同（重新配对或导入）；发现切换前的 `task.json`；或 `MYRLET_HOME`/`worker.yaml` 未通过路径、符号链接或权限检查。Myrlet 会安全失败，而不是更改操作者文件。 |
| `SECURITY ERROR: Co-located Hub detected` | Worker 的 `MYRLET_HOME` 也持有 Hub 状态。请在独立的数据根上运行 Worker，或设置 `MYRLET_WORKER_EXECUTION_BOUNDARY=shared` 接受共享主机风险；参见[安全运维 — 让 Hub 与 Worker 使用独立的数据根](security.md#让-hub-与-worker-使用独立的数据根)。 |
| `403 NotTaskOwner` | 该 Worker 是 Worker 层级凭据，在该任务上没有协调权限，或实时控制缺少 `collaborate`。取得所有权或以 Admin 身份操作；参见 [任务所有权](../../architecture/authorization.md#task-ownership)。 |
| `myrlet append` 返回 `unavailable`、`rejected`、`TaskNotLive` 或 `RoundMismatch` | 实时 `append` 只能到达 `running` 或 `idle` 的交互式 Harness 执行，且其领取 Worker 仍持有可用的原生控制通道。`TaskNotLive` 表示当前连接无法证明这一点；`RoundMismatch` 表示受保护的 `--after-round` 不匹配。Worker 重启后或任务进入 `closing` 后，`append` 会被拒绝；检查 `show` / `activity`，并在需要时提交后续任务。 |

### Harness 退出后任务仍被 claim

任务只有在两个事实都成立后才达到 `finished`：Worker 证明原进程组已消失或确实从未启动，且 Hub 接受了有序的 Finish 报告。任何打开的 Round 都会在该 Finish 之前结算。异常终止（`reason=terminated`），包括 spawn 失败或 Round 1 之前提前异常退出（以零 Round 的 `terminated` 事件和受限 stderr 诊断上报），会使任务进入终态 `failed` 而非 `finished`；上报了诊断时，Task 详情会暴露可读的 `failureDiagnostic`。在此之前 Worker 保留 claim 和 Slot；仅 `cancelled` 或 `failed` 不会释放它。不能仅凭心跳消失判断执行结束。

1. 检查 `myrlet show <task-id>` 和领取任务的 Worker 日志。出现 `recorded execution identity is unprovable` 或 `registered execution has no provable identity`，表示 Worker 无法证明进程已结束，因此其 Slot 保持占用，且不上报任何结果。
2. 如果进程仍在运行，等待它结束或取消任务。进程组消失后（包括操作者手动结束它），Worker 的探测会观察到并上报 Finish。
3. 如果 Worker 离线或正在重连，待发送的生命周期报告会在 `task.json` 中按序保留，并在下一次连接时发送。
4. 如果结局永远无法证明，Owner 层级 Worker 或 Admin 可以用 `myrlet cancel <task-id> --reason "执行身份无法证明"` 明确终止协调。取消对任务立即成为终态，但不证明远程进程已停止，也不释放 claim；Slot 保留到 Worker 确认 Finish。依赖任务仍被阻塞。另行授权重试前，先核实可能已产生的副作用。

缺失的 Activity 条目属于可接受的丢失，从不阻塞 Finish。完整 stdout 保留在 Worker 的 `events.jsonl` 中，确认后也保留在[原始归档](tasks.md#下载原始-harness-stdout-归档)中。报告量有界；Hub 绝不无限等待可选遥测。

## 保持 Hub 与 Worker 一致

预发布版本不提供混合版本的线上兼容性。请一起升级 Hub 与 Worker：先排空每个 Worker（执行 `--draining true`，等待 `activeTasks` 变为 `0`），停止 Worker、停止 Hub、备份状态、部署新二进制、先启动 Hub 再启动 Worker，清除 draining，并验证握手以及一个提交的任务被领取、开启 Round 并达到 `finished`。参见[备份与恢复](backup-and-recovery.md)。
