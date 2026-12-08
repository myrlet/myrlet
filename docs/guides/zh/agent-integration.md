# Owner Agent 指南

Owner Agent 把 Myrlet 当作持久、CLI 优先的交接层：它自己的 session 持有用户持续的对话、规划和决策（例如一个装备了 [Myrlet Agent Skill](../../../skills/myrlet/SKILL.md) 的本地 Claude Code、Codex 或 Pi session），通过 `myrlet` 把限定范围的工作委派给远程 Worker，观察执行，并决定结果意味着什么。内置 Web UI 保持为只读的 Task 监控器和 Admin 控制台。Owner Agent 绝不为 claim 选择 Worker，也绝不等待 Hub 宣布成功或失败。

本指南介绍负责提交、观察、引导和协调 Task 的 Owner Agent。它不是执行已领取 Task 的 Worker Harness；执行侧工作流见 [Worker Harness 执行（英文）](../worker-harness-execution.md)。

使用 owner 层级的 Worker 凭据或 Admin token。如果你仍需要配对的 Worker，请从[快速开始](getting-started.md)开始。确切命令见 [CLI 参考](../../../skills/myrlet/references/cli.md)；授权语义由[授权](../../architecture/authorization.md#principals-and-permission-tiers)定义；线上契约由 [Hub API](../../architecture/hub-api.md)定义。

## 身份认证

```bash
export MYRLET_HUB_URL='https://hub.example.com'
export MYRLET_HOME='/var/lib/myrlet-agent'   # supplies an owner-tier Worker credential
# or, for Admin-level coordination and Worker administration, run `myrlet login`
# once on the operator machine; it stores a revocable per-device credential.
```

Worker 或 Owner Agent 使用位于 `$MYRLET_HOME/worker/credentials.json` 的 Worker 凭据，并继承 Hub 分配的 `worker` 或 `owner` 层级；没有单独的 Agent 凭据。必须提交和协调 Task 的 Agent 需要 `owner` 层级或 Admin token。绝不要把 token 放进命令参数、已提交文件、Task prompt 或日志中。

## 标准循环

### 1. 观察

读取全局 `GET /v1/snapshot`（或 `myrlet --json list tasks` 和 `myrlet --json list workers`），以检查 Task、树、阻塞项、Worker、capability、活动 claim 和可领取的 Task ID。Snapshot 是有界观测，不是预留或并发授权。

### 2. 提交

提交一个 Task 或一个原子 bundle。提交**即授权执行**；没有单独的 dispatch 步骤：

```bash
myrlet --json submit \
  --idempotency-key release-notes-review-1 \
  --title 'Review the release notes' \
  --prompt 'Check the release notes against the changes in this checkout.' \
  --preferred-executor-kind codex

myrlet --json show '<task-id>'
```

对于 Task 树，传入 `--parent-task-id` 和同级 `--depends-on` 引用，或导入最多 100 个 Task 且带本地 `clientRef` 引用的 bundle。就绪、`held`/`queued` 和 `blockedBy` 由 [Task 模型 — 提交与就绪](../../architecture/task-model.md#submission-and-readiness)定义。

### 3. 诊断被阻塞的工作

`held` Task 会在 `blockedBy` 中列出阻塞依赖 ID 和状态。要解除阻塞，等待前置条件达到 `finished`，或编辑 Task 的 `dependencies` 指向其他同级 Task。取消前置条件**不会**级联；依赖者保持 `held`，直到被编辑或取消。`myrlet eligibility <task-id>` 报告可领取性和诊断信息，且不改变状态。

### 4. 监视

从 Snapshot 的 `eventCursor` 订阅 SSE，或运行 `myrlet --json watch`。把 SSE 帧视为失效提示，在做出决定前重新读取 Task 详情或 Snapshot。`task.deliverable`、`task.activity` 和 `task.owner_changed` 是刷新提示，不是权威载荷。SSE 机制和 `410 CursorExpired` 行为由 [Hub API — 事件日志与 SSE](../../architecture/hub-api.md#event-log-and-sse)定义。

### 5. 让 Worker 领取

`queued` Task 可领取。Hub 唤醒符合条件的 Worker，恰好一个 claim 获胜；你绝不匹配 claim 选择 Worker。Slot 选择和 `requiredCapabilities` 是硬约束；`preferredWorkerId`、`preferredRole` 和 `preferredExecutorKind` 是软偏好，绝不阻塞 claim。参见[唤醒与领取](../../architecture/worker-protocol.md#wakeup-and-claim)。

### 6. 飞行中转向或取消并调整方向

当 Task 在 Harness Executor 上处于 `dispatched` 时：

- **小幅纠偏**：用 `myrlet --json append '<task-id>' --message '...'` 发送一条飞行中消息（默认排队为后续消息，或在支持活动轮次转向时使用 `--steer`）。用相同的 `--request-id` 重复 `uncertain` 请求。
- **方向错误或暂停以重新思考**：不要留下远程 Slot 运行，也不要试图挂起它们——运行 `myrlet --json cancel '<task-id>'`，检查已捕获的 `show` 和 `activity` 输出以保留有用的发现，在本地对齐修订后的方案，并提交一个用 `--source-task-id '<task-id>'` 链接的干净 Task。

### 7. 在 Hub 之外评估

读取最新的 Harness 编写的 Progress、Task 的唯一 Deliverable（Task 详情中的 `deliverable`：Summary、Result Markdown、Artifact 元数据和 Link）、Activity 时间线与运行记录（`myrlet --json activity <task-id>`），以及 `finished` 状态。Summary 绝不替代 Result，Activity 也不是判定。Hub 从不评判成功或失败。模型由 [Harness 集成](../../architecture/harness-integration.md)和 [Deliverable](../../architecture/deliverables.md)定义。

### 8. 跟进或重试

- 已领取的父 Task 通过其 Worker 的 `finished` 报告结束。从未被领取的仅协调父 Task 可以用 `myrlet finish <task-id>` 关闭。
- 只有当 Worker 是该 Task 或某个祖先的有效 owner 时，它才能管理该 Task。用 `myrlet take <task-id>` 取得所有权；参见 [Task 所有权](../../architecture/authorization.md#task-ownership)。
- 每个 Task 都在自己的每 Task 目录中启动全新的原生 Session。对于多步延续，在新的 `submit --source-task-id <task-id>` 中显式传入具体发现、文件/分支坐标和 Deliverable 引用；要重新运行完全相同的定义，使用 `myrlet retry <task-id>`。复制或重试绝不取消或覆盖源 Task。
- 绝不要假设断开的 Worker 已停止执行。

## 冲突与失败处理

- **编辑时出现 `409 Conflict` / `409 InvalidTransition`**：Task 在你编辑期间被领取。claim 保留其提交时的上下文。再次决定前重新读取 Task；参见[对未领取 Task 的编辑](../../architecture/task-model.md#edits-to-an-unclaimed-task)。
- **丢失 owner**：如果 owner Worker 被吊销或降级，其写入会被拒绝。取得所有权或让 Admin 处理。
- **丢失响应**：用**相同的 `Idempotency-Key`** 重复完全相同的请求。绝不要因为响应超时就编造新键。
- **Worker 离线或缺少 Progress**：缺少 Progress 不是失败或终止。检查 Task 的 `updatedAtMs` 和 `activityCount`（`myrlet --json show <task-id>`），或读取 Activity 时间线（`myrlet --json activity <task-id>`），然后决定是等待、取消，还是创建一个单独的重试 Task。
- **取消**：`cancelled` 是终态，不证明远程进程或副作用已停止。它之后也绝不会变成 `finished`。

## 最小操作规则

- 一个 Task 在 `prompt` 中承载一个目标；可复用的指令属于作用域 Prompt，并在 claim 时被捕获，而不是复制到每个 Task 中。要求执行 Harness（在 Hub 或 Space Prompt 中）把确切的文件坐标、分支/提交引用和结论写入 `result.md`，并用 `myrlet attach` 注册补丁或文件，以便后续 Task 在全新 Session 中快速开始。参见[作用域 Prompt 与 Context](../../architecture/context.md)。
- 用 `spaceId` 对相关 Task 分组；Space 是逻辑分组，不是文件系统或执行沙箱。参见 [Space](../../architecture/spaces.md)。
- 把 Progress 当作观测。消费者绝不根据步骤预估或先前耗时预测剩余时间。
- 把依赖变更、取消和重试的决策留在 Agent 中，而不是 Hub 中。
