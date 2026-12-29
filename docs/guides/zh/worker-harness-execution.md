# Worker Harness 执行

**读者：** 执行已领取 Task 的 Harness 进程。负责提交、观察、暂停和协调 Task 的 Owner Agent 另见 [Owner Agent 指南](agent-integration.md)。

读完本指南后，你将能够从捕获的 Context 完成引导，理解三个作用域 Prompt，通过显式关系和 Round 保持连续性，并上报每轮 Progress、Task Result、注册 Artifact 与 Link 以及完成状态。本指南提供操作建议，不是契约。具体 Task 的约束来自捕获的 Prompt 和启动提示词；精确语义由 [Harness 集成](../../architecture/harness-integration.md)、[作用域 Prompt 与 Context](../../architecture/context.md) 以及文末的其他权威参考定义。不要在运行时抓取本网站来发现强制行为。

## 不是 Owner Agent

- **Owner Agent** 持有用户的对话和决定。它提交 Task、观察执行、追加指导、取消，并判断结果意味着什么。参见 [Owner Agent 指南](agent-integration.md)。
- **Worker Harness** 由 Worker 启动，在一个全新的原生 Session 和私有的每 Task 目录中执行一个已领取的 Task。它通过执行本地的 `myrlet` CLI 上报，绝不直接与 Hub 通信。
- Harness 不是第二个规划器，也不拥有其他 Task。如果 Task 需要改变方向或范围，应如实上报，而不是悄悄扩大范围。

## 使用 `myrlet context <task-id>` 引导

在开始时使用启动提示词中的 Task ID 运行一次：

```bash
myrlet context '<task-id>'
```

回复会在一次调用中返回完整的领取时捕获输入：

- `# Hub` —— Hub Prompt；未设置时返回说明该作用域未设置的一行文本。
- `# Space` —— Space Prompt，或说明其不存在的一行文本。
- `# Worker` —— Worker Prompt，或说明其不存在的一行文本。
- `# Task` —— Task ID、标题、Space、领取 Worker、关系、标签、超时、原始提示词与捕获输入，以及最后的 `## Execution facts` 块，其中包含 Worker 管理的 Task 目录和 Rounds 目录、Result 路径，以及仅在 Round 打开时的 Progress 路径。

