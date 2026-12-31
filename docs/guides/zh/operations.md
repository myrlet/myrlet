# 运维

检查 Hub 和 Worker 的健康状况，排查任务等待的原因，或了解 [Web 工作区](#web-工作区)的用法。底层状态模型见[架构契约](../../architecture/README.md)，命令语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

## 健康与就绪

`GET /v1/health` 是未认证的存活探针。它在 Hub 开始提供服务后应答，返回 `{ status, version?, revision? }`：`status` 为 `"ok"`，`version` 是 Hub 包版本，`revision` 是从 Git checkout 构建时嵌入的 Git 修订号。

常驻 Worker 要检查 WSS 连接、批准状态、drain、空闲 Slot 与领取条件。获批的 Pull Worker 可在**没有**实时 WSS 连接时直接领取，仍须满足授权、清单和 Slot 条件。查看集群：

```bash
myrlet --json list workers
myrlet --json show 'worker:<worker-id>'
```

待批准的 Worker 可以健康且已连接，同时不领取任何工作。断开的 Worker 不能证明其正在运行的 Harness 已停止。Worker 连接性（`workerOnline`）与控制可用性（`controlAvailable`）同任务生命周期分开报告；两者都不能证明远程进程已结束。心跳只承载存活与新鲜度，绝不改变任务状态。

### 运行本地诊断

`myrlet doctor` 对 CLI 环境、所选凭据的身份与权限层级、Hub `/v1/health` 连通性与延迟、相对 Hub 响应 `Date` 头的时钟偏差、本地 `worker/worker.yaml` 与各 Executor 可执行性（若存在）、`MYRLET_HOME` 各受管路径的所有权与权限、本地 Hub/Worker 数据占用（存在时包含 `hub.sqlite` 与 WAL 大小；WAL 超过 64 MiB 或可用磁盘空间极低时告警），以及有界的未认证 Remote MCP OAuth 可达性探测（当 Remote MCP 或 OAuth 未启用时，OAuth 元数据不可用，`404` 会作为跳过处理；否则校验 `authorization_servers`，并要求 issuer 的 OIDC discovery 返回匹配的 `issuer` 和有效的 `jwks_uri`）做一次只读体检。它绝不打印凭据或令牌。面向人的输出末尾会附一行 onboarding 提示；`--json` 输出绝不包含该行。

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

# 跟踪失效事件
myrlet --json watch
```

`stats` 报告在线/离线/待批准的 Worker 数量、各状态的任务数量，以及 queued 积压（`count`、`oldestQueuedForMs`、`dependencyReady`）。`dependencyReady` 只表示依赖条件；它忽略连接性、批准、Slot 和 capability，因此不是可领取性判定。`idle` 任务仍占用其 Slot：不要把它算作空闲容量。

`stats --usage` 报告任务终态数量（`finished`、`failed`、`cancelled`）、总 Round 数、Token 汇总与缓存命中率、已结算 Round 耗时分位数（`median`、`p90`、`max`）、观测到的工具耗时/调用/错误汇总及工具耗时占比与错误率，以及按 Worker 维度的任务数与 Token 汇总。`--space <id>` 和 `--since <duration|rfc3339>`（例如 `--since 24h` 或 RFC3339 时间戳）按 `createdAtMs` 筛选任务队列；两者都必须搭配 `--usage`。未观测的 Token 保持未知而不是零；空库或空时间窗返回零计数以及 `null` 分位数、工具指标和缓存命中率。`--json` 输出完整的结构化响应。

在 JSON 的 `models` 数组中按**模型 × Harness** 比较用量。每行汇总所有 Worker 上实际报告的同一模型与领取时的 `executorKind` 组合。每个已领取任务计一次，即使尚未开启 Round。耗时中位数只统计已结算的 Round，Token 汇总覆盖所有 Round。模型缺失时，JSON 显示 `null`，文本显示 `unknown`。

Prometheus 抓取 `GET /metrics` 时，通过受保护的 `bearer_token_file` 使用 `readonly` API 凭据。此全局读者也能读取任务内容。指标只公开汇总数据，不含任务或 Worker 标识。

用 `myrlet --json watch` 订阅更新。首次连接和重连后都要刷新 Snapshot 和正在查看的任务。事件带有 `eventSeq` 与 `epochId`；CLI 重连会从最后序列续传，`--after-event <seq>` 可重放仍保留的遗漏事件，而 `resyncRequired` 表示缺口超出内存环形缓冲或 Hub 已重启。行动前仍应通过 HTTP 重新读取当前状态。

Task 与 Round 的变化会发布 `task.lifecycle` 失效提示。把它当作重读任务和 `rounds` 的信号；它不是持久事件日志，不携带可重放的负载，漏掉一次提示也不会改变已存储的事实。

## Web 工作区

在 Web 界面中，**Overview** 显示已上报的进度、交付物和任务要求。没有交付物时，如果最近一次结算的轮次有输出，页面会单独标明其来源。打开 **Activity** 可以查看完整时间线，也可以选中一轮查看计划、输出和归属该轮的活动。选择 **All rounds** 返回完整时间线。

对于 `held` 任务，**Overview** 会列出每个上游任务需要满足的条件。对于 `queued` 任务，这里会显示符合条件的在线 Worker 数量。这些 Worker 的槽位可能仍被占满。选择 **Inspect workers**，在 **Runtime & access** 下检查任务所在空间的授权。在此切换空间会保留画布的筛选条件。

### Topology 画布

用 **Topology** 追踪依赖，拖动画布或缩放查看细节。

切换到 **List** 后，使用 **Group by** 按 **Worker**、**Role** 或 **Status**（默认）分组。按 Worker 分组时，任务归入实际领取它的 Worker。按 Role 分组时，未指定角色的任务归入 **No role**。选择 **Worker → Slots and timeline** 查看槽位占用和时间线。单击任务行或按 `Enter` 打开详情。打开 **Search**（`⌘K` 或 `Ctrl+K`），用方向键选中任务，按 `Shift+Enter` 可定位当前视图中的任务。**History** 中可查看已结束和已归档的任务。

拖动空白处或滚动可平移画布，拖动任务卡可调整位置。用双指捏合，或按住 `Ctrl`/`⌘` 滚动即可缩放。按 `0` 恢复到 100%，按 `F` 查看已加载的整张图。移动卡片不会改变任务或依赖关系。

缩放会调整信息密度，而不会把文字压到无法阅读：

- 低于 55% 时为**紧凑**卡片；
- 55% 到 115% 为**常规**卡片；
- 高于 115% 为**展开**卡片。

低于 75% 时仍保留状态与标题。悬停、键盘聚焦或选中任务时，无关卡片和连线会变暗，相连的依赖谱系保持完整对比；**More → Related nodes** 可单独保留该谱系，直至清除。

可选的 **Minimap** 只表达图的边界、当前视口与选中项，不编码任务状态；仅当图超出大型画布时自动打开。通过 **Minimap** 控件切换，点击或拖动可平移，方向键移动视口，Enter 居中，折叠按钮或 Escape 将其隐藏。节点达到 120 个或更多时，还可按标题、ID 或 `@handle` 搜索。

拖动画布下方 **History** 的上边缘，或聚焦分隔条后按 `↑`、`↓` 调整高度。`Home` 和 `End` 分别设为最小和最大高度。按 `Enter` 或双击可展开或收起，按 `Escape` 可取消调整或关闭 History。

在任务的 **Overview → Artifacts** 中，点击 **Preview** 查看图片（最多 10 MiB）、Markdown、文本、JSON、CSV、日志或单文件 HTML（最多 2 MiB）。HTML 预览沙箱会阻止网络请求。请用 data URL 嵌入图片，并将样式写在文件内。内置 Hub 的安全策略会阻止内联脚本，交互控件可能不可用。按 `Esc` 或点击关闭按钮返回。超限或不支持的文件仍可点击文件名下载。

### Metrics 工作台

选择一个 Space，打开右上角的 **Metrics**。在 **All Tasks** 下点击 **Metrics** 会打开 Space 选择器，选定后直接进入该 Space 的指标页。按 `Escape` 返回工作区。

每次打开或点击 **Refresh metrics** 都会捕获一份冻结样本，不会后台轮询。样本以所选 Space 中最新 200 个已加载任务为上限，并读取 Space 用量汇总与最新 50 条 Space Chat 消息；工作台会标明部分采样或读取，并在 Hub 断开时将快照标为过期：

- **Wall time** 将有效的已完成任务总耗时拆成队列时间（从创建到 claim，含此前 held 时间）、Round 活跃时间与 claim 后等待（启动、Round 间隔和 closing）。进度条表示累计占比；列中的数字是各自独立的 P50，不能相加。
- **Rounds** 按任务中存储的 Role 汇总已结算的 R1、R2、R3、R4+，分别给出活跃耗时、未缓存输入加输出与缓存读取的中位数；R4+ 合并后续所有 Round，进行中会话的已结算 Round 也包含在内。
- **Rework** 只把已完成的 `dev` 与 `dev-codex` 任务视为开发队列：1–2 个 Round 为干净完成，3 个及以上为整任务返工，R3+ 为增量口径。Round 数只是代理指标，不是缺陷判定；其他 Role（包括常驻审查）不进入该队列。失败、取消结果与 Space Chat 交接回执单列，进入 Inbox 的交接不算失败。
- **Efficiency** 按声明 Role 汇总已完成任务的活跃耗时与 Round P50、具备完整用量的任务平均未缓存输入加输出，以及缓存命中率。`finished` 只表示已关闭，不表示已被接受。
- **Capacity** 汇总全局 Worker 容量与所选 Space 的排队任务数，并区分 running、idle、其他占用与空闲 Slot；idle 仍占 Slot，空闲 Slot 也未必匹配排队工作。只有在线、允许领取且已对账的容量会计入合计；离线、draining、容量未知或占用冲突的 Worker 不会被算成空闲。

统计只使用任务中存储的 `role`；未声明 Role 显示为 **Unspecified**，绝不从 Worker 身份或标签推断。未知或不完整的观测保持未知，不会当成零；Hub 断开时的快照不能说明当前 Worker 容量。

### Board 看板

选择一个 Space，打开 **Board & Memory**（手机上在 **Settings → Preferences** 下）。用 **Board** 记录当前工作、阻塞项和下一步，用 **Memory** 保存长期决策。未选择 Space 时只有 **Hub memory** 可用。

编辑前可在 **Revisions** 查看历史版本。如果有人先保存了修改，请对照差异，复制自己的草稿后再重新加载。交接示例见 [Space 看板模板](agent-integration.md#维护-space-看板)。

### Space Chat 空间聊天

选择一个 Space，打开 **Space Chat**（手机上在 **Settings → Preferences** 下）。展开 **Recent handoffs** 查看近期交接，也可以搜索已加载的消息。逐一核对每位接收方的 Hub 回执，消息正文中的标签不能证明投递成功。

普通消息不会唤醒任务。显式提及 `@task:<id>`、`@role:<name>` 或 `@<handle>` 时，Hub 可通过 `append` 将消息转发给活动任务。如果任务处于 `idle`，消息可能开启新一轮执行，但不会创建任务。

### Inbox 收件箱

所有 Space 共用一个 **Inbox**。在 **Pending Decisions** 中打开请求，核对来源任务。选择现有选项或填写回复，先点 **Review** 复核，再点 **Confirm** 确认。每个请求只能回答一次。提交后查看 **Delivery** 中的投递结果。即使回复已被接受，也不代表任务已按回复执行。

打开消息不会自动标为已读。**Mark read for all** 和 **Mark unread for all** 会更新所有操作员看到的 **Shared Unread** 列表，不影响决策状态。

### Settings 设置

点击齿轮直接打开设置。在 **This Browser → Preferences** 中切换外观或查看键盘快捷键。在 **Spaces & Work** 中管理 Space、Role、Prompt 和 Worker，或查看 Schedule。提交任务和编写 Schedule 请使用 CLI。

在 **Hub Configuration** 中管理能力、Admin 访问权限、Worker 审批策略和 Webhook。**Preferences** 页显示 Remote MCP 状态，以及运行中 Hub 的版本和短提交号（如有），可与 `/v1/health` 返回的版本信息核对。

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

以 Admin 身份选择新的动态 ID，并把 URL 换成已授权的接收端。修改立即生效。已有条目跳过创建；静态条目只读。

```bash
myrlet list webhooks
printf '%s\n' "$MYRLET_WEBHOOK_SECRET" | myrlet create webhook:ops-dynamic \
  --url https://hooks.example.com/myrlet \
  --event task.failed --event task.finished \
  --space general --secret-stdin
myrlet show webhook:ops-dynamic
myrlet update webhook:ops-dynamic --url https://hooks.example.com/v2 --enabled
```

密钥只从标准输入读取（`--secret-stdin`、`--bearer-token-stdin` 或 `--header-stdin <Name>`），使用 `$MYRLET_HOME/hub/mcp-events.key` 加密保存在 SQLite 中，接口只返回 `hasSecret`、`hasBearerToken` 和 `headerNames`，不返回值。静态 `hub.yaml` 中的 id 为只读，动态写入冲突时返回 `409 WebhookStaticConflict`；重复的动态 id 返回 `409 WebhookExists`。完整参数见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

Admin 也可以查看并吊销动态 Remote MCP Events 订阅：

```bash
myrlet list event-subscriptions
myrlet delete event-subscription:sub_0123456789abcdef0123456789abcdef
```

每次投递都是 Standard Webhooks JSON `POST`（`{"eventId","name","timestamp","data","cursor":null,"onboardingHint"}`），携带 `webhook-id`、`webhook-timestamp`；配置了 `secret` 时还会携带 `webhook-signature: v1,<base64>`（对 `"<eventId>.<timestamp>.<原始请求体>"` 计算 HMAC-SHA256）。`onboardingHint` 指向 `prompt:hub`；事件带 Space 时，还会在接收端行动前指向该 Space 的 `prompt:space:<id>`、`doc:space:<id>:memory` 与 `doc:space:<id>:board`。请先校验签名再信任内容，并按 `webhook-id`（`eventId`）去重——同一次事件的重试会复用同一个 `eventId`。

投递尽力而为，不保证顺序。Hub 校验 TLS，忽略代理设置，不跟随重定向。漏收通知或 Hub 重启后，先用 `show`、`list` 或 `owner brief` 回读再行动。参见[投递和重试](../../architecture/webhooks.md#delivery)。

取得接收端许可后，通过 Web UI 或 CLI 发送**真实**测试并检查回执。Hub 返回 HTTP 200 不代表接收端已接受请求：

```bash
myrlet webhook test ops-dynamic
myrlet --json list webhook-deliveries
```

`webhook test <id>` 会携带已配置的 bearer token 和/或签名，对静态或动态 Webhook 同步发送一条 `webhook.test` 事件，只尝试一次且不重试，并返回目标 HTTP 状态码、耗时及简要错误信息；对已禁用的条目同样可用。`list webhook-deliveries` 返回 Hub 内存中最近的已完成投递记录，最新在前且最多 50 条；每条记录包含 `eventId`、`webhookId`、`eventType`、`statusCode`、`attempts`、`latencyMs`、`timestampMs` 与 `error`，绝不包含密钥或事件正文，并在 Hub 重启后清空。完整规则由[Hub 出站 Webhook](../../architecture/webhooks.md#connectivity-test) 定义。 验证后可选清理：`myrlet delete webhook:ops-dynamic`（仅限动态条目）。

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

`show settings` 打印每个生效值及其 `source`（`override` 或 `default`）和启动 `default`。归档保留覆盖在下一次维护扫描时生效；MCP 模式、Admin bearer 开关和 allowlist 变更在下一请求即生效，并立即触发活跃 SSE/MCP 流重鉴权。OAuth 启用时，不允许同时清空两个有效 allowlist，以保持 Resource Server fail-closed。`bindAddr`、`uiEnabled`、`shutdownTimeoutMs`、静态 `webhooks` 以及 OAuth 的 `issuer`/`publicResourceUrl`/`jwksUrl` 仍只能通过 `hub.yaml` 配置，修改后仍需重启 Hub。接口契约由 [Hub API](../../architecture/hub-api.md) 和[存储 — 可覆盖默认值](../../architecture/storage.md#overridable-defaults)定义。 Web 的 Remote MCP 指示器可能显示 `Unknown`，因为 `GET /mcp` 需要 bearer 而非 Web cookie。核对 `hub.yaml` 中的 `mcp.enabled` 并用已授权客户端验证；仅缺少 OAuth 元数据不能判定 MCP 已关闭。

## 恢复 Admin 访问

Admin 凭据是每设备且可吊销的。如果最后一个 Admin CLI 凭据丢失，或共享 Web 登录凭据丢失或泄露，请在 Hub 主机上通过 `$MYRLET_HOME/hub/admin.sock` 使用 Hub Local Root 恢复（只接受操作系统管理员；受支持主机上的 UID 0）： 若只丢失 CLI 凭据，查明并仅吊销丢失的那条，再补发：

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list credentials --local
# 吊销前替换为已丢失凭据的 ID
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke 'credential:<credential-id>' --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create credential --local
```

更换已有 Web 登录凭据时**二选一**：`sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate password --local` 或 `sudo env MYRLET_HOME=/var/lib/myrlet myrlet rotate webtoken --local`。任一种操作都会结束全部浏览器会话。

**仅用于紧急重置。** `myrlet revoke --all --local` 会吊销所有设备凭据（`admin`、`owner`、`readonly`），清除 Web 登录凭据并结束所有浏览器会话。不要在补发凭据后运行。获准全量重置后，须重新引导访问并重新连接集成。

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

**关闭**（`SIGTERM` 或 `SIGINT`）会停止接收新工作。Hub 排空请求；Worker 关闭 WSS，在 `shutdownTimeoutMs` 内收尾。交互式 shim 与 Harness 可继续存活，并在复用原数据根重启后重连。停止不等于 Finish，请先核对原任务、`claimReleasedAtMs` 和 `controlAvailable`。

## 重载 Worker 配置

修改 `worker.yaml`，用 `myrlet check config` 验证，然后向 Worker 进程发送 `SIGHUP`：

```bash
kill -HUP '<worker-pid>'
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
| Worker 上报返回 `409 StaleWrite` | 检查连接和 Worker 锁由谁持有。常驻 Worker 使用当前连接令牌；Pull 要求无实时 WSS 且不带旧连接头。参见[当前连接](../../architecture/worker-protocol.md#current-connection)。 |
| `409 StaleObservation` | Progress 或 Result 写入携带的 `observedAtMs` 比已存储值更旧。较新的值保留；Worker 推进其时间戳。 |
| 生命周期报告被判定为陈旧、缺口或冲突 | Worker 按从 1 开始、单调递增的 `seq` 上报有序生命周期事件。陈旧、有缺口或冲突的报告会被拒绝；Worker 从其已确认的 `seq` 和摘要重新发送。检查 Worker 日志中反复出现的生命周期拒绝。 |
| Hub 无法启动 | 另一个进程持有 `hub/hub.lock`。错误会指出其 PID。不要删除活动锁；停止另一个进程。不兼容或外来的数据库会在首次使用时因缺少表或列而失败；请将其导出并按[备份与恢复](backup-and-recovery.md#schema-变更)启动全新数据库。 |
| Worker 无法启动 | 另一个进程持有 `worker/worker.lock`；`worker.yaml` 无效（运行 `myrlet check config`）；`worker/credentials.json` 绑定的 Hub 来源与 `worker.yaml` 不同（重新配对或导入）；发现切换前的 `task.json`；或 `MYRLET_HOME`/`worker.yaml` 未通过路径、符号链接或权限检查。Myrlet 会安全失败，而不是更改操作者文件。 |
| `SECURITY ERROR: Co-located Hub detected` | Worker 的 `MYRLET_HOME` 也持有 Hub 状态。请在独立的数据根上运行 Worker，或设置 `MYRLET_WORKER_EXECUTION_BOUNDARY=shared` 接受共享主机风险；参见[安全运维 — 让 Hub 与 Worker 使用独立的数据根](security.md#让-hub-与-worker-使用独立的数据根)。 |
| `403 NotTaskOwner` | 实时控制可见任务时，请 Admin 核查 `worker` 层级的 `collaborate` 授权。`take` 只改归属元数据，不改变权限。编辑任务需要 `owner` 或 `admin`。 |
| `myrlet append` 返回 `unavailable` 或 `rejected` | 用 `show` 重读，检查 `controlAvailable`、`taskNotLive`、`closing` 或 `--after-round` 不匹配引起的 `roundMismatch`。重启后等待控制通道确认可用。 |

### Harness 退出后任务仍被 claim

任务只有在两个事实都成立后才达到 `finished`：Worker 证明原进程组已消失或确实从未启动，且 Hub 接受了有序的 Finish 报告。任何打开的 Round 都会在该 Finish 之前结算。异常终止（`reason=terminated`），包括 spawn 失败或 Round 1 之前提前异常退出（以零 Round 的 `terminated` 事件和受限 stderr 诊断上报），会使任务进入终态 `failed` 而非 `finished`；上报了诊断时，Task 详情会暴露可读的 `failureDiagnostic`。在此之前 Worker 保留 claim 和 Slot；仅 `cancelled` 或 `failed` 不会释放它。不能仅凭心跳消失判断执行结束。

1. 检查 `myrlet show <task-id>` 和领取任务的 Worker 日志。出现 `recorded execution identity is unprovable` 或 `registered execution has no provable identity`，表示 Worker 无法证明进程已结束，因此其 Slot 保持占用，且不上报任何结果。
2. 如果进程仍在运行，等待它结束或取消任务。进程组消失后（包括操作者手动结束它），Worker 的探测会观察到并上报 Finish。 在 Linux 容器中，请确保 PID 1 能回收被收养的孤儿进程。残留的僵尸进程可能使进程组一直可见，导致 Worker 持续探测并占用 Slot。
3. 如果 Worker 离线或正在重连，待发送的生命周期报告会在 `task.json` 中按序保留，并在下一次连接时发送。
4. 如果结局永远无法证明，`owner` 或 `admin` 调用者可以用 `myrlet cancel <task-id> --reason "执行身份无法证明"` 明确终止任务。取消对任务立即成为终态，但不证明远程进程已停止，也不释放 claim；Slot 保留到 Worker 确认 Finish。依赖任务仍被阻塞。另行授权重试前，先核实可能已产生的副作用。

缺失的 Activity 条目属于可接受的丢失，从不阻塞 Finish。完整 stdout 保留在 Worker 的 `events.jsonl` 中，确认后也保留在[原始归档](tasks.md#下载原始-harness-stdout-归档)中。报告量有界；Hub 绝不无限等待可选遥测。

## 保持 Hub 与 Worker 一致

如果只更新已确认兼容的原生 Worker，可按[保持 Harness 运行的重启流程](backup-and-recovery.md#重启兼容的-worker保持-harness-运行)操作。Worker 重连期间，独立 shim 维持现有 Harness 运行。

预发布版本不保证不同版本间的协议兼容性。涉及 Hub、存储结构或兼容性未知的变更时，请按[升级与回滚](backup-and-recovery.md#升级与回滚)排空任务并同步升级。恢复提交前，确认 Worker 已重连，解除 draining，并验证一个测试任务能被领取、开启 Round 并达到 `finished`。
