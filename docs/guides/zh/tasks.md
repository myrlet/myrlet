# 如何在同一 Myrlet 任务中继续多轮工作？

提交 Myrlet 任务时指定 `--completion-policy manual`，等任务进入 `idle` 状态。用 `myrlet append` 向同一任务 ID 发送新指令，在原生 Session 中开启下一轮，全部完成后用 `myrlet close` 关闭任务。

使用 `owner` API 凭据、`owner` 层级 Worker 或 Admin 管理任务。只需全局观察时使用 `readonly`。参见 [Owner Agent 指南](agent-integration.md#身份认证)。

Myrlet 以 CLI 为主：这些命令通常由你自己的编码 Harness 以 Owner Agent 身份运行，Web 界面中的任务工作区只供查看。规范的 Task 与 Round 模型见[任务模型](../../architecture/task-model.md)；完整的命令语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

**Task 是工作单位；Round 是交互单位；Idle 分隔 Round。** 一个 Task 在多个 Round 之间保留其 ID、所有权、依赖、claim、Slot 和实时原生执行。Round 是一段连续的实际工作时间，从 1 开始编号。相邻两个 Round 之间必须有 Worker 实际观测到的 Idle 边界；没有 Idle 分隔的连续跟进输入属于同一个 Round。被拒绝的输入不会创建 Round。

## 创建草稿并手动触发

**目标：** 先用一个稳定的任务 ID 保存可复用的定义，但暂不授权执行；准备好后释放同一个 ID。创建草稿只需标题，触发前再补全可执行定义。

```bash
# 创建草稿
myrlet --json create task --space myrlet --title 'Center the empty canvas'
# 返回 status 为 "draft" 的 TaskReceipt

# 填写可执行定义
myrlet --json update '<task-id>' \
  --prompt 'Center the empty state within the visible canvas' \
  --preferred-executor-kind pi

# 准备好后释放现有的任务 ID
myrlet --json trigger '<task-id>' --idempotency-key release-A
```

触发会验证定义并应用常规就绪规则：当每个依赖条件都满足时为 `queued`，否则为 `held`。任务 ID 不变。Worker 的 claim 会提交 `starting`；实际执行打开第 1 个 Round 并把任务移到 `running`。不完整的草稿返回 `400 InvalidInput` 并保持草稿状态。草稿绝不被领取、唤醒或计入 queued 积压；符合条件的空闲 Worker 也无法释放它。

草稿只能通过显式 `trigger` 手动释放，不再创建后继草稿。自动释放由独立的 Schedule 记录负责（`create schedule`、`update schedule:<id>`、`delete schedule:<id>`）。

## 使用独立 Schedule 安排工作

Schedule 是独立记录，不是草稿或 Task。全局读者可列出并查看，`owner` 或 `admin` 可创建、编辑、暂停、恢复及删除；Task 的 owner 分配不是授权边界。到期的 Schedule 会在单个事务中根据其 Task Definition 模板创建普通 Task（不设 Task owner），并记录 occurrence 身份，使重启或重复扫描不会为同一个 occurrence 创建第二个 Task。重复 Schedule 会推进到触发时间之后的第一个完整间隔；一次性 Schedule 在触发后清除其触发时间。Web UI 只对独立 Schedule 提供只读监控；创建、编辑、暂停/恢复和删除请通过 CLI 或 Owner Agent 完成。

Schedule 的 Task Definition 模板不能设置 `role` 或 `handle`：两者只用于 Task 提交，Hub 会以 `400 InvalidInput` 拒绝其中任一项。

```bash
# 从五分钟后开始，然后每 24 小时重复。
at_ms=$(( ($(date +%s) + 300) * 1000 ))
myrlet --json create schedule --name 'Dependency audit' --file task.json \
  --next-trigger-at-ms "$at_ms" --repeat-every-seconds 86400 \
  --idempotency-key audit-schedule-1
myrlet --json list schedules
myrlet --json show 'schedule:<schedule-id>'
myrlet --json update 'schedule:<schedule-id>' --schedule-enabled false   # 暂停
myrlet --json update 'schedule:<schedule-id>' --schedule-enabled true    # 恢复
myrlet --json update 'schedule:<schedule-id>' --next-trigger-at-ms '<new-unix-ms>'
myrlet --json delete 'schedule:<schedule-id>'
```

把触发时间重设到已经记录的 occurrence 时刻会被拒绝为无效输入。无效模板会使触发事务失败且不创建 Task。Task 定义不再携带 `triggerAtMs`、`repeatEverySeconds` 或 `repeat`。

## 提交 Task

**目标：** 创建一个任务并放入队列，或因依赖未满足而保持挂起。

提交即授权执行。没有单独的 dispatch 命令。

```bash
myrlet --json submit \
  --idempotency-key auth-refactor-review-1 \
  --title 'Review the auth refactor' \
  --prompt 'Review the diff between main and the auth-refactor branch. Report risks and missing tests.'

# 跟踪它
myrlet --json show '<task-id>'
```

当每个已声明的依赖条件都满足时，任务变为 `queued`，否则为 `held`。`held` 任务会在 `blockedBy` 中报告阻塞 ID、状态和条件。`finished` 依赖等待前置任务完成；`idle` 依赖由原因 `idle` 的持久 Round 结算或 Finish 满足。就绪表由[提交与就绪](../../architecture/task-model.md#submission-and-readiness)定义。

常用提交选项：

| 需求 | 选项 |
| --- | --- |
| 子任务 | `--parent-task-id <id>`（最多 5 层） |
| 后续谱系 | `--source-task-id <id>`（指向更早任务的不可变链接） |
| 同级依赖，完成后满足 | `--depends-on <id>`（可重复） |
| 同级依赖，持久 idle Round 或 Finish 后满足 | `--depends-on-idle <id>`（可重复） |
| 逻辑分组 | `--space <id>`（默认 `general`） |
| 必需环境 | `--capability <name>`（来自 Hub capability 列表） |
| 结构化上下文 | `--input <json>`、`--expected-output <json>`、`--ref <text>` |
| 软路由 | `--preferred-executor-kind claude\|codex\|pi\|acp\|process`、`--preferred-executor-name <name>` |
| Harness 模型 | `--preferred-model <model>`（省略则使用 Harness 默认值） |
| 结束策略 | `--completion-policy auto\|manual` |
| 领取优先级 | `--priority high\|normal\|low`（默认 `normal`） |
| 完整定义文件 | `--file task.json` |

`--preferred-model` 会原样传给运行该任务的 Harness。Worker 清单会公布每个 Executor 由操作者维护的模型列表，但该列表仅供参考：未公布的显式值仍会被接受，也不会针对已公布列表进行验证。当 Worker 配置多个具名 `acp` 实例时，`--preferred-executor-name` 可按精确别名选择实例，或按已公布模型的精确匹配优先选择该实例；否则按声明顺序选择。用 `myrlet show worker:<worker-id>` 检查 Worker（添加 `--json` 可获得相同清单的结构化数据）。

每次新提交使用唯一的 `--idempotency-key`。丢失响应时，用原键和原请求体重试。幂等键按操作和有效调用者区分：每个 CLI/API 凭据使用自己的 `credential_id`，所有浏览器会话共用一个 Web 登录作用域，每个 OAuth 主体使用其稳定 subject，每个 Worker 使用其 Worker ID。`submit` 打印回执（`id`、`status`、`ownerWorkerId`），`trigger` 返回 `taskId` 和 `status`。用 `show` 查询当前状态。

唤醒扫描和领取候选会按 `high`、`normal`、`low` 的顺序访问就绪任务，同一优先级内保持先进先出的到达顺序。一次 claim 仍只针对一个指定任务提交：优先级绝不抢占，多个 Worker 或显式 claim 可能竞争，因此不能保证较低优先级任务始终未被领取。优先级绝不凌驾于依赖就绪之上：`held` 任务无论优先级如何都不可领取。没有优先级老化或防饿死保证。`list tasks` 与 `show` 会展示优先级；参见[任务优先级](../../architecture/task-model.md#task-priority)。

## 跨 Round 继续同一份工作

**目标：** 在 Owner 与 Worker 反复迭代时，保留同一个 Task 和同一个 claim。

manual 任务结算后进入 `idle`，claim 与实时原生执行仍然保留。后续授权的 `append` 会在同一原生 Session 中开启新的 Round；不必为每一轮 review 新建任务。只有当你确实想要一个具有全新原生执行、独立调度的独立任务时，才使用 `sourceTaskId`。

- 发送新输入前先读取已结算的 Round：`myrlet --json show '<task-id>' --round '<number>'`；读取 Activity 用 `myrlet --json activity '<task-id>'`，并按每个条目的 `roundNumber` 客户端过滤。
- 把持久交接事实——文件路径、分支与提交坐标、发现——写入 Task Result（`result.md`），而不只是留在原生对话里。
- 被拒绝的输入会让任务保持 `idle` 且不打开 Round。完整任务记录暴露 `lastRejectedRequestId`，Owner 无需猜测即可关联空闲起因。
- 如果某个 Task 方向已经错误，`cancel` 它并提交一个关联的后续 Task，而不是试图抹除它的历史。

每个 Task 仍在自己的每任务目录中启动全新的原生 Session；Myrlet 绝不会恢复另一个 Task 的 Session。Round 是同一次实时执行内部的交互，不是 Session 恢复机制。

### 交接给独立的 Task

**目标：** 把持久发现交给一个具有独立调度、所有权或原生执行的任务。

```bash
# 检查更早任务的发现、Round Result 和 Task Result
myrlet --json show '<earlier-task-id>'
myrlet --json rounds '<earlier-task-id>'
myrlet --json activity '<earlier-task-id>' --limit 200

# 提交一个通过 sourceTaskId 关联的干净后续任务
myrlet --json submit \
  --idempotency-key auth-refactor-apply-1 \
  --source-task-id '<earlier-task-id>' \
  --title 'Implement auth refactor option B' \
  --prompt 'Apply option B from the earlier review on branch feat/auth-refresh (src/auth/token.rs). Run unit tests and attach the patch.'
```

把可复用的项目约定放进 Space Prompt，并指示 Harness 把具体文件路径、分支/提交坐标和结论记录到 `result.md`（以及通过 `myrlet attach` 提交任何补丁或生成文件），以便后续工作可以直接行动，无需从头重新探索，即使跨不同 Worker 或 Harness 类型也是如此。

## 提交 bundle

**目标：** 把最多 100 个相关任务作为一个原子事务提交。

`myrlet import --file <bundle>` 接受 JSON Task Bundle 或 YAML 模板（`.yaml`/`.yml`）。每个
条目可以使用 Hub 上已存储的
[Role](../../architecture/collaboration.md#roles-and-readable-handles) 提供默认值、设置可读
`handle`，并用 `dependsOn`（`finished`）或 `dependsOnIdle`（`idle`）声明 bundle 内依赖。
bundle 内的 `parentTaskId` 与依赖值可以是同一文件内的 `clientRef` 或 `@handle`：

```yaml
tasks:
  - clientRef: build
    handle: build
    title: Build {version}
    prompt: Build and test release {version}.

  - clientRef: verify
    handle: verify
    title: Verify {version}
    prompt: Verify release {{version}}.
    dependsOn: '@build'

  - clientRef: gate
    handle: gate
    title: Release gate
    prompt: Approve release {version}.

  - clientRef: publish
    handle: publish
    role: release
    spaceId: general
    title: Publish {version}
    prompt: Publish the verified build.
    dependsOn: verify
    dependsOnIdle: '@gate'
```

请把 `release` 替换为 Hub 上已存在的 Role；如果不使用 Role，请删除 `role` 行。`clientRef`
用于标识模板文件内的条目，`handle` 则是创建在 Hub 上的可读 Task handle。条目字段会覆盖
Role 默认值，因此这里的显式 `spaceId` 即使在该 Role 默认属于其他 Space 时也会让示例保持在
同一个 Space 内。

展开变量并检查排序后的计划，不联系 Hub：

```bash
myrlet import --file release.yaml --var version=1.4.0 --dry-run
```

`--var` 可重复使用，并替换字符串值中的 `{key}` 和 `{{key}}`。缺少变量时，命令会在提交前
停止。在 `--dry-run` 与实际导入中，CLI 都会把 bundle 内的父任务和前置任务排在子任务或依赖
方之前，并拒绝未解析的本地引用、解析后重复的依赖、以自身为父任务的情况，以及父级或依赖
环。实际导入随后会原子地发送 Bundle：

```bash
myrlet --json import --file release.yaml \
  --var version=1.4.0 --idempotency-key release-1.4.0-1
```

该事务应用相同的就绪规则。事务后所有依赖条件均已满足的任务变为 `queued`；其余保持
`held`。它绝不选择 Worker 或领取任务。`--dry-run` 只检查本地可用信息；它不会解析 Role
默认值，也不会校验 Hub 上的 Role、Space 或外部 Task ID。完整参数见
[CLI 参考](../../../skills/myrlet/references/cli.md#task-coordination)，Bundle 行为由
[任务 Bundle 导入](../../architecture/task-model.md#task-bundle-import)定义。

## 检查 Task、Round 与阻塞项

**目标：** 弄清任务在等待什么、已经跑了哪些 Round，以及现在能否控制它。

```bash
myrlet --json list tasks --status held
myrlet --json list tasks --status idle
myrlet --json list tasks --space general --limit 100
myrlet --json show '<task-id>'
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json rounds '<task-id>'
myrlet --json show '<task-id>' --round 2
myrlet --json activity '<task-id>'  # Task 全局流；按 roundNumber 客户端过滤
```

- 当你拥有完整读取权限时，`show` 返回完整任务：定义、`status`、claim、`blockedBy`、`rounds` 统计对象、连接与控制事实（`workerOnline`、`controlAvailable`）、`claimReleasedAtMs`、Task Result、Artifact 元数据、Link、运行记录以及 `activityCount`。Hub 不再存储 Task 级 Progress 或 Usage；两者都从 Round 派生。
- `rounds` 按 Round 编号升序列出摘要。每个摘要携带 `taskId`、`number`、`startedAtMs`、`endedAtMs`、结算后的 `settledReceivedAtMs`、结算 `reason`、由实时输入开启时的关联 `requestId`、`usage`、可选的 `toolDurationMs`/`toolCallCount`/`toolErrorCount`、`completedSteps`、`knownSteps` 和 `hasResult`。`rounds` 的人类可读输出还会在已观测时显示工具耗时占比和错误率。分页有界（默认 20，最大 100），存在更多 Round 时返回 `nextAfter`，用 `--after <number>` 继续。对应 API 路由为 `GET /v1/tasks/{id}/rounds?after=&limit=` 和 `GET /v1/tasks/{id}/rounds/{number}`，由 [Hub API](../../architecture/hub-api.md)定义。
- `show ... --round <number>` 返回单个 Round 详情：其摘要（`hasResult` 表示是否存在 Round Result）以及该 Round 的 Progress 步骤和 Round Result 文本。Round 以 `idle`、`interrupted`、`closed`、`terminated`、`cancelled` 或 `timeout` 原因结束；没有完整输出时 Round Result 可能缺失，且它与 Task Result 相互独立。
- `tree` 返回有界层级；`eligibility` 解释任务现在是否可领取以及缺少什么。
- `activity` 读取从 Harness 自身 stdout 投影出的 Task 级 Activity 时间线，从 `seq 0` 开始。条目可能带有 Round 关联（`roundNumber`）和 `parentSeq` 分组。Activity 是单一的 Task 全局有序流，不按 Round 过滤：CLI 的 `activity` 不接受 `--round`，`GET /v1/tasks/{id}/activity?round=<number>` 会以 `400 InvalidInput` 拒绝，调用方按每个条目的 `roundNumber` 客户端过滤。它是尽力而为的：条目可能缺失或迟到，`seq` 可能有空缺，因此绝不是完成的证据。空 stdout 不产生任何条目；任务 Prompt 不是 Activity 条目。完整输出见下文的原始归档。

`show` 把 claim 容量与连接性同生命周期分开报告：

| 字段 | 含义 |
| --- | --- |
| `rounds.current` | 当前打开的 Round 编号；没有打开的 Round 时缺失。 |
| `rounds.observed` / `rounds.settled` | Hub 已知的 Round 数 / 已有持久结算的 Round 数。 |
| `rounds.settledReceivedAtMs` | 最近一次被 Hub 接受结算的接收时间；结算前缺失。绝不是 Worker 时钟的 `endedAtMs`。 |
| `rounds.completedSteps` / `rounds.knownSteps` | 已知 Round Progress 快照的合计；未知的未来工作不会被猜测。 |
| `rounds.activeMs` | 已结算 Round 的时长总和。 |
| `rounds.usage` | 派生的 token Usage；`null` 表示未知，绝不表示零。 |
| `workerOnline` | 当前 Worker 连接状态。不能证明原生执行可达，也不能证明它已停止。 |
| `controlAvailable` | 当前连接已证明该任务存在可用的实时控制通道。陈旧采样绝不会让任务变成可操作。 |
| `claimReleasedAtMs` | claim 实际释放的时间，通常在确认 Finish 之后。仅凭终态不会释放 Slot。 |
| `lastRejectedRequestId` | 完整任务详情中，Worker 在没有打开 Round 的情况下明确拒绝的最后一次控制请求 ID。 |

`held` 任务不可领取。通过完成前置任务（Finish 会释放等待中的同级任务）、让 manual 前置任务结算一个持久的 `idle` Round（满足 `idle` 边）或编辑其依赖来修复它。`cancelled` 的前置条件会让依赖者保持 `held`，除非持久的 `idle` Round 已经满足了该条件。

## 编辑未领取的 Task

**目标：** 在 Worker 领取之前修改任务的定义或依赖。

当任务处于 `draft`、`held` 或 `queued` 时，你可以更改其定义或依赖：

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --title 'New title'
myrlet --json update '<task-id>' --priority high
myrlet --json update '<task-id>' --handle review-42
myrlet --json update '<task-id>' --clear-handle
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json update '<task-id>' --clear-capabilities
myrlet --json update '<task-id>' --clear-preferred-worker
```

省略的字段保持不变；CLI 只发送指定的字段，由 Hub 合并。提交时的 `role` 不能通过 PATCH 修改。`parentTaskId`、`sourceTaskId` 和 `clientRef` 不可变。依赖变化时，Hub 会重新验证同 Space 同级规则并拒绝环路，重新计算 `held` ⇄ `queued`，并重新发出唤醒。如果 claim 在竞争中获胜，编辑会以 `409 InvalidTransition` 失败，已领取的任务保留其执行上下文。参见[对未领取任务的编辑](../../architecture/task-model.md#edits-to-an-unclaimed-task)。

任务一旦进入 `starting`、`running`、`idle` 或 `closing` 就已领取，该 claim 期间定义固定不变。此后应使用控制操作，而不是编辑。

## 取消、Finish 与重试

**目标：** 停止工作，或启动一个有关联的替代任务。

```bash
# 取消任何非终态任务
myrlet --json cancel '<task-id>' --reason 'superseded'

# 从现有定义创建新任务，并通过 sourceTaskId 关联
myrlet --json retry '<task-id>'
```

- `cancelled` 对任务而言立即成为终态。之后的结算或 Finish 报告绝不覆盖它，取消也不证明远程进程已停止。之前已接受的、有序的生命周期报告仍会继续流入作为证据，但无法把任务移出 `cancelled`。
- 仍在运行的 claim 会保留到领取 Worker 确认 Finish。`claimReleasedAtMs` 是权威的释放事实；仅 `cancelled` 并不意味着 Slot 空闲。
- 只有当 Worker 证明进程已消失，或证明它确实从未启动时，才会报告 Finish。心跳缺失、断开连接或 idle 采样都不是证明。
- 重试会创建新任务，绝不取消或替换源任务。参见[业务重试](../../architecture/task-model.md#business-retry)。

## 向运行中或空闲的 Task 发送消息

**目标：** 引导正在执行的工作，或在 Idle 边界之后开启下一个 Round。

处于 `running` 或 `idle` 的 `claude`、`codex`、`pi` 或 `acp` 执行会通过其领取 Worker 接受来自 CLI 的实时控制。`acp` 没有 Steer，因此运行中的 `append` 返回 `unsupported`；`pause`（`session/cancel`）和空闲 `append` 可用。`process` Executor 没有交互式控制。任务工作区在 **Activity** 中显示追加的消息，不提供直接控制 Harness 的操作。在 [Space Chat](operations.md#space-chat-空间聊天) 中显式提及活动任务也可通过 `append` 向它发送消息。

```bash
# 引导活动轮次（或在 idle 时开启下一个 Round）
myrlet --json append '<task-id>' --message 'Skip full e2e benchmarks; run unit tests only.'

# 中断当前原生轮次并保留执行与会话；稍后用 append 恢复
myrlet --json pause '<task-id>'

# 仅当当前或下一个 Round 与你已读取的 Round 一致时才应用
myrlet --json append '<task-id>' --message 'Address the review findings.' --after-round 2 --wait
```

`append` 打印 `outcome`，以及可选的 `roundNumber`、`startsRound` 和 `reason`，除非 outcome 为 `accepted`，否则以 `1` 退出：

- Round 打开期间，Append 在 Pi、Claude Code 和 Codex 上使用 Harness 原生 Steer，并留在同一个 Round；ACP Executor 在 turn 活动时返回 `unsupported`。Round 是交付检查点：只有 Harness 原生前台 turn 完成且没有显式跟踪的活动子 Agent（例如 Claude Code Agent/Subagent 或 Codex 受管子线程）时才结算。普通后台 shell 命令、服务器、测试、tail/watch 监控与通用通知不会让同一个 Round 保持打开；已结算的 Round 与其 Result 不可变，之后真实前台 turn 属于新 Round。受理表示 Harness 已接受 Steer（受理），不表示活动轮次已经消费；必须区分受理与消费，不能把已结束的轮次当成成功注入。没有模式选择，Worker 和 Hub 都不会缓存、重放或主动把运行中的 Steer 降级到之后的轮次；Claude Code 原生的 `priority: "next"` 队列是明确例外：如果活动轮次先结束，它会在同一 Session 和同一 Round 中启动下一个原生轮次。`accepted` 只保证原生受理，不保证消费或开启新 Round；不支持的 Harness 版本会明确返回 unsupported。真正从 Idle 开启新 Round 的消息报告 `startsRound: true` 和预期的 `roundNumber`；已打开 Round 报告 `startsRound: false`。只在请求与 Round 精确匹配时等待，绝不从之前的 idle 推断。
- 已接受的 idle 输入会让任务保持 `idle`，直到实际执行开始；打开下一个 Round 时才直接进入 `running`。被明确拒绝的 idle 输入会让任务保持 `idle` 且不创建 Round，并记录为 claim 的最后被拒请求 ID。
- `--after-round <n>` 是在串行化的 Worker 驱动内部执行的 compare-and-act 保护，而不仅是 CLI 检查。若运行中的当前 Round 或空闲时最后结算的 Round 不匹配，答复携带原因 `roundMismatch`，不会应用任何内容。
- `--wait` 等待回执指定的 Round 结算。新 Round 还须匹配本次 `requestId`。执行中追加消息时，当前 Round 保留原来的启动请求。旧的空闲状态不能满足这两种等待。
- `rejected` 表示输入未被接受或保留用于执行，但不能证明没有任何内容到达 Harness：原生 Steer 可能在 Worker 拒绝前已经发出（例如 `noActiveTurn`）。`unsupported` 和 `unavailable` 保证没有向原生 Harness 发送任何内容（例如不支持的 Harness 版本或 Worker 离线）；原生 Steer 被拒会报告为 `rejected`（`nativeRejected`）。没有投递模式字段，也没有模式选择。
- `uncertain` 表示在超时或断开前无法确认投递或消费，Myrlet 绝不会自动重试。用相同的 `--request-id` 重复命令，以便 Worker 返回任何已记录的答案，而不会把消息应用两次。CLI 只会对已证实的未投递结果（`controlBusy`、`workerOffline`、HTTP 503）在较短的有界窗口内以相同的 request ID 和请求体重试。

- **暂停** — `pause <task-id>` 发送 `interrupt`，停止当前原生轮次，以 `interrupted` 结算 Round，并保留 claim、Slot 和 Session。任务回到 `idle`，没有持久化的 paused 状态。对已空闲的任务重复暂停也会成功。
- **确认中断** — Worker 只有在取得原生中断证据并持久化结算后才返回 `accepted`。Claude Code 还需成功的中断回执，确认已撤回排队输入。缺少所需能力的旧版本返回 `unsupported`。
- **继续** — 用 `append` 恢复工作、补充约束、缩减范围或再做一轮审查和修复。若 auto 任务因中断而空闲，被拒绝或已处理的 append 会让任务保持实时 `idle`，直到显式 Append、Close、Cancel 或触发终止条件。
- **取消并重新开始** — 如果长时间运行的任务走错了方向，立即用 `cancel` 取消，用 `show` 和 `activity` 检查已记录的 Round、结果和 Activity，再用 `--source-task-id` 提交后继任务。新的 Harness 任务总是启动全新 Session，`append` 无法恢复其他任务的 Session。

暂停和 Close 各有独立的控制契约。Round 结算门禁不会要求这两项操作等待所有进程退出。词汇与规则由 [Worker 协议 — 实时 Harness 控制](../../architecture/worker-protocol.md#live-harness-control)和 [Harness 集成 — 交互式执行](../../architecture/harness-integration.md#interactive-execution)定义。

### 手动结束与优雅关闭

```bash
# 在 idle 的 manual 任务的同一原生 Session 中执行后续指令
myrlet --json append '<task-id>' --message '处理 review 意见。'

# 优雅处理已接受的工作后关闭实时执行
myrlet --json close '<task-id>'
```

- **手动结束** — 创建时设置 `execution.completionPolicy: "manual"` 的任务（支持 `claude`、`codex`、`pi` 和 `acp`；省略时为 `auto`）在每个 Round 结算后保留原 Harness 和 Slot。
- **继续** — 再次 `append` 会在同一个原生 Session 中作为下一个 Round 运行，之后又回到 `idle`。
- **关闭** — 有权限的 `myrlet close '<task-id>'` 会把任务移到 `closing`：当前 Round、已接受的 Steer 与排队的后续消息执行完毕，新的 append 被拒绝，打开的 Round 以 `closed` 原因结算，Worker 走正常的清理和 Finish 流程。关闭锁定时已接受但尚未开始的提示仍会在 `closing` 中运行并随后结算，而不会被丢弃。
- **自动结束** — 采用 `auto` 时，中断后任务进入 `idle` 并保留 Slot，直到下次正常结算时自动关闭。
- **取消与超时** — Cancel 仍然立即生效；整个执行的 Timeout 包含 idle 和关闭等待时间，不因 Append 重置。

不提供 Task 创建 UI。参见[结束策略契约](../../architecture/task-model.md#execution-completion-policy)。

## 读取 Round Progress、Round Result 与 Task Result

**目标：** 不靠猜测就能看到每个 Round 做了什么，以及任务交付了什么。

Harness 可以在其每任务目录中维护两个可选文件：

- `rounds/<number>/progress.json` —— 某个 Round 的 Progress 快照。步骤索引在 Round 内局部有效。新增工作向该 Round 的快照追加步骤；新的 Round 使用新的快照。旧 Round 的迟到写入不会破坏更新的 Round。
- `result.md` —— Task 级 Markdown 值。它是一份持续维护的值：跨 Round 追加或替换。它不是各 Round Result 的拼接。

Worker 会验证并同步两者。Hub 为每个 Round 保留最新 Progress，为 Task 保留最新 Task Result，并按 `(taskId, seq)` 为每个 Activity 保留一行。Progress 绝不改变任务状态，Progress 和 Activity 都不是成功/失败判定。完整模型由 [Harness 集成](../../architecture/harness-integration.md)和[任务模型](../../architecture/task-model.md)定义。

**Round Result** 是在 Round 边界捕获的最后一条完整助手消息或输出。结算不等待这份独立报告，它可能为 `null` 或稍后更新。发生变化后用 `myrlet show <task-id> --round <number>` 重读。Task Result 与它相互独立。

任务列表和 Snapshot 携带派生的 `rounds` 统计（`current`、`observed`、`settled`、结算后的 `settledReceivedAtMs`、`completedSteps`、`knownSteps`、`activeMs`、`usage`）以及 `claimReleasedAtMs`、`workerOnline` 和 `controlAvailable`。用 `myrlet rounds` 读取有序 Round 历史；`show --round` 携带该 Round 的 Progress 步骤和 Result 文本。不存在整个任务的预估或完成百分比，因为未知的未来工作不是权威信息。

## Task Result / Artifact / Link

**目标：** 理解任务的持久输出并取回它们。

任务拥有一份持续维护的 **Result** Markdown，以及运行期间注册的 **Artifact** 和 **Link**。不再有 Summary 交付物：每轮 Round Result 取代了它的作用。这些输出的变更绝不改变任务状态或 Round 的结果。模型由 [Deliverable](../../architecture/deliverables.md)定义。

托管 Harness 通过 Worker 套接字注册输出，Pull Worker 也可直接通过 HTTP 注册；文件只有在 `attach` 后才成为 Artifact，URL 只有在 `link` 后才成为 Link。完整报告工作流、结果状态和验证规则由 [Worker Harness 执行 — 注册 Artifact 与 Link](worker-harness-execution.md#注册-artifact-与-link)介绍。Artifact 随任务持久保存，与 Worker 本地日志的保留期无关。

通过 `show` 读取元数据；用 `myrlet download <task-id> <artifact-id> --output <path>` 下载已确认的 Artifact，它会在发布前校验确认的字节数和 SHA-256，且绝不覆盖现有文件。底层路由是 `GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}`，与其他私有任务内容享有相同的完整任务读取授权。Hub 绝不抓取、代理或缓存 Link。

## 下载原始 Harness stdout 归档

**目标：** 取得确切的 Harness stdout，用于审计或调试。

Worker 把确切的未压缩 Harness stdout 保存为独立的每任务归档，与解析后的 Activity 和本地日志无关。具有完整任务可见性的客户端（`readonly`、`owner`、`admin`、领取的 Worker 或对任务所在 Space 具有 `read` 的 Worker）可用 `myrlet download <task-id> --archive --output <path>` 或从 `GET /v1/tasks/{id}/archive` 下载它；缺失或未确认的归档为 `404`。CLI 会在发布前校验响应的字节数与 SHA-256，且绝不覆盖现有文件。Hub 默认保留已确认的归档；如果操作者配置了 `archiveRetentionDays`，存储的归档文件字节会在该期限后被清理，元数据仍保留以供审计，下载返回 `404`。当 Harness 发出未知或格式错误的记录时，解析结果可能与原始字节不同。原始输出可能包含机密，因此它遵循任务的读取范围，绝不出现于摘要、Snapshot 或相关任务读取中。边界和上传机制由 [Harness 集成 — 原始任务归档](../../architecture/harness-integration.md#raw-task-archive)定义。

## 等待某个 Round 或可操作的 Idle

**目标：** 阻塞等待你真正需要的交接边界。

```bash
# 等待任一命名任务进入终态
myrlet --json watch '<task-id>' --timeout 600

# 等待该任务出现当前可操作的 idle 执行
myrlet --json watch '<task-id>' --until idle --timeout 600

# 等待第 2 个 Round 持久结算
myrlet --json watch '<task-id>' --round 2 --timeout 600

# 整个任务集合：任一可见任务变为可操作的 idle
myrlet --json watch --until idle --timeout 600

# 等待指定子任务中的任意一个结算新的 Round，请列出这些任务的 ID。
myrlet --json watch '<child-id-1>' '<child-id-2>' --until settled --timeout 600

# 整个任务集合：任一可见任务在等待开始后结算新的 Round
myrlet --json watch --until settled --timeout 600

# 整个任务集合：任一可见任务的该精确 Round 已结算
myrlet --json watch --round 2 --timeout 600

# 收件箱等待：cursor 或基线之后出现新的可见 Inbox 消息
myrlet --json watch --until inbox --after '<inboxCursor>' --timeout 600

# 组合等待：新的任务集合 Round 结算或新的 Inbox 消息
myrlet --json watch --until any --after '<inboxCursor>' --timeout 600

# 关注等待：只关心高信噪比 Owner 信号（Space Chat @owner/@admin、
# Inbox 关注消息、新进入 failed 的任务、Worker 掉线/待审批）
myrlet --json watch --until attention --space '<space-id>' --timeout 600

# 从之前观察到的 eventSeq 续传全局流或等待
myrlet --json watch --after-event '<eventSeq>' --until attention --space '<space-id>' --timeout 600
```

- 默认定向等待只关心终态：`finished`、`failed` 或 `cancelled`。它不会因 Progress、Activity 或终态以外的状态变化而唤醒。
- `--until idle` 等待当前连接证明存在可用的实时控制通道，并把该任务列入其交互式执行。它只使用 `liveTaskIds` 新鲜度数据，绝不使用存储或由心跳推断的执行状态。旧的 idle 采样或陈旧连接绝不满足它。该规则由 [Worker 协议](../../architecture/worker-protocol.md)定义。
- `--round <n>` 只在该 Round 持久结算后唤醒。它是在读取 Round Result 并决定 Review/Fix 输入之前正确的边界。
- 省略任务 ID 并结合 `--until idle`、`--until settled` 或 `--round <n>` 时，每轮都会重新读取可见的非归档任务集合，因此等待开始后创建或变化的任务也会纳入。`--until settled` 以第一次成功读取的集合结算基线为准，只在更新的 Round 结算后唤醒；`--round <n>` 在任一可见任务的 Round `n` 持久结算后唤醒。打印决策前会重新权威读取候选任务，SSE 丢失不会隐藏唤醒。集合等待的决策带有 `remaining: []`。
- `--until inbox` 从最新页沿 `nextCursor` 向前翻页，直到 `--after` 基线（省略时以首次成功读取为准）。匹配后返回 `messages` 和下次等待使用的 `inboxCursor`。若扫描因截止时间中断，保留原游标，按消息 ID 去重。`--until any` 也会在集群中有新 Round 结算时唤醒，可返回 `terminal`、`messages` 或两者。全局读者接收 `inbox.changed`；普通 Worker 不能读取 Inbox。等待通过 HTTP 核实状态，不会启动 Agent。
- `--until attention` 是高信噪比 Owner 等待：显式 `@owner`/`@admin` Space Chat 提及（`--space <id>` 将 Space Chat 限定到一个 Space；省略则轮询所有可见 Space）、新的未读或待回答 decision Inbox 消息、新进入 `failed` 的任务、已批准 Worker 掉线以及新的 pending Worker。常规任务流转和同行闲聊不会唤醒它。返回 outcome `attention`，带有 `terminal`（`failed` 条目）、`messages` 与 `inboxCursor`、`chatMentions` 和 `workers`；第一次成功读取时已存在的 `failed` 任务与 pending Worker 作为基线，不触发唤醒。
- 每次等待在重连后都会重读权威状态；SSE 事件只是失效提示。每条事件带有单调递增的 `eventSeq` 与 Hub 进程级 `epochId`。全局流以及 `--until attention`、`--until settled`、`--until any` 接受 `--after-event <seq>`，用于重放该游标之后的保留事件（`--json` 输出包含 `eventSeq` 与 `epochId`，续传等待的决策也包含它们）。若游标已被淘汰或 Hub 重启，Hub 返回 `resyncRequired`；全局流会打印新的 Snapshot，等待决策会设置 `resyncRequired: true`，此时必须通过完整读取进行对账。命名目标缺失或无权读取会直接失败。`--timeout` 统一限制定向、集合或 Inbox 等待；超时以 `8` 退出并输出决策对象，不是错误。确切输出与退出规则见 [CLI 参考 — Watch](../../../skills/myrlet/references/cli.md#watch)。

## Owner 驱动的 Review/Fix 示例

**目标：** 在无需为每一轮新建 Task 的情况下，用两个独立 Task 运行多轮 Review/Fix。

```bash
# 一个 Developer Task 和一个 Reviewer Task，各自拥有 claim 与 Slot。
myrlet --json submit --idempotency-key review-dev-1 \
  --title 'Implement the auth fix' --completion-policy manual \
  --prompt 'Implement the fix on branch fix/auth-refresh and run unit tests.'

myrlet --json submit --idempotency-key review-check-1 \
  --title 'Review the auth fix' --completion-policy manual \
  --prompt 'Review the current diff and report findings with file and line references.'

# 等待 Reviewer 的第一个结算 Round，然后读取其持久输出。
myrlet --json watch '<reviewer-id>' --round 1 --timeout 1800
myrlet --json show '<reviewer-id>' --round 1

# 把发现作为下一个 Round 交给 Developer，并防止状态漂移。
myrlet --json append '<developer-id>' \
  --message 'Address the review findings recorded in result.md.' \
  --after-round 1 --wait --request-id dev-round-2

# 读取 Developer 的新 Round，并等待下一轮评审。
myrlet --json watch '<developer-id>' --round 2 --timeout 1800
myrlet --json append '<reviewer-id>' \
  --message 'Re-review the updated diff.' --after-round 1 --wait --request-id rev-round-2

# 重复两次等待/读取，直到发现全部解决，然后关闭两个任务。
myrlet --json close '<developer-id>'
myrlet --json close '<reviewer-id>'
myrlet --json watch '<developer-id>' '<reviewer-id>' --timeout 300
```

GitHub 仍是 pull request 与 review 证据的权威；把链接作为普通的 Task 或 Round 上下文传递。Hub 不决定下一步，不为每个 Round 新建任务，也不在两个 Task 之间添加依赖边。每个 Task 在 Close 前保留自己的 claim、Slot 和原生 Session。两个任务都达到 `finished` 后，在复用容量前核对 `claimReleasedAtMs`。

## 诚实解读状态

**目标：** 正确理解生命周期，不把它当作成功或失败。

用 `myrlet show <task-id>` 查看当前状态。各值及其合法转换由[任务模型 — 生命周期](../../architecture/task-model.md#lifecycle)定义；本指南不再重述。实践中：

| 状态 | 含义 |
| --- | --- |
| `draft` | 已捕获但未授权运行。 |
| `held` / `queued` | 尚未被领取；等待依赖或符合条件的 Worker。 |
| `starting` | 已被领取，但尚未打开 Round。 |
| `running` | Round 已打开，实际执行正在进行。 |
| `idle` | 实时执行已结算且没有打开的 Round；claim 与 Slot 仍然保留。 |
| `closing` | 已接受关闭；已接受的工作正在排空，不再接受新输入。 |
| `finished` | 在确认 Finish 后处理结束。**不是**成功或失败判定。 |
| `failed` | 通过有序生命周期路径记录的已观测异常终止（`terminated`）；立即成为终态，不证明远程进程或副作用已停止。 |
| `cancelled` | 立即成为终态；不证明远程进程已停止，也不证明 Slot 已释放。 |

`starting`、`running`、`idle` 和 `closing` 是已领取状态，不能与连接性混为一谈。
