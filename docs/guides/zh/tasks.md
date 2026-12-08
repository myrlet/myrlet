# Task 工作流

本指南涵盖实用的 Task 生命周期：捕获草稿、手动触发、提交、检查、诊断阻塞、编辑未领取的工作、取消、结束仅协调的父 Task、重试、向运行中的 Task 发送消息、通过显式 Deliverable 跨 Task 继续工作，以及读取 Progress、Result 和 Activity。Myrlet 是 CLI 优先的：这些命令通常由你自己的编码 Harness 以 Owner Agent 身份运行，而 Web UI 作为只读的 Task 监控器。规范的 Task 模型由 [Task 模型](../../architecture/task-model.md)定义；确切 CLI 语法由 [CLI 参考](../../../skills/myrlet/references/cli.md)定义。

你需要 owner 层级的 Worker 凭据或 Admin token 来进行 Task 协调。参见 [Owner Agent 集成](agent-integration.md#身份认证)。

## 捕获草稿并手动触发

草稿用一个稳定的 Task ID 保存工作，但不授权执行。标题足以开始；只有触发时才需要完整定义。

```bash
# Capture it
myrlet --json create task --space myrlet --title 'Center the empty canvas'
# returns a TaskRecord whose status is "draft"

# Fill in the executable definition
myrlet --json update '<task-id>' \
  --prompt 'Center the empty state within the visible canvas' \
  --preferred-executor-kind pi

# Release the existing Task ID when you are ready
myrlet --json trigger '<task-id>' --idempotency-key release-A
```

触发会验证定义并应用常规就绪规则：当每个依赖都是 `finished` 时为 `queued`，否则为 `held`。Task ID 不变，随后 Worker 的 claim 会把它移到 `dispatched`。不完整的草稿返回 `400 InvalidInput` 并保持草稿状态。草稿绝不被领取、唤醒或计入 queued 积压；符合条件的空闲 Worker 也无法释放它。

创建草稿时添加 `--repeat` 可选择加入触发时复制的链条：

```bash
myrlet --json create task --space myrlet --title 'Nightly dependency audit' --repeat \
  --prompt 'Audit dependencies and open one issue if a fix is available.'
myrlet --json trigger '<task-id>' --idempotency-key audit-2026-12-08
# {"taskId":"task_…","status":"queued","nextDraftId":"task_…"}
```

响应恰好命名一个后继草稿。它立即可见、可编辑，并且可以无限期保持草稿状态；以后触发它会释放它并创建下一个草稿。结束或取消已释放的 Task 绝不会触发后继草稿。用相同幂等键重复同一 `trigger` 请求会返回相同的回执和后继 ID。草稿捕获、触发以及确切的后继字段复制规则由 [Task 模型 — 草稿捕获、触发与重复](../../architecture/task-model.md#draft-capture-trigger-and-repeat)定义。

## 提交 Task

提交即授权执行。没有单独的 dispatch 命令。

```bash
myrlet --json submit \
  --idempotency-key auth-refactor-review-1 \
  --title 'Review the auth refactor' \
  --prompt 'Review the diff between main and the auth-refactor branch. Report risks and missing tests.'

# Track it
myrlet --json show '<task-id>'
```

当每个已声明的依赖都已 `finished` 时，Task 变为 `queued`，否则为 `held`。`held` Task 会在 `blockedBy` 中报告阻塞 ID 和状态。就绪表由[提交与就绪](../../architecture/task-model.md#submission-and-readiness)定义。

常用提交选项：

| 需求 | 选项 |
| --- | --- |
| 子 Task | `--parent-task-id <id>`（最多 5 层） |
| 后续谱系 | `--source-task-id <id>`（指向更早 Task 的不可变链接） |
| 同级依赖 | `--depends-on <id>`（可重复） |
| 逻辑分组 | `--space <id>`（默认 `general`） |
| 必需环境 | `--capability <name>`（来自 Hub capability 列表） |
| 结构化上下文 | `--input <json>`、`--expected-output <json>`、`--ref <text>` |
| 软路由 | `--preferred-executor-kind claude\|codex\|pi\|process` |
| Harness 模型 | `--preferred-model <model>`（省略则使用 Harness 默认值） |
| 完整定义文件 | `--file task.json` |

`--preferred-model` 会原样传给运行该 Task 的 Harness。Worker 清单会公布每个 Executor 由操作者维护的模型列表，但该列表仅供参考：未公布的显式值仍会被接受，也不会针对已公布列表进行回退或验证。用 `myrlet show worker:<worker-id>` 检查 Worker（添加 `--json` 可获得相同清单的结构化数据）。

为新请求使用新的幂等键。用相同键重复完全相同的请求会重放已提交的结果；不同调用者复用该键会执行自己的操作。

### 从更早的 Task 继续工作

每个已领取的 Harness 支持的 Task 都在自己的每 Task 目录中启动全新的原生 Session；Myrlet `0.1.0` 不会跨 Task 恢复原生 Session。持续对话和多日规划留在你的 Owner Harness 中，而远程 Task 通过显式方式交付持久输出：

```bash
# Inspect findings, Deliverable metadata, and Activity from the earlier Task
myrlet --json show '<earlier-task-id>'
myrlet --json activity '<earlier-task-id>' --limit 200

# Submit a clean follow-up Task linked by sourceTaskId
myrlet --json submit \
  --idempotency-key auth-refactor-apply-1 \
  --source-task-id '<earlier-task-id>' \
  --title 'Implement auth refactor option B' \
  --prompt 'Apply option B from the earlier review on branch feat/auth-refresh (src/auth/token.rs). Run unit tests and attach the patch.'
```

把可复用的项目约定放进 Space Prompt，并指示 Harness 把具体文件路径、分支/提交坐标和结论记录到 `result.md`（以及通过 `myrlet attach` 提交任何补丁或生成文件），以便后续 Task 可以直接行动，无需从头重新探索，即使跨不同 Worker 或 Harness 类型也是如此。

## 提交 bundle

Bundle 原子地提交最多 100 个 Task，并解析 bundle 内的 `clientRef` 父级和同级引用：

```bash
myrlet --json import --file bundle.json --idempotency-key release-42-bundle-1
```

该事务应用相同的就绪规则。事务后所有前置条件均为 `finished` 的 Task 变为 `queued`；其余保持 `held`。它绝不选择 Worker 或领取 Task。Bundle 细节由 [Task Bundle 导入](../../architecture/task-model.md#task-bundle-import)定义。

## 检查 Task 与阻塞项

```bash
myrlet --json list tasks --status held
myrlet --json list tasks --space general --limit 100
myrlet --json show '<task-id>'
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json activity '<task-id>' --limit 200
```

- 当你拥有完整读取权限时，`show` 返回完整 Task，包括状态、claim、`blockedBy`、最新 Progress 步骤、单个 `deliverable` 对象（Summary、Result Markdown、Artifact 元数据和 Link）、运行记录以及 `activityCount`。
- `tree` 返回有界层级；`eligibility` 解释 Task 现在是否可领取以及缺少什么。
- `activity` 读取从 Harness 自身 stdout 投影出的有序 Activity 时间线：assistant 消息、推理、命令、文件读取和更改、工具调用以及生命周期或错误记录，从 `seq 0` 开始。空 stdout 不产生任何条目；Task prompt 不是 Activity 条目。

`held` Task 不可领取。通过完成某个前置条件（`finished` 会释放等待中的同级 Task）或编辑其依赖来修复它。`cancelled` 的前置条件会让依赖者保持 `held`。

## 编辑未领取的 Task

当 Task 处于 `held` 或 `queued` 时，你可以更改其定义或依赖：

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --title 'New title'
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json update '<task-id>' --clear-capabilities
myrlet --json update '<task-id>' --preferred-role builder
myrlet --json update '<task-id>' --clear-preferred-worker
```

省略的字段保持不变。`parentTaskId`、`sourceTaskId` 和 `clientRef` 不可变。Hub 会重新验证同级规则、拒绝环路、重新计算 `held` ⇄ `queued`，并重新发出唤醒。如果 claim 在竞争中获胜，编辑会以 `409 InvalidTransition` 失败，已领取的 Task 保留其执行上下文。参见[对未领取 Task 的编辑](../../architecture/task-model.md#edits-to-an-unclaimed-task)。

## 取消、结束与重试

```bash
# Cancel any non-terminal Task
myrlet --json cancel '<task-id>' --reason 'superseded'

# Close a coordination-only parent that was never claimed
myrlet --json finish '<task-id>'

# Create a new Task from an existing definition, linked by sourceTaskId
myrlet --json retry '<task-id>'
```

- `cancelled` 是终态。之后的 Worker Finish 报告绝不覆盖它，取消也不证明远程进程已停止。
- 已领取的父 Task 通过其 Worker 的 Finish 报告结束。创建子 Task 绝不会结束父 Task；仅协调的父 Task 需显式关闭。
- 重试会创建新 Task，绝不取消或替换源 Task。参见[业务重试](../../architecture/task-model.md#business-retry)。

## 向运行中的 Task 发送消息（或取消并转向）

在 `claude`、`codex` 或 `pi` Executor 上运行的 `dispatched` Task 可以通过其领取 Worker 接受 CLI 实时控制：`append` 消息、同一 Task 的 `pause`/`resume`，以及实时 `control` 状态读取。`process` Executor 不支持这些，Web UI 也不暴露任何实时控制界面（追加的消息会被动出现在 Activity 时间线中）。

```bash
# Queue a follow-up message for the next turn of the active execution
myrlet --json append '<task-id>' --message 'Skip full e2e benchmarks; run unit tests only.'

# Request active-turn steering where the Harness natively supports it (Pi and Codex)
myrlet --json append '<task-id>' --message 'Stop editing integration tests and focus on storage unit tests.' --steer

# Interrupt the active turn; resume continues the same live Session with a new turn
myrlet --json pause '<task-id>'
myrlet --json resume '<task-id>' --message 'Continue with the storage tests.'

# Read the live condition, wait remaining, and queued/held messages
myrlet --json control '<task-id>'
```

`append` 打印 `outcome`，以及可选的 `delivery` 和 `reason`，除非 outcome 为 `accepted`，否则以 `1` 退出：

- `accepted` 表示 Harness 或 Worker 接收了消息，不表示 Harness 已经消费它。`heldByWorker` 表示后续消息保存在 Worker 内存中，直到活动轮次结束；如果 Worker 重启，它会丢失（绝不重新提交）。
- `rejected`、`unsupported` 和 `unavailable` 表示没有向 Harness 发送任何内容（例如在不支持活动轮次转向的 Harness 上使用 `--steer`、Task 已在关闭，或 Worker 离线）。
- `uncertain` 表示在超时或断开前无法确认投递，Myrlet 绝不会自动重试。用相同的 `--request-id` 重复命令，以便 Worker 返回任何已记录的答案，而不会把消息应用两次。

`pause` 会中断活动轮次，Task 最多等待 30 分钟以等待 `resume`，后者用新轮次继续同一实时 Session（可选 `--message`）；`control` 报告实时状态。Codex 在 Pause 期间可能保持工具子进程运行，未 Resume 的已暂停 Task 会在等待到期时停止。Myrlet 不会为了让槽位等待原生用户输入响应而挂起。当总体方向正确、只想添加约束或缩减范围时，使用 `append`。当长时间运行的 Task 走错方向或你需要时间重新思考时，立即 `cancel` 它以释放 Slot，用 `show` 和 `activity` 检查已捕获的发现，并用 `--source-task-id` 提交干净的后续 Task。新的 Harness 支持的 Task 总是启动全新 Session；Pause/Resume 绝不恢复另一个 Task 的 Session。词汇和规则由 [Worker 协议 — 实时 Harness 控制](../../architecture/worker-protocol.md#live-harness-control)和 [Harness 集成 — 交互式执行](../../architecture/harness-integration.md#interactive-execution)定义。

## 读取 Progress、Result 和 Activity

Harness 可以在其 Task 目录中写入两个可选文件：

- `progress.json` —— 一份完整的执行步骤计划，包含状态、预估和实际时间。
- `result.md` —— 最新的 Markdown 报告。

Worker 会验证两者并将其同步到 Hub。Hub 为每个 Task 保留最新 Progress 和 Result，并按 `(taskId, seq)` 为每个 Activity 保留一行。Progress 绝不改变 Task 状态，Progress 和 Activity 都不是成功/失败判定。完整模型由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)和 [Activity 捕获](../../architecture/harness-integration.md#activity-capture)定义。

Task 列表和 Snapshot 只携带 `progressSummary`（`resolvedSteps`、`totalSteps` 和一个向下取整的 `percentage`）。完整 Task 详情携带有序步骤。没有整个 Task 的预估或倒计时。

## Deliverable / Artifact / Link

每个 Task 恰好有一个 Deliverable，包含四个独立更新的部分：最后一条 Assistant **Summary**、Harness 写入的 **Result**、显式注册的 **Artifact** 和外部 **Link**。Deliverable 变更绝不改变 Task 状态或 Progress。模型由 [Deliverable](../../architecture/deliverables.md)定义。

Harness 在其执行内部注册输出，使用本地控制套接字，无需 Hub 凭据：

```bash
# Register a file produced by the Harness (relative to its working directory)
myrlet attach '<task-id>' ./dist/report.pdf

# Register an external resource that already exists elsewhere
myrlet link '<task-id>' https://github.com/acme/repo/pull/42 --title 'Pull request'

# Remove one entry; the other parts stay unchanged
myrlet detach '<task-id>' '<artifact-id>'
myrlet unlink '<task-id>' '<link-id>'
```

Worker 会验证并暂存文件，然后以有界分块上传；Hub 在 Artifact 可见或可下载前验证其确切长度和 SHA-256。`hubConfirmed: true` 表示 Hub 已验证并存储了它；等待上传的暂存文件报告为 pending。`deliverableOutcome` 区分 `confirmed`、`pending`（可重试，包括断开连接期间）和 `rejected`（Hub 永久拒绝，本地意图已丢弃）；只有 `confirmed` 时 `hubConfirmed` 才为 true。Worker 会保留暂存副本直到 Hub 确认，因此重启会恢复上传。Artifact 随 Task 持久保存，与原始日志归档的过期无关。Harness 绝不接收 Hub 凭据，也绝不直接写入 Hub 存储。

通过 `show` 读取元数据；用与其他私有 Task 内容相同的完整 Task 读取授权，从 `GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}` 下载已确认的 Artifact。Hub 绝不抓取、代理或缓存 Link。

## 下载原始 Harness stdout 归档

Worker 把确切的未压缩 Harness stdout 保存为独立的每 Task 归档，与解析后的 Activity 和本地日志无关。具有完整 Task 可见性的客户端（Owner、Admin 或领取的 Worker）可从 `GET /v1/tasks/{id}/archive` 下载它；缺失或未确认的归档为 `404`。Hub 绝不让已确认的归档过期；当 Harness 发出未知或格式错误的记录时，解析结果可能与原始字节不同。原始输出可能包含机密，因此它遵循 Task 的读取范围，绝不出现于 Summary、Snapshot 或相关 Task 读取中。边界和上传机制由 [Harness 集成 — 原始 Task 归档](../../architecture/harness-integration.md#raw-task-archive)定义。

## 诚实解读状态

用 `myrlet show <task-id>` 查看当前状态。六个值及其合法转换由 [Task 模型 — 生命周期](../../architecture/task-model.md#lifecycle)定义；本指南不再重述。实践中：`draft` 已捕获但未授权运行，`held` 和 `queued` 尚未运行，`dispatched` 已有已提交的 claim，`finished` 表示处理已结束且**不是**成功或失败判定，`cancelled` 是终态且不证明远程进程已停止。
