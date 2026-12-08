# Hub 与 Worker 管理

本指南涵盖维持 Myrlet 集群可用的 Admin 与 Owner 操作：配对、批准、权限层级、凭据轮换、capability 名称、逻辑 Space 以及作用域 Markdown Prompt。确切命令语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)。每项操作的授权由[授权](../../architecture/authorization.md)定义；Space 模型由 [Space](../../architecture/spaces.md) 定义，Prompt 模型由[作用域 Prompt 与 Context](../../architecture/context.md)定义。

大多数写操作需要 Admin 凭据。除非另有说明，Worker 状态、Space 和 Prompt 的读取对 Owner 和 Admin 开放。

## 以 Admin 身份认证

在操作者机器上，一次性获取每设备 Admin CLI 凭据：

```bash
export MYRLET_HUB_URL='https://hub.example.com'
export MYRLET_HOME="$HOME/.local/share/myrlet"   # trusted operator root; login writes here
install -d -m 0700 "$MYRLET_HOME"
myrlet login
```

`myrlet login` 需要 `MYRLET_HOME`，因为它要写入 `$MYRLET_HOME/credentials.json`（`0600`）；没有它，命令会以用法错误退出。绝不要把该根指向 Worker 或 Harness 环境。请从现有 Admin CLI、Web UI，或（对于首个 Admin）在 Hub 主机上用 `sudo env MYRLET_HOME=/var/lib/myrlet myrlet approve device:<request-id> --local` 批准打印出的请求。凭据绑定到 Hub 的 `hubId` 和来源。要吊销丢失的设备，请从另一个 Admin 列出并吊销它：`myrlet list devices` 和 `myrlet revoke credential:<credential-id>`。

## 配对、批准并检查 Worker

```bash
# Issue a one-time code (deliver it privately)
myrlet --json enroll

# On the Worker host
printf '%s\n' "$code" | worker pair --hub-url "$MYRLET_HUB_URL"

# Approve the pending Worker
myrlet --json list workers
myrlet --json approve worker:<worker-id>
myrlet --json show worker:<worker-id>
```

