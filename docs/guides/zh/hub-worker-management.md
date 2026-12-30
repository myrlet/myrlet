# Hub 与 Worker 管理

读完本指南，你将能够配对和批准 Worker、设置权限层级、轮换或吊销凭据、管理 capability 名称、Space 和作用域 Prompt，并验证 `worker.yaml` 的调度变更。完整命令语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)。每项操作的授权由[授权](../../architecture/authorization.md)定义；Space 模型由 [Space](../../architecture/spaces.md) 定义，Prompt 模型由[作用域 Prompt 与 Context](../../architecture/context.md)定义。

全局读者（`readonly`、`owner`、`admin`）可读取 Worker 状态、Space 和 Prompt。`worker` 层级凭据也能发现已获授权的 Space。管理操作需要 Admin。

## CLI 和外部集成认证

请 Admin 通过 `myrlet create credential [--tier admin|owner|readonly] [--label <text>]` 或 Web 对话框签发每设备凭据。首次引导时以 root 在 Hub 主机运行 `myrlet create credential --local`。在可信的操作者机器上按提示粘贴完整的 `<credentialId>.<secret>`：

```bash
myrlet login --hub-url 'https://hub.example.com'
```

登录会验证凭据、记住 Hub 并创建缺失的私有操作者根目录（优先 `MYRLET_HOME`，否则 `$XDG_CONFIG_HOME/myrlet` 或 `$HOME/.config/myrlet`）。不要与 Worker 共用。协调使用 `--tier owner`，监控使用 `--tier readonly`，用 `--label` 区分集成。管理 Webhook 需要 Admin。丢失凭据时由另一位 Admin 执行 `myrlet list credentials` 和 `myrlet revoke credential:<credential-id>`。

## 配对、批准并检查 Worker

```bash
# Admin：私下交付登记码。仅在信任本次配对时附加 --auto-approve。
myrlet --json enroll

# Worker 主机：设置 MYRLET_HOME 和 MYRLET_HUB_URL，私下输入登记码。
read -rs code
printf '%s\n' "$code" | myrlet pair --hub-url "$MYRLET_HUB_URL"
unset code

# 回到 Admin 终端：只批准 pending 的 Worker，使用 --auto-approve 时跳过。
myrlet --json list workers
myrlet --json approve 'worker:<worker-id>'
myrlet --json show 'worker:<worker-id>'
```

