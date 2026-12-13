# Task 工作流

本指南跟随一个任务从创建到留下结果的全过程。你会创建草稿、释放它、让 Worker 领取并执行、查看 Progress 和 Deliverable，然后决定接受结果、追加指导还是重试。后面的章节再介绍 bundle、编辑、取消以及如何读取状态。

Myrlet 以 CLI 为主：这些命令通常由你自己的编码 Harness 以 Owner Agent 身份运行，Web UI 则是只读的任务监控器。规范的任务模型见[任务模型](../../architecture/task-model.md)；完整的命令语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

你需要 owner 层级的 Worker 凭据或 Admin token 才能协调任务。参见 [Owner Agent 指南](agent-integration.md#身份认证)。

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

触发会验证定义并应用常规就绪规则：当每个依赖都是 `finished` 时为 `queued`，否则为 `held`。任务 ID 不变，随后 Worker 的 claim 会把它移到 `dispatched`。不完整的草稿返回 `400 InvalidInput` 并保持草稿状态。草稿绝不被领取、唤醒或计入 queued 积压；符合条件的空闲 Worker 也无法释放它。

创建草稿时添加 `--repeat` 可选择加入触发时复制的链条：

```bash
myrlet --json create task --space myrlet --title 'Nightly dependency audit' --repeat \
  --prompt 'Audit dependencies and open one issue if a fix is available.'
myrlet --json trigger '<task-id>' --idempotency-key audit-2026-12-08
# {"taskId":"ABCDEFGHJKMNPQRS","status":"queued","nextDraftId":"ABCDEFGHJKMNPQRT"}
```

使用 `--repeat` 时，触发会释放当前任务 ID，并在同一事务中创建一个可编辑的后继草稿。`trigger` 响应通过 `nextDraftId` 返回后继草稿的 ID；被释放的任务保留原 `taskId` 和状态。后继草稿立即可见、可编辑，也可以无限期保持草稿状态；以后触发它会释放它并创建下一个后继草稿。结束或取消已释放的任务绝不会触发后继草稿。用相同幂等键重复同一 `trigger` 请求会返回相同的回执和 `nextDraftId`。创建草稿、触发以及确切的后继字段复制规则由[任务模型 — 创建草稿、触发与重复](../../architecture/task-model.md#draft-capture-trigger-and-repeat)定义。

## 定时触发草稿

使用草稿直属 Owner 的凭据。Admin 创建的草稿没有 Owner，获得授权的 Owner 需要先用 `myrlet take '<task-id>'` 接管。上级任务的 Owner 和 Admin 仍可手动触发或解除定时。CLI 优先使用 Admin 凭据，操作前请核对当前身份。

```bash
# 五分钟后首次触发，此后每 24 小时一次
at_ms=$(( ($(date +%s) + 300) * 1000 ))
myrlet --json create task --title '依赖检查' --prompt '报告过期的依赖包' \
  --repeat --trigger-at-ms "$at_ms" --repeat-every-seconds 86400
myrlet --json list tasks --status draft
myrlet --json show '<task-id>'
myrlet update '<task-id>' --trigger-at-ms '<新的 Unix 毫秒时间戳>'
myrlet update '<task-id>' --clear-trigger
```

列表项和详情中的 `task.task` 都会显示 `triggerAtMs`。单次定时无需 `--repeat`。开启重复但未设间隔时，后继草稿等待手动触发。提前手动触发会消耗当次计划。Hub 恢复后只释放一次逾期任务，后继时间直接推进至未来。下次时间以释放为准，即便当前任务仍是 `held` 也会继续计时，因此不同轮次可能重叠。

取消剩余草稿可终止重复。解除定时则保留草稿供手动触发。接管、降级、撤权或其他主体修改定义会解除定时。Hub 若因定义无效解除定时，可查看诊断信息，修正后重新设置。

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

当每个已声明的依赖都已 `finished` 时，任务变为 `queued`，否则为 `held`。`held` 任务会在 `blockedBy` 中报告阻塞 ID 和状态。就绪表由[提交与就绪](../../architecture/task-model.md#submission-and-readiness)定义。

常用提交选项：

| 需求 | 选项 |
| --- | --- |
| 子任务 | `--parent-task-id <id>`（最多 5 层） |
| 后续谱系 | `--source-task-id <id>`（指向更早任务的不可变链接） |
| 同级依赖 | `--depends-on <id>`（可重复） |
| 逻辑分组 | `--space <id>`（默认 `general`） |
| 必需环境 | `--capability <name>`（来自 Hub capability 列表） |
| 结构化上下文 | `--input <json>`、`--expected-output <json>`、`--ref <text>` |
| 软路由 | `--preferred-executor-kind claude\|codex\|pi\|process` |
| Harness 模型 | `--preferred-model <model>`（省略则使用 Harness 默认值） |
| 完整定义文件 | `--file task.json` |

`--preferred-model` 会原样传给运行该任务的 Harness。Worker 清单会公布每个 Executor 由操作者维护的模型列表，但该列表仅供参考：未公布的显式值仍会被接受，也不会针对已公布列表进行回退或验证。用 `myrlet show worker:<worker-id>` 检查 Worker（添加 `--json` 可获得相同清单的结构化数据）。

为新请求使用新的幂等键。用相同键重复完全相同的请求会返回原始回执；不同调用者复用该键会执行自己的操作。任务写操作打印回执（`id`、`status`、`ownerWorkerId`），而不是任务本身；用 `show` 读取当前状态。

### 从更早的 Task 继续工作

**目标：** 把可复用的发现和文件交给新任务，而不依赖更早的原生 Session。

每个已领取的 Harness 支持的任务都在自己的每任务目录中启动全新的原生 Session；Myrlet `0.1.0` 不会跨任务恢复原生 Session。持续对话和多日规划留在你的 Owner Harness 中，而远程任务通过显式方式交付持久输出：

```bash
# 检查更早任务的发现、Deliverable 元数据和 Activity
myrlet --json show '<earlier-task-id>'
myrlet --json activity '<earlier-task-id>' --limit 200

# 提交一个通过 sourceTaskId 关联的干净后续任务
myrlet --json submit \
  --idempotency-key auth-refactor-apply-1 \
  --source-task-id '<earlier-task-id>' \
  --title 'Implement auth refactor option B' \
  --prompt 'Apply option B from the earlier review on branch feat/auth-refresh (src/auth/token.rs). Run unit tests and attach the patch.'
```

把可复用的项目约定放进 Space Prompt，并指示 Harness 把具体文件路径、分支/提交坐标和结论记录到 `result.md`（以及通过 `myrlet attach` 提交任何补丁或生成文件），以便后续任务可以直接行动，无需从头重新探索，即使跨不同 Worker 或 Harness 类型也是如此。

## 提交 bundle

**目标：** 把最多 100 个相关任务作为一个原子事务提交。

Bundle 原子地提交最多 100 个任务，并解析 bundle 内的 `clientRef` 父级和同级引用：

```bash
myrlet --json import --file bundle.json --idempotency-key release-42-bundle-1
```

该事务应用相同的就绪规则。事务后所有前置条件均为 `finished` 的任务变为 `queued`；其余保持 `held`。它绝不选择 Worker 或领取任务。Bundle 细节由 [任务 Bundle 导入](../../architecture/task-model.md#task-bundle-import)定义。

## 检查 Task 与阻塞项

**目标：** 弄清任务在等待什么，以及现在能否运行。

```bash
myrlet --json list tasks --status held
myrlet --json list tasks --space general --limit 100
myrlet --json show '<task-id>'
myrlet --json tree '<task-id>'
myrlet --json eligibility '<task-id>'
myrlet --json activity '<task-id>' --limit 200
```

- 当你拥有完整读取权限时，`show` 返回完整任务，包括状态、claim、`blockedBy`、最新 Progress 步骤、单个 `deliverable` 对象（Summary、Result Markdown、Artifact 元数据和 Link）、运行记录以及 `activityCount`。
- `tree` 返回有界层级；`eligibility` 解释任务现在是否可领取以及缺少什么。
- `activity` 读取从 Harness 自身 stdout 投影出的 Activity 时间线：assistant 消息、推理、使用 Harness 原生名称的工具调用（包括 shell 命令、文件读取和编辑），以及生命周期或错误记录，从 `seq 0` 开始。它是尽力而为的：条目可能缺失或迟到，`seq` 可能有空缺，因此绝不是完成的证据。空 stdout 不产生任何条目；任务 Prompt 不是 Activity 条目。完整输出见下文的原始归档。

`held` 任务不可领取。通过完成某个前置条件（`finished` 会释放等待中的同级任务）或编辑其依赖来修复它。`cancelled` 的前置条件会让依赖者保持 `held`。

## 编辑未领取的 Task

**目标：** 在 Worker 领取之前修改任务的定义或依赖。

当任务处于 `draft`、`held` 或 `queued` 时，你可以更改其定义或依赖：

```bash
myrlet --json update '<task-id>' --depends-on '<other-id>'
myrlet --json update '<task-id>' --title 'New title'
myrlet --json update '<task-id>' --capability gpu --capability docker
myrlet --json update '<task-id>' --clear-capabilities
myrlet --json update '<task-id>' --preferred-role builder
myrlet --json update '<task-id>' --clear-preferred-worker
```

省略的字段保持不变；CLI 只发送指定的字段，由 Hub 合并。`kind`、`parentTaskId`、`sourceTaskId` 和 `clientRef` 不可变。依赖变化时，Hub 会重新验证同级规则并拒绝环路，重新计算 `held` ⇄ `queued`，并重新发出唤醒。如果 claim 在竞争中获胜，编辑会以 `409 InvalidTransition` 失败，已领取的任务保留其执行上下文。参见[对未领取任务的编辑](../../architecture/task-model.md#edits-to-an-unclaimed-task)。

## 取消、结束与重试

**目标：** 停止工作，或启动一个有关联的替代任务。

```bash
# 取消任何非终态任务
myrlet --json cancel '<task-id>' --reason 'superseded'

# 从现有定义创建新任务，并通过 sourceTaskId 关联
myrlet --json retry '<task-id>'
```

- `cancelled` 是终态。之后的 Worker Finish 报告绝不覆盖它，取消也不证明远程进程已停止。
- 用 `myrlet --json submit --file group.json` 提交 `{"kind":"coordination","title":"验证"}`。协调任务的状态由子任务决定，执行任务由领取它的 Worker 报告结束。
- 重试会创建新任务，绝不取消或替换源任务。参见[业务重试](../../architecture/task-model.md#business-retry)。

## 向运行中的 Task 发送消息（或取消并转向）

**目标：** 调整正在运行的任务，或停止它并启动干净的后续任务。

在 `claude`、`codex` 或 `pi` Executor 上运行的 `dispatched` 任务可以通过其领取 Worker 接受一次 CLI 实时追加。`process` Executor 不支持，Web UI 也不暴露任何实时控制界面（追加的消息会被动出现在 Activity 时间线中）。

```bash
# 为活动执行的下一个轮次排队一条后续消息
myrlet --json append '<task-id>' --message 'Skip full e2e benchmarks; run unit tests only.'

# 在 Harness 原生支持时请求活动轮次转向（Pi 和 Codex）
myrlet --json append '<task-id>' --message 'Stop editing integration tests and focus on storage unit tests.' --steer
```

`append` 打印 `outcome`，以及可选的 `delivery` 和 `reason`，除非 outcome 为 `accepted`，否则以 `1` 退出：

- 执行中仅 Pi 支持原生后续消息。Claude 和 Codex 可在手动执行空闲时接收下一轮输入。`accepted` 表示已接收，不能证明消息已被处理。
- `rejected`、`unsupported` 和 `unavailable` 表示没有向 Harness 发送任何内容（例如在不支持活动轮次转向的 Harness 上使用 `--steer`、任务已在关闭，或 Worker 离线）。
- `uncertain` 表示在超时或断开前无法确认投递，Myrlet 绝不会自动重试。用相同的 `--request-id` 重复命令，以便 Worker 返回任何已记录的答案，而不会把消息应用两次。

没有 pause 或 resume：实时执行要么继续，要么被取消。当总体方向正确、只想添加约束或缩减范围时，使用 `append`。当长时间运行的任务走错方向或你需要时间重新思考时，立即 `cancel` 它以释放 Slot，用 `show` 和 `activity` 检查已捕获的发现，并用 `--source-task-id` 提交干净的后续任务。新的 Harness 支持的任务总是启动全新 Session；追加绝不恢复另一个任务的 Session。词汇和规则由 [Worker 协议 — 实时 Harness 控制](../../architecture/worker-protocol.md#live-harness-control)和 [Harness 集成 — 交互式执行](../../architecture/harness-integration.md#interactive-execution)定义。

### 手动结束与优雅关闭

```bash
# 在 idle 的 manual 任务的同一原生 Session 中执行后续指令
myrlet --json append '<task-id>' --message '处理 review 意见。'

# 优雅处理已接受的工作后关闭实时执行
myrlet --json close '<task-id>'
```

创建时设置 `execution.completionPolicy: "manual"` 的任务（支持 `claude`、`codex` 和 `pi`；省略时为 `auto`）在每轮执行结束后保留原 Harness 和 Slot。再次 `append` 会在同一个原生 Session 中作为下一轮运行，之后又回到 idle。有权限的 `myrlet close '<task-id>'` 会锁定优雅关闭：当前轮和已接受的后续消息执行完毕，新的 append 被拒绝，Worker 走正常的清理和 Finish 流程。Cancel 仍然立即生效；整个执行的 Timeout 包含 idle 和关闭等待时间，不因 Append 重置。不提供 Task 创建 UI。参见[结束策略契约](../../architecture/task-model.md#execution-completion-policy)。

## 读取 Progress、Result 和 Activity

**目标：** 不靠猜测就能看到任务做了什么、产出了什么。

Harness 可以在其任务目录中写入两个可选文件：

- `progress.json` —— 一份完整的 Task 级执行步骤计划，包含状态、预估和实际时间。新增工作可以追加步骤，不按轮次切分。
- `result.md` —— 最新的 Markdown 报告。

Worker 会验证两者并将其同步到 Hub。Hub 为每个任务保留最新 Progress 和 Result，并按 `(taskId, seq)` 为每个 Activity 保留一行。Progress 绝不改变任务状态，Progress 和 Activity 都不是成功/失败判定。完整模型由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)和 [Activity 捕获](../../architecture/harness-integration.md#activity-capture)定义。Harness 侧的报告机制由 [Worker Harness 执行（英文）— 报告 Progress](../worker-harness-execution.md#report-progress)介绍。

任务列表和 Snapshot 只携带 `progressSummary`（`resolvedSteps`、`totalSteps` 和一个向下取整的 `percentage`）。完整任务详情携带有序步骤。没有整个任务的预估或倒计时。

## Deliverable / Artifact / Link

**目标：** 理解一个任务的唯一 Deliverable 的四个部分并取回它们。

每个任务恰好有一个 Deliverable，包含四个独立更新的部分：最后一条 Assistant **Summary**、Harness 写入的 **Result**、显式注册的 **Artifact** 和外部 **Link**。Deliverable 变更绝不改变任务状态或 Progress。模型由 [Deliverable](../../architecture/deliverables.md)定义。

输出由 Harness 在执行内部通过本地控制套接字注册；文件只有在 `attach` 后才成为 Artifact，URL 只有在 `link` 后才成为 Link。完整报告工作流、结果状态和验证规则由 [Worker Harness 执行（英文）— 注册 Artifact 与 Link](../worker-harness-execution.md#register-artifacts-and-links)介绍。Artifact 随任务持久保存，与 Worker 本地日志的保留期无关。

通过 `show` 读取元数据；用 `myrlet download <task-id> <artifact-id> --output <path>` 下载已确认的 Artifact，它会在发布前校验确认的字节数和 SHA-256，且绝不覆盖现有文件。底层路由是 `GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}`，与其他私有任务内容享有相同的完整任务读取授权。Hub 绝不抓取、代理或缓存 Link。

## 下载原始 Harness stdout 归档

**目标：** 取得确切的 Harness stdout，用于审计或调试。

Worker 把确切的未压缩 Harness stdout 保存为独立的每任务归档，与解析后的 Activity 和本地日志无关。具有完整任务可见性的客户端（Owner、Admin 或领取的 Worker）可从 `GET /v1/tasks/{id}/archive` 下载它；缺失或未确认的归档为 `404`。Hub 绝不让已确认的归档过期；当 Harness 发出未知或格式错误的记录时，解析结果可能与原始字节不同。原始输出可能包含机密，因此它遵循任务的读取范围，绝不出现于 Summary、Snapshot 或相关任务读取中。边界和上传机制由 [Harness 集成 — 原始任务归档](../../architecture/harness-integration.md#raw-task-archive)定义。

## 诚实解读状态

**目标：** 正确理解六个状态，不把它们当作成功或失败。

用 `myrlet show <task-id>` 查看当前状态。六个值及其合法转换由 [任务模型 — 生命周期](../../architecture/task-model.md#lifecycle)定义；本指南不再重述。实践中：`draft` 已捕获但未授权运行，`held` 和 `queued` 尚未运行，`dispatched` 已有已提交的 claim，`finished` 表示处理已结束且**不是**成功或失败判定，`cancelled` 是终态且不证明远程进程已停止。协调组（`kind: "coordination"`）则显示由子任务派生的 `pending`、`active` 或 `finished`，因此先读 `kind` 再读 `status`。