批准门禁（`requireWorkerApproval`）默认开启。待批准的 Worker 会连接、报告其清单并可读取，但不领取任何工作。批准影响之后的决定，绝不追溯作用于已提交的 claim。门禁语义由 [Worker 信任与批准](../../architecture/authorization.md#worker-trust-and-approval)定义。

要更改之后配对的默认值：

```bash
myrlet --json show policy
myrlet --json update policy --auto-approve true
```

Web UI 在 **Settings → Security & Trust** 下暴露同一策略，并在 Workers 页面提供相同的批准操作。

## 权限层级

Worker 凭据认证一个 `workerId`；Hub 分配由服务端控制的 `worker` 或 `owner` 层级。新配对默认为 `worker`。只有 Admin 可以提升或降级：

```bash
myrlet --json update worker:<worker-id> \
  --permission-tier owner --name 'Builder' --role coding
```

`--name` 是可选的显示名称；`roles` 只用于软性的 `preferredRole` 匹配。两者都不改变 Worker 身份，也不创建 Agent 凭据。完整的层级权限表由[主体与权限层级](../../architecture/authorization.md#principals-and-permission-tiers)定义。

## 轮换与吊销凭据

轮换会立即使之前的凭据失效并关闭活动的 WSS 会话，同时保留权限层级。吊销会移除信任并断开 Worker。重新配对已吊销的 ID 会重新开始信任决定，把层级重置为 `worker`，并清除已存储的清单。规则由[配对与 Worker 凭据](../../architecture/authorization.md#pairing-and-worker-credentials)定义。长生命周期流会重新验证原始凭据，因此被轮换或吊销的凭据会停止接收事件。

### 轮换凭据

1. 停止 Worker 服务并确认它不再运行。当 Worker 持有 `worker/worker.lock` 时，`credential-import` 会安全失败。
2. 在 Admin 主机上，把轮换后的凭据写入私有文件。`umask` 使其仅所有者可访问：
   ```bash
   umask 077
   myrlet --json rotate worker:<worker-id> > /secure/worker-credentials.json
   ```
3. 通过经过认证的私密渠道把该文件传输到 Worker 主机。
4. 在 Worker 停止时导入它：
   ```bash
   worker credential-import --file /secure/worker-credentials.json
   rm /secure/worker-credentials.json
   ```
   也接受 `credential-import --stdin`。绝不要把凭据放进命令参数、shell 历史、日志、Task 数据或聊天中。
5. 重启 Worker 并确认它重新连接：
   ```bash
   myrlet --json show worker:<worker-id>
   ```
   确认 Worker 在线且已批准，并且能正常领取或连接。

### 吊销凭据

```bash
myrlet --json revoke worker:<worker-id>
```

## 管理 capability 列表

Capability 命名 Harness 无法自行移除的环境约束，例如容器支持、硬件、网络可达性或主机访问。其定义由 [capability 列表](../../architecture/authorization.md#capability-list)定义；本节介绍相关操作。

```bash
myrlet --json list capabilities
myrlet --json create capability:gpu --description 'Host with an attached NVIDIA GPU'
myrlet --json delete capability:gpu
```

Task 的 `requiredCapabilities` 必须引用此列表中的条目；未知名称会被拒绝。Worker `worker.yaml` 中的 capability 由操作者选择，列表中缺失的名称会报告为 `unknownCapabilities`，但不阻塞连接或调度。参见 [capability 列表](../../architecture/authorization.md#capability-list)。

## 管理 Space

Space 是 Task 的逻辑分组，具有 id 和显示名称，可选地携带一个共享 Prompt；它不是文件系统工作区、沙箱或 Worker 亲和性。

```bash
myrlet --json list spaces
myrlet --json create space:release-1 --name 'Release 1'
myrlet --json update space:release-1 --name 'Release 1 (Q4)'
myrlet --json delete space:release-1
```

`general` 始终存在且不可删除。被任何 Task（包括终态 Task）引用的 Space 不可删除。Task 用 `--space` 选择一个 Space；未知 id 会被拒绝。参见 [Space](../../architecture/spaces.md)。

## 管理作用域 Prompt

恰好有三种 Prompt 作用域，每种最多持有一个 Markdown Prompt：

| 作用域 | 目标 | 适用于 |
| --- | --- | --- |
| Hub | `prompt:hub` | 每次 Task claim。 |
| Space | `prompt:space:<space-id>` | 该现有 Space 中 Task 的 claim。 |
| Worker | `prompt:worker:<worker-id>` | 该现有 Worker 发起的 claim。 |

把源文件保留在你自己的布局中；每个作用域一个文件最简单。推荐的目录树：

```text
prompts/
├── myrlet.md            # hub
├── spaces/
│   ├── general.md       # space:general
│   └── homelab.md       # space:homelab
└── workers/
    └── wkr_….md         # worker:wkr_…
```

用 `update` 发布每个文件（不存在时创建 Prompt，存在时替换），然后读取或删除它：

```bash
myrlet --json list prompts
myrlet --json update prompt:hub --file prompts/myrlet.md
myrlet --json update prompt:space:homelab --file prompts/spaces/homelab.md
myrlet --json show prompt:space:homelab
myrlet --json delete prompt:worker:<worker-id>
```

- 全新的 Hub 以一个可编辑的 Hub Prompt 启动，标签为 **Myrlet default**。`myrlet show prompt:hub` 打印实际存储的文本；`--json` 报告 `isDefault`。编辑它会将标签改为 **Customized**。重启或升级会保留该编辑。
- 新的 Space（包括 `general`）和新登记的 Worker 都以空 Prompt 启动。Web 编辑器显示作用域特定的提示，但该提示不会被存储或发送给 Harness。使用 `update prompt:<scope>` 添加第一段文本。
- 每个作用域只有一个可选槽位，因此没有单独的创建命令；`update prompt:<scope>` 同时完成创建和替换。
- Space 或 Worker 必须已经存在。格式错误的 Prompt ID 或无效文本会被拒绝；未配置的 Prompt 读取或删除时报告为未找到。
- 删除 Hub Prompt 会使其保持为空：重启不会恢复默认值或替换为隐藏文本。现有安装不会与默认值自动合并；它们当前的 Prompt 会保留。
- Prompt 文本是 UTF-8 Markdown，最大 64 KiB，且不得包含机密；它是 Harness 可读的执行上下文，不是安全边界。这些规则和确切字段边界由[作用域 Prompt 与 Context](../../architecture/context.md#scoped-prompts)定义；本指南不再重述。

首次提交的 claim 会把三个 Prompt 文本与 Task 定义一起快照并存储在 Task 上；编辑或删除 Prompt 只影响未来的 claim。claim 随后通过 `myrlet context <task-id>` 返回完整 Context。Hub 不再存储 Skill：请把 Skill（包括随附的 Myrlet Agent Skill）原生安装到每个 Harness 中。参见[作用域 Prompt 与 Context](../../architecture/context.md#removed-catalog-and-skills)。

## Worker 配置

调度清单（`slots`、`capabilities`、`executors`，以及每个 Executor 的参考性 `models`）位于 `worker.yaml`，而不在 Hub 中。用 `worker check-config` 验证更改；有效的调度变更会让 Worker 重新连接并立即生效。参见[`worker.yaml`](../../architecture/storage.md#workeryaml)和[调度变更重载](../../architecture/worker-protocol.md#scheduling-change-reload)。