默认开启批准门禁。pending Worker 能连接并上报清单，但不能领取任务，也没有 `general` 的隐式访问权。`enroll --auto-approve` 只批准本次配对，不影响以后签发的登记码。参见[Worker 信任与批准](../../architecture/authorization.md#worker-trust-and-approval)。

仅当你确实需要改变全 Hub 后续配对的默认策略时，由 Admin 执行：

```bash
myrlet --json show policy
myrlet --json update policy --auto-approve true
```

Web UI 在 **Settings → Hub Configuration → Worker Approval Policy** 下暴露同一策略，并在 **Settings → Spaces & Work → Manage workers** 中提供相同的批准操作。

## 权限层级

Worker 凭据认证一个 `workerId`；Hub 分配由服务端控制的 `worker` 或 `owner` 层级。新配对默认为 `worker`。只有 Admin 可以提升或降级：

```bash
myrlet --json update 'worker:<worker-id>' \
  --permission-tier owner --name 'Builder'
```

`--name` 是可选的显示名称。它不改变 Worker 身份，也不创建 Agent 凭据。完整的层级权限表由[主体与权限层级](../../architecture/authorization.md#principals-and-permission-tiers)定义。

## 维护前排空 Worker

要在不中断当前任务的前提下让 Worker 退出轮转，可设置 Hub 侧的 draining 开关：

```bash
myrlet --json update 'worker:<worker-id>' --draining true
myrlet --json show 'worker:<worker-id>'
```

当 `draining` 为 `true` 时，Hub 不再向该 Worker 发送唤醒提示，并拒绝它的新 claim；已领取的 `running` 和 `idle` 任务继续执行、接收实时控制、正常报告和结算，队列中的任务可由其他符合条件的 Worker 领取。`myrlet list workers` 和 `show worker:<id>` 会显示该开关。当 Worker 报告 `activeTasks` 为零后，即可安全地停止或重启它以进行维护或升级。完成后清除开关以立即恢复新 claim：

```bash
myrlet --json update 'worker:<worker-id>' --draining false
```

该 Hub 存储的开关在重连和凭据轮换后保留，并在已吊销 Worker 重新配对时重置为 `false`。它不同于[运维](operations.md#drain-与关闭)中描述的进程内 `SIGUSR1` drain。规则由[Worker 信任与批准](../../architecture/authorization.md#worker-trust-and-approval)定义。

## 轮换与吊销凭据

轮换会立即使之前的凭据失效并关闭活动的 WSS 会话，同时保留权限层级。吊销会移除信任并断开 Worker。重新配对已吊销的 ID 会重新开始信任决定，把层级重置为 `worker`，并清除已存储的清单。规则由[配对与 Worker 凭据](../../architecture/authorization.md#pairing-and-worker-credentials)定义。长生命周期流会重新验证原始凭据，因此被轮换或吊销的凭据会停止接收事件。

### 轮换凭据

1. 停止 Worker 服务并确认它不再运行。当 Worker 持有 `worker/worker.lock` 时，`myrlet import worker` 会安全失败。
2. 在 Admin 主机上，把轮换后的凭据写入私有文件。`umask` 使其仅所有者可访问：
   ```bash
   umask 077
   myrlet --json rotate 'worker:<worker-id>' > /secure/worker-credentials.json
   ```
3. 通过经过认证的私密渠道把该文件传输到 Worker 主机。
4. 在 Worker 停止时导入它：
   ```bash
   myrlet import worker --file /secure/worker-credentials.json
   rm /secure/worker-credentials.json
   ```
   也接受 `myrlet import worker --stdin`。绝不要把凭据放进命令参数、shell 历史、日志、任务数据或聊天中。
5. 重启 Worker 并确认它重新连接：
   ```bash
   myrlet --json show 'worker:<worker-id>'
   ```
   确认 Worker 在线且已批准，并且能正常领取或连接。

### 吊销凭据

```bash
myrlet --json revoke 'worker:<worker-id>'
```

## 管理 capability 列表

Capability 命名 Harness 无法自行移除的环境约束，例如容器支持、硬件、网络可达性或主机访问。其定义由 [capability 列表](../../architecture/authorization.md#capability-list)定义；本节介绍相关操作。

```bash
myrlet --json list capabilities
myrlet --json create capability:gpu --description 'Host with an attached NVIDIA GPU'
myrlet --json delete capability:gpu
```

任务的 `requiredCapabilities` 必须引用此列表中的条目；未知名称会被拒绝。Worker `worker.yaml` 中的 capability 由操作者选择，列表中缺失的名称会报告为 `unknownCapabilities`，但不阻塞连接或调度。参见 [capability 列表](../../architecture/authorization.md#capability-list)。

## 管理 Space

Space 是任务的逻辑分组，具有 id 和显示名称，可选地携带一个共享 Prompt；它不是文件系统工作区、沙箱或 Worker 亲和性。

```bash
myrlet --json list spaces
myrlet --json create space:release-1 --name 'Release 1'
myrlet --json update space:release-1 --name 'Release 1 (Q4)'
```

`general` 始终存在且不可删除。被任何任务（包括终态任务）引用的 Space 不可删除。任务用 `--space` 选择一个 Space；未知 id 会被拒绝。删除 Space 会同时删除其显式授权和 Space Prompt。

`general` 向每个已批准的 Worker 授予 `collaborate`。其他 Space 默认受限，直到 Admin 授予 Worker `read`（可发现并完整读取任务，包括未经脱敏的原始归档，但不能据此领取或实时控制）或 `collaborate`（还可领取并运行排队任务，以及对同一 Space 中另一个实时任务执行 Append/Interrupt/Close）。

```bash
myrlet --json update space:release-1 --grant-worker '<worker-id>' --access collaborate
myrlet --json show space:release-1 --grants
myrlet --json update space:release-1 --revoke-worker '<worker-id>'
# 可选：清理不再使用的示例 Space
myrlet --json delete space:release-1
```

撤销授权不会搁置 Worker 已经领取的任务。参见 [Space — Worker Space 授权](../../architecture/spaces.md#worker-space-grants)。

## 管理 Prompt

恰好有三种 Prompt 作用域，每种最多持有一个 Markdown Prompt：

| 作用域 | 目标 | 适用于 |
| --- | --- | --- |
| Hub | `prompt:hub` | 每次任务 claim。 |
| Space | `prompt:space:<space-id>` | 该现有 Space 中任务的 claim。 |
| Worker | `prompt:worker:<worker-id>` | 该现有 Worker 发起的 claim。 |

四层放置清单、起步模板与功能性 Role 蓝图见 [Prompt 与 Role 架构](prompt-and-role-architecture.md)。

把源文件保留在你自己的布局中；每个作用域一个文件最简单。推荐的目录树：

```text
prompts/
├── myrlet.md            # hub
├── spaces/
│   ├── general.md       # space:general
│   └── homelab.md       # space:homelab
└── workers/
    └── ABCDEFGHJKMNPQRT.md         # worker:ABCDEFGHJKMNPQRT
```

用 `update` 发布每个文件（不存在时创建 Prompt，存在时替换），然后读取或删除它：

```bash
myrlet --json list prompts
myrlet --json update prompt:hub --file prompts/myrlet.md
myrlet --json update prompt:space:homelab --file prompts/spaces/homelab.md
myrlet --json show prompt:space:homelab
myrlet --json delete 'prompt:worker:<worker-id>'
```

- 全新的 Hub 以一个可编辑的 Hub Prompt 启动，标签为 **Myrlet default**。`myrlet show prompt:hub` 打印实际存储的文本；`--json` 报告 `isDefault`。编辑它会将标签改为 **Customized**。重启或升级会保留该编辑。
- 新的 Space（包括 `general`）和新登记的 Worker 都以空 Prompt 启动。Web 编辑器显示作用域特定的提示，但该提示不会被存储或发送给 Harness。使用 `update prompt:<id>` 添加第一段文本。
- 每个作用域或命名 key 只有一个可选槽位，因此没有单独的创建命令；`update prompt:<id>` 同时完成创建和替换。
- 带作用域的 ID 要求 Space 或 Worker 已经存在；命名 key 不需要目标资源。保留或格式错误的 Prompt ID 或无效文本会被拒绝；未配置的 Prompt 或 key 读取或删除时报告为未找到。
- 删除 Hub Prompt 会使其保持为空：重启不会恢复默认值或替换为隐藏文本。现有安装不会与默认值自动合并；它们当前的 Prompt 会保留。
- Prompt 文本是 UTF-8 Markdown，最大 64 KiB，且不得包含机密；它是 Harness 可读的执行上下文，不是安全边界。这些规则和确切字段边界由[作用域 Prompt 与 Context](../../architecture/context.md#scoped-prompts)定义；本指南不再重述。

### 独立命名 Prompt

对于 Owner 需要显式选择的可复用指令，可以存储独立的 key → Markdown Prompt。键匹配 `[a-z0-9][a-z0-9._-]{0,63}`（最多 64 个字符），不能使用保留字 `hub`、`space` 或 `worker`；格式错误的带作用域 ID 会被拒绝。命名 Prompt 不需要 Space 或 Worker 目标，沿用相同的 Admin 写入与 全局 读取权限，以及 `list`、`show`、`update`、`delete`：

```bash
myrlet update prompt:review --file review.md
myrlet show prompt:review
myrlet submit --title 'Review PR #123' --prompt "$(myrlet show prompt:review)"
```

命名 Prompt 不是第四个 claim 作用域。其内容可经 Task prompt 进入 `myrlet context`：手动复制，或提交时使用通过 `promptKey` 引用它的 Role。修改只影响后续提交，不改写已有任务。Web 编辑器管理作用域 Prompt。参见[命名 Prompt](../../architecture/context.md#named-prompts)。

首次提交的 claim 会把三个作用域 Prompt 的文本与任务定义一起快照并存储在任务上，供该 claim 在全部 Round 之间使用；编辑或删除 Prompt 只影响未来的 claim。claim 随后通过 `myrlet context <task-id>` 返回完整 Context。Hub 不再存储 Skill：请把 Skill（包括随附的 Myrlet Agent Skill）原生安装到每个 Harness 中。参见[作用域 Prompt 与 Context](../../architecture/context.md#removed-catalog-and-skills)。

## Worker 配置

先按 [Harness 设置](harness-setup.md)配置名为 `dsh` 的适配器。单独使用 `--add-executor acp:dsh` 只添加别名，不指定可执行文件或参数，默认会在 PATH 查找 `acp`。更新**已有**适配器：

```bash
myrlet show worker-config
myrlet update worker-config --set-executor-models dsh=deepseek-chat
myrlet check config
```

`myrlet update worker-config` 只修改可热更新的清单字段（`slots`、`capabilities`、`executors` 和 `models`），运行与 `myrlet check config` 相同的结构校验和可执行文件预检，并在保留 `hub`、`hubCaFile` 和 `shutdownTimeoutMs` 的前提下以私有权限原子替换文件；无效输入不会改动原文件。可热更新的清单和 Executor 设置在收到 `SIGHUP` 后生效，不会中断在线任务；修改 `hub`、`hubCaFile` 或 `shutdownTimeoutMs` 仍需要编辑文件并先 drain 再重启 Worker。参见[重载 Worker 配置](operations.md#重载-worker-配置)。
