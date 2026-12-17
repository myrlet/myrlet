# Owner Agent 指南

读完本指南，Owner Agent 将能够完成认证、提交任务、跟踪其各个 Round、在飞行中追加指导或开启新的 idle 输入、取消、读取 Round 与 Task 结果，并决定跟进还是重试。Owner Agent 在自己的 session 中保存用户的对话、规划和决策（例如装备了 [Myrlet Agent Skill](../../../skills/myrlet/SKILL.md) 的本地 Claude Code、Codex 或 Pi session），通过 `myrlet` 把限定范围的工作委派给远程 Worker，并评估结果。内置 Web UI 仍是只读的任务监控器和 Admin 控制台。Owner Agent 绝不为 claim 选择 Worker，也绝不等待 Hub 宣布成功或失败。

本指南介绍负责提交、观察、引导和协调任务的 Owner Agent。它不是执行已领取任务的 Worker Harness；执行侧工作流见 [Worker Harness 执行（英文）](../worker-harness-execution.md)。

使用 owner 层级的 Worker 凭据或 Admin token。如果你仍需要配对的 Worker，请从[快速开始](getting-started.md)开始。完整命令见 [CLI 参考](../../../skills/myrlet/references/cli.md)；授权语义由[授权](../../architecture/authorization.md#principals-and-permission-tiers)定义；线上契约由 [Hub API](../../architecture/hub-api.md)定义。

**Task 是工作单位；Round 是交互单位；Idle 分隔 Round。** 针对同一项持续协作保留一个 Task，让各 Round 承载 review/fix 或讨论轮次。不要为每一轮新建 Task，也不要给两个 Task 添加循环依赖边。

## 身份认证

```bash
export MYRLET_HUB_URL='https://hub.example.com'
export MYRLET_HOME='/var/lib/myrlet-agent'   # 提供 owner 层级的 Worker 凭据
# 或者，为进行 Admin 级协调和 Worker 管理，由已认证的 Admin 签发一条每设备凭据，
# 并在操作者机器上通过标准输入交给 `myrlet login` 保存。
```

Worker 或 Owner Agent 使用位于 `$MYRLET_HOME/worker/credentials.json` 的 Worker 凭据，并继承 Hub 分配的 `worker` 或 `owner` 层级；没有单独的 Agent 凭据。必须提交和协调任务的 Agent 需要 `owner` 层级或 Admin token。绝不要把 token 放进命令参数、已提交文件、任务 Prompt 或日志中。

## 向操作员报告

发送消息使用 Worker 凭据。如果 CLI 选中了 Admin 凭据，请使用目标 Worker 的数据目录，并检查是否设置了 Admin 覆盖凭据。普通 Worker 必须关联自己领取的任务，Owner 可以省略 `--task-id`。关联不会增加任务访问权限。

```bash
myrlet --json create message --task-id '<任务 ID>' --message '评审因权限不足暂停。' --idempotency-key '<唯一键>'
# Inbox 消息创建后不可变；如需补充信息请创建新消息。
```

保存返回的消息 ID。Inbox 消息创建后不可变，不能替换或追加 Markdown。若回执丢失，使用同一个键重试原请求。重放会返回最初的回执，需用 `show` 查看当前状态。

操作员可用 Admin 凭据查看共享收件箱，Hub 重启后消息仍在。

```bash
myrlet --json list messages --limit 20
myrlet --json show 'message:<消息 ID>'
myrlet update 'message:<消息 ID>' --read
myrlet update 'message:<消息 ID>' --unread
```

查看消息不会自动标为已读。Inbox 内容不可变；Admin 可设置或清除共享已读标记。已读不代表批准。可在后台 Owner 的提示词中加入“将已核实的结果和需要我决定的事项发到收件箱。继续观察其他任务，受阻的工作等待我明确答复。”

## 标准循环

### 1. 观察

读取全局 `GET /v1/snapshot`（或 `myrlet --json list tasks` 和 `myrlet --json list workers`），以检查任务、任务树、阻塞项、Worker、capability、活动 claim、Round 统计、连接性和可领取的任务 ID。Snapshot 是有界观测，不是预留或并发授权。

### 2. 提交

提交一个任务或一个原子 bundle。提交**即授权执行**；没有单独的 dispatch 步骤：

```bash
myrlet --json submit \
  --idempotency-key release-notes-review-1 \
  --title 'Review the release notes' \
  --prompt 'Check the release notes against the changes in this checkout.' \
  --preferred-executor-kind codex

myrlet --json show '<task-id>'
```

对于任务树，传入 `--parent-task-id` 和同级 `--depends-on`（Finish 满足）或 `--depends-on-idle`（持久 idle Round 或 Finish 满足）引用，或导入最多 100 个任务且带本地 `clientRef` 引用的 bundle。就绪、`held`/`queued` 和 `blockedBy` 由 [任务模型 — 提交与就绪](../../architecture/task-model.md#submission-and-readiness)定义。

### 3. 诊断被阻塞的工作

`held` 任务会在 `blockedBy` 中列出阻塞依赖 ID、状态和条件。要解除阻塞，完成前置任务、让 manual 前置任务结算持久的 `idle` Round 以满足 `idle` 条件，或编辑任务的 `dependencies` 指向同 Space 的其他同级任务。取消前置条件**不会**级联；依赖者保持 `held`，直到被编辑或取消，除非持久的 `idle` Round 已经满足该条件。`myrlet eligibility <task-id>` 报告可领取性和诊断信息，且不改变状态。

### 4. 监视

用 `myrlet --json watch` 订阅更新。它在每次连接建立时打印一份新的 Snapshot，然后输出变更提示。每次连接后都要重新读取关注的任务。SSE 通知可能丢失，请通过 HTTP 查询确认最新状态。

对已知的一批任务，用 `myrlet --json watch '<task-a>' '<task-b>' --timeout 600` 等待。任一命名任务进入 `finished` 或 `cancelled`（协调任务为派生的 `finished`）时，它打印一个决策对象并以 `0` 退出，未确认的 ID 留在 `remaining`。到达截止时间则以 `8` 退出并输出 `outcome: "timeout"`。具体模式见 [CLI 参考 — Watch](../../../skills/myrlet/references/cli.md#watch)。

对于交互边界，等待你真正需要的事实，而不是轮询短暂状态。省略任务 ID 可以监视可见的整个任务集合，因此等待开始后才知道 ID 的任务或 Round 也能唤醒：

```bash
# 当前可操作的 idle：当前连接已证明可用的实时控制通道。
myrlet --json watch '<task-id>' --until idle --timeout 600

# 某个 Round 已持久结算，可以读取其 Round Result。
myrlet --json watch '<task-id>' --round 2 --timeout 600

# 整个任务集合：任一可见任务变为可操作的 idle。
myrlet --json watch --until idle --timeout 600

# 整个任务集合：任一可见任务在等待开始后结算了新的 Round。
myrlet --json watch --until settled --timeout 600

# 整个任务集合：任一可见任务的该精确 Round 已持久结算。
myrlet --json watch --round 2 --timeout 600
```

`--until idle` 只使用当前连接的新鲜度数据（`liveTaskIds`），绝不使用存储的执行状态或之前的 idle 采样。`--round <n>` 只在该精确 Round 结算后唤醒；`--until settled` 在第一次成功读取时建立可见任务集合已结算 Round 的基线，只在更新的 Round 结算后唤醒。每次等待都会打印一个决策对象后退出，在返回前重新权威读取候选任务，并且不依赖 SSE 送达。集合等待没有固定目标列表，因此其 `remaining` 为 `[]`；查看 `terminal`，再读取完整任务状态和 Round 输出。

### 5. 让 Worker 领取

`queued` 任务可领取。Hub 唤醒符合条件的 Worker，恰好一个 claim 获胜；你绝不匹配 claim 选择 Worker。Slot 选择和 `requiredCapabilities` 是硬约束；`preferredWorkerId`、`preferredRole` 和 `preferredExecutorKind` 是软偏好，绝不阻塞 claim。参见[唤醒与领取](../../architecture/worker-protocol.md#wakeup-and-claim)。

提交的 claim 会把任务移到 `starting`；实际执行打开一个 Round 并进入 `running`。claim 和 Slot 会在多个 Round 之间保留，直到确认 Finish。

### 6. 飞行中调整，或开启下一个 Round

当任务在 Harness Executor 上处于 `running` 或 `idle` 时：

- **小幅纠偏**：用 `myrlet --json append '<task-id>' --message '...'` 发送一条飞行中消息（原生 FollowUp；没有转向模式）。用相同的 `--request-id` 重复 `uncertain` 请求。使用 `myrlet pause '<task-id>'` 进行会话保留的中断；任务保持实时 idle，之后可再次 `append` 恢复。
- **空闲后的下一次交互**：再次 `append`；已接受的 idle 输入会把任务移到 `starting`，实际工作在同一原生 Session 中打开下一个 Round。
- **防止状态漂移**：加上 `--after-round <n>`，仅当运行中的当前 Round 或空闲时最后结算的 Round 与你已评审的 Round 一致时才应用消息。不匹配时返回 `roundMismatch` 且不应用任何内容。`--wait` 随后把确切的请求 ID 与实际开启的 Round 关联；更早的 idle 绝不满足它。
- **没有实时执行**：`taskNotLive` 或 `controlAvailable: false` 表示当前连接无法证明可用的控制通道。不要推断隐藏的重放或重新打开的 stdin。
- **方向错误或暂停以重新思考**：不要留下远程 Slot 运行，也不要试图挂起它们——运行 `myrlet --json cancel '<task-id>'`，检查已捕获的 Round Result、Task Result 和 `activity` 输出以保留有用的发现，在本地对齐修订后的方案，并提交一个用 `--source-task-id '<task-id>'` 链接的干净任务。

### 7. 在 Hub 之外评估

`manual` 结束策略的任务在每个 Round 结算后进入 `idle`，保留原 Harness 和 Slot 以供继续 Append，验收后显式 Graceful Close。`auto` 结束策略则直接结算并关闭，不暴露 `idle`。参见[Task 结束策略](../../architecture/task-model.md#execution-completion-policy)。

读取各个 Round 及其产出：`myrlet --json rounds '<task-id>'`，再用 `myrlet --json show '<task-id>' --round '<number>'` 读取该 Round 的 Progress 步骤和 Round Result，以及 Task Result（`result.md`）、Artifact 元数据、Link 和 `myrlet --json activity '<task-id>' --round '<number>'`。Round Result 是该 Round 最后一条完整的原生输出，可能缺失；Task Result 是单独维护的 Task 级 Markdown。运行记录的可选 `endOutcome` 报告最终原生轮次如何结束（`completed`、`failed` 或 `interrupted`）；缺失表示未知，绝不是任务成功或质量判定。Activity 也不是判定。Hub 从不评判成功或失败。模型由 [Harness 集成](../../architecture/harness-integration.md)和 [Deliverable](../../architecture/deliverables.md)定义。

用 `rounds.current`、`rounds.observed`、`rounds.settled`、`rounds.completedSteps`、`rounds.knownSteps`、`rounds.activeMs` 和 `rounds.usage` 诚实概括进度。`usage: null` 表示未知，绝不表示零；未知的未来工作意味着不存在整个任务的完成百分比。

### 8. 跟进或重试

- 用 `myrlet --json submit --file group.json` 提交 `{"kind":"coordination","title":"验证"}`。协调任务的状态由子任务决定，执行任务由领取它的 Worker 报告结束。
- 只有当 Worker 是该任务或某个祖先的有效 owner 时，它才能管理该任务。用 `myrlet take <task-id>` 取得所有权；参见 [任务所有权](../../architecture/authorization.md#task-ownership)。
- 只要仍是同一项持续工作，就在一个 Task 内跨 Round 推进。只有确实需要独立的、具有全新原生执行的工作时，才用新的 `submit --source-task-id <task-id>`；要重新运行完全相同的定义，使用 `myrlet retry <task-id>`。复制或重试绝不取消或覆盖源任务。
- 任务 `finished` 后，在假设 Slot 可复用前核对 `claimReleasedAtMs`。仅 `cancelled` 会保留 claim，直到 Worker 确认 Finish。
- 绝不要假设断开的 Worker 已停止执行。

## 作为后台 Owner 运行

让现有 Harness 负责循环。明确目标、可管理的任务 ID、截止时间，以及哪些决定需要人来做。Hub 仍按交互式操作的权限检查每次请求。

例如，让一次评审及其修复任务在多个 Round 之间保持打开。替换下面提示词中的占位符后交给 Agent。

```text
在 <截止时间> 前跟进 <评审 ID> 和 <修复 ID>。你可以要求再跑一轮，达到
<验收条件> 后可以关闭两者。发现结论冲突或权限不足时，向我报告并暂停受影响的工作。

启动或重连后，运行 myrlet --json list workers，用 myrlet --json show 分别读取两个任务。
行动前检查 Task Result、最新已结算的 Round 和活动记录。在自己的会话中记下请求 ID
和实际回执，便于恢复。

用 myrlet --json watch <修复 ID> --round <n> --timeout 600 等待修复任务。
超时后重读两个任务。Round 结算后读取 show <修复 ID> --round <n> 和 Task Result。
若已取消则报告。

需要再跑一轮修复时，先读取刚刚评审的 Round，再用 myrlet --json append <修复 ID>
--message '<已获授权的核查结论>' --after-round <n> --wait --request-id <唯一 ID>
发送一次。若回复 RoundMismatch 或 TaskNotLive，说明没有应用任何内容，先调查再重试。
之前的 idle 采样绝不能当成本次新 Round。达到验收条件后，分别运行
myrlet --json close <修复 ID> 和 myrlet --json close <评审 ID>，继续等待终态。
两个任务都结束或到达截止时间时，向我报告证据和仍未确认的事项。
```

空闲任务仍占用 Slot，且只有在当前连接证明可用时才可控制。Round 结算会产生正常的 SSE 失效提示；陈旧的 idle 采样不会。若需独立的后续工作，从当前清单选择偏好的 Worker，用 `submit --source-task-id <id>` 提交，使用稳定的幂等键，只传递有权分享的上下文，再将新 ID 加入下一次等待。

## 冲突与失败处理

- **编辑时出现 `409 Conflict` / `409 InvalidTransition`**：任务在你编辑期间被领取。claim 保留其提交时的上下文。再次决定前重新读取任务；参见[对未领取任务的编辑](../../architecture/task-model.md#edits-to-an-unclaimed-task)。
- **丢失 owner**：如果 owner Worker 被吊销或降级，其写入会被拒绝。取得所有权或让 Admin 处理。
- **丢失响应**：用**相同的 `Idempotency-Key`** 重复完全相同的请求。绝不要因为响应超时就编造新键。
- **`append` 返回 `roundMismatch`**：任务已越过你用 `--after-round` 保护的 Round。重读 `rounds` 和 `show --round` 后再决定。没有应用任何内容。
- **`append` 或 `close` 返回 `taskNotLive`**：当前连接无法证明实时控制通道。不要把这一点当作进程已停止的证据；检查连接性、最后结算的 Round 和 Activity，然后等待或提交独立的后续任务。
- **Worker 离线或缺少 Progress**：缺少 Progress 不是失败或终止。检查任务的 `updatedAtMs` 和 `activityCount`（`myrlet --json show <task-id>`），或读取 Activity 时间线（`myrlet --json activity <task-id>`），然后决定是等待、取消，还是创建一个单独的重试任务。
- **取消**：`cancelled` 对任务立即成为终态，不证明远程进程或副作用已停止。它之后也绝不会变成 `finished`，claim 会保留到 Worker 确认 Finish。

## 最小操作规则

- 一个任务在 `prompt` 中承载一个目标；可复用的指令属于作用域 Prompt，并在 claim 时被捕获，而不是复制到每个任务中。要求执行 Harness（在 Hub 或 Space Prompt 中）把确切的文件坐标、分支/提交引用和结论写入 `result.md`，并用 `myrlet attach` 注册补丁或文件，以便后续工作在全新 Session 中快速开始。参见[作用域 Prompt 与 Context](../../architecture/context.md)。
- 同一份工作跨 Round 保留同一个 Task 和 claim；不要为每一轮 review/fix 新建 Task，也不要给协作中的两个 Task 添加循环依赖边。用 `spaceId` 对相关任务分组；Space 是逻辑分组，不是文件系统或执行沙箱。参见 [Space](../../architecture/spaces.md)。
- 把 Progress 和 Activity 当作观测。消费者绝不根据步骤预估或先前耗时预测剩余时间，也绝不从未知的未来工作推断整个任务的完成百分比。
- 把依赖变更、取消、重试和 Round 边界的决策留在 Agent 中，而不是 Hub 中。