它读取本地快照，在 Hub 不可达时仍可使用，且从不分页。不要用自己对对话的记忆或本网站替代引导。确切的回复边界由[作用域 Prompt 与 Context — Context](../../architecture/context.md#context)定义。

## 三个作用域 Prompt

| 作用域 | 来源 | 职责 |
| --- | --- | --- |
| Hub | `prompt:hub` | 由 Admin 设置的全局执行指令；每次领取共享的基线。 |
| Space | `prompt:space:<space-id>` | 此 Space 内 Task 的约定与上下文。 |
| Worker | `prompt:worker:<worker-id>` | 适用于此 Worker 的执行事实与约束。 |

每个作用域最多保存一份 Markdown Prompt。首次提交的 claim 会把三个 Prompt 与 Task 定义一起快照；之后编辑 Prompt 只影响未来的 claim。保存在这些作用域之外的命名 Prompt 不会被自动交付，也不会在 Context 中作为额外作用域显示；其文本可以成为提交的 Task 提示词的一部分，包括通过 Role 引入。遵循你收到的组合，不要假定优先级。Prompt 模型由[作用域 Prompt 与 Context — 作用域 Prompt](../../architecture/context.md#scoped-prompts)定义，启动时的组合由 [Harness 集成 — 启动提示词](../../architecture/harness-integration.md#startup-prompt)定义。

## Task 连续性与 Round

每个 Harness-backed Task 都在自己的每 Task 目录中启动全新的原生 Session；Myrlet `0.1.0` 不会恢复另一个 Task 的原生 Session。同一 Task 内的连续性按 Round 传递；Task 之间的连续性必须显式建立并由 Owner 驱动：

- Task 会跨 Round 保持存活。Round 边界由 Worker 而不是由你负责：Round 在实际执行开始时打开，在串行化执行变为空闲时结算；只有当后续已接受的输入在真正空闲边界之后实际运行时，才会打开新 Round。
- 在两次空闲之间运行的 Steer 输入仍属于同一 Round。Round 是交付检查点：Worker 会在原生前台轮次完成且没有仍活动的显式跟踪子 Agent（例如 Claude Code Agent/Subagent 工作或 Codex 托管子线程）后结算它。普通后台 shell 命令、服务器、测试、tail/watch 监视器和一般通知不会让同一 Round 保持打开；仍须在结束本轮前等待并使用所需结果，因为结算会固定 Round 边界，即使独立的 Result 上报稍后才到达，迟到工作也不会归属到该 Round。之后真正的原生前台轮次属于新 Round；单条通知不会创建 Round。不要自行创建、编号或关闭 Round，也不要假定每条新提示词总是对应新 Round。
- `parentTaskId`、`sourceTaskId` 和同级 `dependencies` 由 Owner 在提交独立后续任务或重试时选择。
- 在 Task 级 `result.md` 中记录具体文件路径、分支与提交坐标以及结论。
- 用 `myrlet attach` 注册可复用补丁或生成文件，让后续工作无需重新探索即可使用。

参见[任务模型 — 业务重试](../../architecture/task-model.md#business-retry)和 [Deliverable](../../architecture/deliverables.md)。

### 如果你不是原生 Harness

通用 Worker 契约止于 Round。没有 Harness、Session、Turn、工具调用或 token 遥测的 Worker 仍可执行 Task 并上报 Round：它观察自己实际的工作边界，捕获真实的最终输出作为 Round Result，并通过与执行方式无关的 `worker-sdk` 上报有序生命周期事件。SDK 的上报器使用 `post_lifecycle` 发送生命周期报告（取代旧的 finish 调用），客户端可读取 `rounds`/`round`；`activity` 是 Task 全局的，不按 Round 过滤，调用方应按每个条目可选的 `roundNumber` 在客户端过滤。一份生命周期报告是从 1 开始的单调 `seq`；Hub 保存最新已接受的序号和摘要，并返回 `LifecycleReceipt { taskId, seq, duplicate }`，因此精确重试是幂等的，而过期、跳号或冲突的报告会被拒绝。原生 Turn 分组是可选观测；没有 Turn 边界时保持缺失，不要凭空构造，也不要根据单个原生 Turn 结束推断 Round 完成。[Worker 协议](../../architecture/worker-protocol.md)和 [Harness 集成](../../architecture/harness-integration.md)定义确切契约。

## 上报 Progress

如果 Context 显示 `Current Round: none`（`progressFile: null`），等待 Round 打开后重新读取 Context。否则把完整快照写入所报告的 `rounds/<number>/progress.json` 路径。例如：

```json
{"progress":[{"index":1,"title":"Run checks","status":"running","estimateMin":5}]}
```

然后同步：

```bash
myrlet progress '<task-id>'
```

- Worker 从自己的串行化状态本地解析当前 Round；你无需提供路径、Round 编号或正文。写入旧 Round 目录的迟到内容不会破坏更新的 Round。
- 每次发送该 Round 的完整快照；每次写入都会替换同一 Round 之前的报告。
- 步骤索引在 Round 内局部有效。步骤状态只是观测。Progress 绝不改变 Task 状态，也绝不是成功或失败的判定。
- 若同一 Round 内收到额外指令，读取现有 `progress.json`，保留稳定索引以及已完成步骤及其实际时间戳，按需修改未完成步骤，并且只为新工作追加步骤。不要把某个 Round 的步骤带入另一个 Round。
- `estimateMin` 是时长估计，不是截止时间；不要从它推导截止时间。Progress 是可选的，没有强制遥测。
- 本地回执不证明 Hub 已存储。只有已确认的写入才使 `hubConfirmed` 为 true，缺少报告只是一项观测。未上报的 Progress 在 Hub 上保持未知，而不是零。

文件结构由[Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)定义。

## 上报 Task Result 与完成状态

写入 Task 级 Markdown 报告 `result.md`，然后进行对账：

```bash
myrlet result '<task-id>'
myrlet result '<task-id>' --check
myrlet result '<task-id>' --status
```

`result` 同步最新值；`--check` 请求建议性 Markdown 反馈；`--status` 比较本地与 Hub 副本。`result.md` 是跨 Round 通过追加或替换持续维护的一份 Task 级值；它绝不按 Round 重置，也不是各 Round Result 的拼接。工作完成后运行：

```bash
myrlet done '<task-id>'
myrlet done '<task-id>' --close
```

`done` 报告 Harness 已完成当前工作并请求 Result 对账。使用 `--close` 时，Worker 先对账 Result，再请求优雅 Close 此 Worker 本地领取的 Task：当前 Round 正常排空，活动轮次绝不会被强制杀死，已经 closing 或处于终态的 Task 是幂等的，`auto` Task 会将其视为无害操作。只有当 Worker 观察到执行结束或明确未启动时，才上报 Finish；缺少 `done` 不会伪造 Finish，也不会阻止 Finish。不要自行上报 Round 结算：Worker 从实际串行化执行推导每个已结算 Round 及其不可变的 Round Result，并在结算边界捕获真实完整的最终输出，而不是稍后采样不断变化的尾部。没有完整输出时 Round Result 可以缺失；绝不要凭空编造。明确启动失败的启动不会产生 Round。

对于 `manual` 结束策略的 Task，同一个 Harness 在结算后仍保持可用；它不需要保持工具、shell 等待循环或人为的 Progress 步骤。正常结束当前轮次即可。

## 注册 Artifact 与 Link

Artifact 与 Link 必须显式注册：文件只有经过 `attach` 后才成为 Artifact，URL 只有经过 `link` 后才成为 Link。

```bash
myrlet attach '<task-id>' ./dist/report.pdf
myrlet link '<task-id>' https://example.com/report --title 'Report'
myrlet detach '<task-id>' '<artifact-id>'
myrlet unlink '<task-id>' '<link-id>'
```

- `attach` 的路径相对于 Harness 工作目录。
- Worker 验证并暂存文件，然后上传；Hub 在 Artifact 可下载前验证精确长度与 SHA-256。
- `deliverableOutcome` 为 `confirmed`、`pending`（可重试，包括断线期间）或 `rejected`（永久拒绝，本地意图已丢弃）。只有 `confirmed` 才使 `hubConfirmed` 为 true。
- Artifact 随 Task 持久保存，独立于原始日志归档的保留期。Hub 绝不抓取、代理或缓存 Link。

完整模型与 HTTP 行为由 [Deliverable](../../architecture/deliverables.md)和 [Hub API](../../architecture/hub-api.md)定义。原始 stdout 归档由 [Harness 集成 — 原始 Task 归档](../../architecture/harness-integration.md#raw-task-archive)定义。

## 边界

- Worker 不会注入 Hub 凭据。托管上报使用本地套接字；[Pull 执行](agent-integration.md#无守护进程的-pull-worker-执行cli-与-mcp)是单独的工作流。
- Myrlet 不沙箱化执行。在 Worker 的预期环境中工作，并遵循捕获的 Prompt。
- 不要为自己创建控制输入。实时控制可以来自 Admin、`owner` 或对此 Space 具有 `collaborate` 的 Worker。
- 本网站只是补充资料。不要把它当作 Prompt 存储或运行时依赖。
- 不要对 Myrlet 源码或 Hub 状态做附带改动，也绝不要编辑另一个 Task 的目录或另一个 Round 的目录。任务明确要求的源码改动是允许的；请让改动保持在该 Task 及其捕获 Prompt 的范围内。

## 权威参考

- [Harness 集成](../../architecture/harness-integration.md)
- [作用域 Prompt 与 Context](../../architecture/context.md)
- [任务模型](../../architecture/task-model.md)
- [Deliverable](../../architecture/deliverables.md)
- [Worker 协议](../../architecture/worker-protocol.md)
- [CLI 参考](../../../skills/myrlet/references/cli.md)
- [Myrlet Agent Skill](../../../skills/myrlet/SKILL.md)
