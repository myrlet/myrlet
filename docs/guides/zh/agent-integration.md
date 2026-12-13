# Owner Agent 指南

读完本指南，Owner Agent 将能够完成认证、提交任务、观察执行、在飞行中追加指导或取消、读取 Deliverable，并决定跟进还是重试。Owner Agent 在自己的 session 中保存用户的对话、规划和决策（例如装备了 [Myrlet Agent Skill](../../../skills/myrlet/SKILL.md) 的本地 Claude Code、Codex 或 Pi session），通过 `myrlet` 把限定范围的工作委派给远程 Worker，并评估结果。内置 Web UI 仍是只读的任务监控器和 Admin 控制台。Owner Agent 绝不为 claim 选择 Worker，也绝不等待 Hub 宣布成功或失败。

本指南介绍负责提交、观察、引导和协调任务的 Owner Agent。它不是执行已领取任务的 Worker Harness；执行侧工作流见 [Worker Harness 执行（英文）](../worker-harness-execution.md)。

使用 owner 层级的 Worker 凭据或 Admin token。如果你仍需要配对的 Worker，请从[快速开始](getting-started.md)开始。完整命令见 [CLI 参考](../../../skills/myrlet/references/cli.md)；授权语义由[授权](../../architecture/authorization.md#principals-and-permission-tiers)定义；线上契约由 [Hub API](../../architecture/hub-api.md)定义。

## 身份认证

```bash
export MYRLET_HUB_URL='https://hub.example.com'
export MYRLET_HOME='/var/lib/myrlet-agent'   # 提供 owner 层级的 Worker 凭据
# 或者，为进行 Admin 级协调和 Worker 管理，在操作者机器上运行一次 `myrlet login`；
# 它会保存一份可吊销的每设备凭据。
```

Worker 或 Owner Agent 使用位于 `$MYRLET_HOME/worker/credentials.json` 的 Worker 凭据，并继承 Hub 分配的 `worker` 或 `owner` 层级；没有单独的 Agent 凭据。必须提交和协调任务的 Agent 需要 `owner` 层级或 Admin token。绝不要把 token 放进命令参数、已提交文件、任务 Prompt 或日志中。

## 向操作员报告

发送消息使用 Worker 凭据。如果 CLI 选中了 Admin 凭据，请使用目标 Worker 的数据目录，并检查是否设置了 Admin 覆盖凭据。普通 Worker 必须关联自己领取的任务，Owner 可以省略 `--task-id`。关联不会增加任务访问权限。

```bash
myrlet --json create message --task-id '<任务 ID>' --message '评审因权限不足暂停。' --idempotency-key '<唯一键>'
myrlet --json append 'message:<消息 ID>' --message '权限已恢复。' --idempotency-key '<另一个唯一键>'
myrlet --json update 'message:<消息 ID>' --message '评审已恢复，无需处理。'
```

保存返回的消息 ID。追加操作原样拼接文本，空格或换行需自行提供。若回执丢失，使用同一个键重试原请求。重放会返回最初的回执，需用 `show` 查看当前状态。

操作员可用 Admin 凭据查看共享收件箱，Hub 重启后消息仍在。

```bash
myrlet --json list messages --limit 20
myrlet --json show 'message:<消息 ID>'
myrlet update 'message:<消息 ID>' --read
myrlet update 'message:<消息 ID>' --unread
```

查看消息不会自动标为已读。编辑或追加后，消息会重新变为未读。已读不代表批准。可在后台 Owner 的提示词中加入“将已核实的结果和需要我决定的事项发到收件箱。继续观察其他任务，受阻的工作等待我明确答复。”

## 标准循环

### 1. 观察

读取全局 `GET /v1/snapshot`（或 `myrlet --json list tasks` 和 `myrlet --json list workers`），以检查任务、任务树、阻塞项、Worker、capability、活动 claim 和可领取的任务 ID。Snapshot 是有界观测，不是预留或并发授权。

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

对于任务树，传入 `--parent-task-id` 和同级 `--depends-on` 引用，或导入最多 100 个任务且带本地 `clientRef` 引用的 bundle。就绪、`held`/`queued` 和 `blockedBy` 由 [任务模型 — 提交与就绪](../../architecture/task-model.md#submission-and-readiness)定义。

### 3. 诊断被阻塞的工作

`held` 任务会在 `blockedBy` 中列出阻塞依赖 ID 和状态。要解除阻塞，等待前置条件达到 `finished`，或编辑任务的 `dependencies` 指向其他同级任务。取消前置条件**不会**级联；依赖者保持 `held`，直到被编辑或取消。`myrlet eligibility <task-id>` 报告可领取性和诊断信息，且不改变状态。

### 4. 监视

用 `myrlet --json watch` 订阅更新。它在每次连接建立时打印一份新的 Snapshot，然后输出变更提示。每次连接后都要重新读取关注的任务。SSE 通知可能丢失，请通过 HTTP 查询确认最新状态。

对已知的一批任务，用 `myrlet --json watch '<task-a>' '<task-b>' --timeout 600` 等待。任一命名任务进入 `finished` 或 `cancelled`（协调任务为派生的 `finished`）时，它打印一个决策对象并以 `0` 退出，未确认的 ID 留在 `remaining`。到达截止时间则以 `8` 退出并输出 `outcome: "timeout"`。重新读取已终止的任务，仅在 `remaining` 非空时用其中的 ID 再次等待。具体模式见 [CLI 参考 — Watch](../../../skills/myrlet/references/cli.md#watch)。

### 5. 让 Worker 领取

`queued` 任务可领取。Hub 唤醒符合条件的 Worker，恰好一个 claim 获胜；你绝不匹配 claim 选择 Worker。Slot 选择和 `requiredCapabilities` 是硬约束；`preferredWorkerId`、`preferredRole` 和 `preferredExecutorKind` 是软偏好，绝不阻塞 claim。参见[唤醒与领取](../../architecture/worker-protocol.md#wakeup-and-claim)。

### 6. 飞行中转向或取消并调整方向

当任务在 Harness Executor 上处于 `dispatched` 时：

- **小幅纠偏**：用 `myrlet --json append '<task-id>' --message '...'` 发送一条飞行中消息（默认排队为后续消息，或在支持活动轮次转向时使用 `--steer`）。用相同的 `--request-id` 重复 `uncertain` 请求。
- **方向错误或暂停以重新思考**：不要留下远程 Slot 运行，也不要试图挂起它们——运行 `myrlet --json cancel '<task-id>'`，检查已捕获的 `show` 和 `activity` 输出以保留有用的发现，在本地对齐修订后的方案，并提交一个用 `--source-task-id '<task-id>'` 链接的干净任务。

### 7. 在 Hub 之外评估

`manual` 结束策略的任务会在当前轮次结束后保留原 Harness 和 Slot，通过 Append 继续工作，验收后显式 Graceful Close。参见[Task 结束策略](../../architecture/task-model.md#execution-completion-policy)。

读取最新的 Harness 编写的 Progress、任务的唯一 Deliverable（任务详情中的 `deliverable`：Summary、Result Markdown、Artifact 元数据和 Link）、Activity 时间线与运行记录（`myrlet --json activity <task-id>`），以及 `finished` 状态。Summary 绝不替代 Result，Activity 也不是判定。Hub 从不评判成功或失败。模型由 [Harness 集成](../../architecture/harness-integration.md)和 [Deliverable](../../architecture/deliverables.md)定义。

### 8. 跟进或重试

- 用 `myrlet --json submit --file group.json` 提交 `{"kind":"coordination","title":"验证"}`。协调任务的状态由子任务决定，执行任务由领取它的 Worker 报告结束。
- 只有当 Worker 是该任务或某个祖先的有效 owner 时，它才能管理该任务。用 `myrlet take <task-id>` 取得所有权；参见 [任务所有权](../../architecture/authorization.md#task-ownership)。
- 每个任务都在自己的每任务目录中启动全新的原生 Session。对于多步延续，在新的 `submit --source-task-id <task-id>` 中显式传入具体发现、文件/分支坐标和 Deliverable 引用；要重新运行完全相同的定义，使用 `myrlet retry <task-id>`。复制或重试绝不取消或覆盖源任务。
- 绝不要假设断开的 Worker 已停止执行。

## 作为后台 Owner 运行

让现有 Harness 负责循环。明确目标、可管理的任务 ID、截止时间，以及哪些决定需要人来做。Hub 仍按交互式操作的权限检查每次请求。

例如，保留一次评审的现场，让另一个 Worker 核查结论。替换下面提示词中的占位符后交给 Agent。

```text
在 <截止时间> 前跟进 <评审 ID> 和 <核查 ID>。你可以要求修改，达到 <验收条件> 后
可以关闭评审。发现结论冲突或权限不足时，向我报告并暂停受影响的工作。

启动或重连后，运行 myrlet --json list workers，用 myrlet --json show 分别读取两个任务。
行动前检查交付物和活动记录。在自己的会话中记下请求 ID 和实际回执，便于恢复。

用 myrlet --json watch <核查 ID> --timeout 60 等待核查。超时后重读两个任务。
核查结束后检查实际结果，若已取消则报告。手动结束的评审处于 dispatched 时，
每 10 秒用 show 检查一次顶层 executionState 是否为 idle。字段缺失表示状态未知。

需要修改时，用 myrlet --json append <评审 ID> --message '<已获授权的核查结论>'
--request-id <唯一 ID> 发送一次。看到新一轮执行的证据再继续，旧的 idle 采样可能仍在。
若投递结果不确定，先调查，确需重试时复用同一 ID。达到验收条件后运行
myrlet --json close <评审 ID>，继续等待终态。两个任务都结束或到达截止时间时，
向我报告证据和仍未确认的事项。
```

空闲执行仍占用 Slot，任务保持 `dispatched`。心跳采样不会触发 SSE 提示，定向等待只在终态或超时时给出决策。若需独立的后续工作，从当前清单选择偏好的 Worker，用 `submit --source-task-id <id>` 提交，使用稳定的幂等键，只传递有权分享的上下文，再将新 ID 加入下一次等待。

## 冲突与失败处理

- **编辑时出现 `409 Conflict` / `409 InvalidTransition`**：任务在你编辑期间被领取。claim 保留其提交时的上下文。再次决定前重新读取任务；参见[对未领取任务的编辑](../../architecture/task-model.md#edits-to-an-unclaimed-task)。
- **丢失 owner**：如果 owner Worker 被吊销或降级，其写入会被拒绝。取得所有权或让 Admin 处理。
- **丢失响应**：用**相同的 `Idempotency-Key`** 重复完全相同的请求。绝不要因为响应超时就编造新键。
- **Worker 离线或缺少 Progress**：缺少 Progress 不是失败或终止。检查任务的 `updatedAtMs` 和 `activityCount`（`myrlet --json show <task-id>`），或读取 Activity 时间线（`myrlet --json activity <task-id>`），然后决定是等待、取消，还是创建一个单独的重试任务。
- **取消**：`cancelled` 是终态，不证明远程进程或副作用已停止。它之后也绝不会变成 `finished`。

## 最小操作规则

- 一个任务在 `prompt` 中承载一个目标；可复用的指令属于作用域 Prompt，并在 claim 时被捕获，而不是复制到每个任务中。要求执行 Harness（在 Hub 或 Space Prompt 中）把确切的文件坐标、分支/提交引用和结论写入 `result.md`，并用 `myrlet attach` 注册补丁或文件，以便后续任务在全新 Session 中快速开始。参见[作用域 Prompt 与 Context](../../architecture/context.md)。
- 用 `spaceId` 对相关任务分组；Space 是逻辑分组，不是文件系统或执行沙箱。参见 [Space](../../architecture/spaces.md)。
- 把 Progress 当作观测。消费者绝不根据步骤预估或先前耗时预测剩余时间。
- 把依赖变更、取消和重试的决策留在 Agent 中，而不是 Hub 中。
