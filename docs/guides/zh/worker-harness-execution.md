# Worker Harness 执行

**受众：** 执行已领取 Task 的 Harness 进程。负责提交、观察、引导和协调 Task 的 Owner Agent 有单独的指南：[Owner Agent 指南](agent-integration.md)。

本指南介绍执行侧工作流：从捕获的 Context 引导，在三个作用域 Prompt 内工作，报告 Progress，并交付 Result、Artifact 和 Link。它是指导，不是契约。约束某个具体 Task 的指令来自其捕获的 Prompt 和启动提示；确切语义由 [Harness 集成](../../architecture/harness-integration.md)、[作用域 Prompt 与 Context](../../architecture/context.md)以及文末的其他权威参考定义。不要在运行时抓取本网站来获取强制行为。

## 不是 Owner Agent

- **Owner Agent** 持有用户的对话和决策。它提交 Task、观察执行、追加指导、取消，并决定结果意味着什么。参见 [Owner Agent 指南](agent-integration.md)。
- **Worker Harness** 由 Worker 启动，在全新的原生 Session 和私有的每 Task 目录中执行一个已领取的 Task。它通过执行本地的 `myrlet` CLI 报告，绝不直接与 Hub 通信。
- Harness 不是第二个规划者，也不拥有其他 Task。如果 Task 需要改变方向或范围，请如实报告，而不是悄悄扩大范围。

## 用 `myrlet context <task-id>` 引导

在开始时运行一次，使用启动提示中的 Task ID：

```bash
myrlet context '<task-id>'
```

回复是一次调用取得的完整 claim 捕获输入：

- `# Hub` —— Hub Prompt 与 Hub 范围的事实。
- `# Space` —— Space Prompt 与 Task 所属的 Space。
- `# Worker` —— Worker Prompt 与路径等 Worker 所有的执行事实。
- `# Task` —— Task 定义、它的分配以及捕获的上下文。

它读取本地快照，在 Hub 不可达时也能工作，并且从不分页。不要用你对对话的记忆或本网站替代这次引导。确切的回复边界由[作用域 Prompt 与 Context — Context](../../architecture/context.md#context)定义。

## 三个作用域 Prompt

| 作用域 | 来源 | 职责 |
| --- | --- | --- |
| Hub | `prompt:hub` | 由 Admin 设置的集群级执行指令；每次 claim 的共享基线。 |
| Space | `prompt:space:<space-id>` | 该 Space 中 Task 的约定与上下文。 |
| Worker | `prompt:worker:<worker-id>` | 适用于该 Worker 的执行事实和约束。 |

每个作用域最多持有一个 Markdown Prompt。首次提交的 claim 会把三者与 Task 定义一起快照；之后编辑 Prompt 只影响未来的 claim。请遵循你收到的组合，而不要假设某种优先级。Prompt 模型由[作用域 Prompt 与 Context — 作用域 Prompt](../../architecture/context.md#scoped-prompts)定义，启动时的组合由 [Harness 集成 — 启动提示](../../architecture/harness-integration.md#startup-prompt)定义。

## Task 连续性与显式关系

每个 Harness 支持的 Task 都在自己的每 Task 目录中启动全新的原生 Session；Myrlet `0.1.0` 不会恢复另一个 Task 的原生 Session。连续性是显式且由 Owner 驱动的：

- Owner 在提交后续 Task 或重试时选择 `parentTaskId`、`sourceTaskId` 和同级 `dependsOn` 引用。
- Harness 把具体文件路径、分支和提交坐标以及结论记录到 `result.md`。
- 可复用的补丁或生成文件通过 `myrlet attach` 注册，以便后续 Task 无需重新探索即可使用。

参见 [Task 模型 — 业务重试](../../architecture/task-model.md#business-retry)和 [Deliverable](../../architecture/deliverables.md)。

## 报告 Progress

把 `progress.json` 写成一份完整的 JSON 对象并同步：

```bash
myrlet progress '<task-id>'
```

- 每次都发送完整快照；每次写入都会替换之前的报告。
- 步骤状态是观测。Progress 绝不改变 Task 状态，也绝不是成功或失败判定。
- `estimateMin` 是时长预估，不是截止时间；不要据此推导截止时间。
- 本地回执不能证明 Hub 已存储。只有已确认的写入才会令 `hubConfirmed` 为 true，缺少报告只是一项观测。

文件结构由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)定义。

## 报告 Result 与完成

把最新 Markdown 报告写入 `result.md`，然后同步它：

```bash
myrlet result '<task-id>'
myrlet result '<task-id>' --check
myrlet result '<task-id>' --status
```

`result` 同步最新值；`--check` 请求参考性的 Markdown 反馈；`--status` 比较本地和 Hub 副本。工作完成后运行：

```bash
myrlet done '<task-id>'
```

`done` 表示 Harness 已完成工作并请求 Result 同步。只有在 Worker 观察到执行结束时才报告 Finish；缺少 `done` 不会伪造 Finish，也不会阻塞 Finish。Result 保持最新值的哈希/时间戳语义，没有历史记录。

## 注册 Artifact 与 Link

Deliverable 是显式的：文件只有在 `attach` 后才成为 Artifact，URL 只有在 `link` 后才成为 Link。

```bash
myrlet attach '<task-id>' ./dist/report.pdf
myrlet link '<task-id>' https://example.com/report --title 'Report'
myrlet detach '<task-id>' '<artifact-id>'
myrlet unlink '<task-id>' '<link-id>'
```

- `attach` 的路径相对于 Harness 工作目录。
- Worker 验证并暂存文件，然后上传；Hub 在 Artifact 可下载前验证确切长度和 SHA-256。
- `deliverableOutcome` 为 `confirmed`、`pending`（可重试，包括断开连接期间）或 `rejected`（永久拒绝，本地意图已丢弃）。只有 `confirmed` 时 `hubConfirmed` 才为 true。
- Artifact 随 Task 持久保存，与原始日志归档的保留期无关。Hub 绝不抓取、代理或缓存 Link。

完整模型和 HTTP 行为由 [Deliverable](../../architecture/deliverables.md)和 [Hub API](../../architecture/hub-api.md)定义。原始 stdout 归档由 [Harness 集成 — 原始 Task 归档](../../architecture/harness-integration.md#raw-task-archive)定义。

## 边界

- Harness 不接收 Hub 凭据；所有报告都通过 Worker 控制套接字。
- Myrlet 不为执行提供沙箱。请在 Worker 的预期环境和捕获的 Prompt 内工作。
- 本网站是补充材料。不要把它当作 Prompt 存储或运行时依赖。
- 不要编辑 Myrlet 源代码、Hub 状态或另一个 Task 的目录。

## 权威参考

- [Harness 集成](../../architecture/harness-integration.md)
- [作用域 Prompt 与 Context](../../architecture/context.md)
- [Task 模型](../../architecture/task-model.md)
- [Deliverable](../../architecture/deliverables.md)
- [Worker 协议](../../architecture/worker-protocol.md)
- [CLI 参考](../../../skills/myrlet/references/cli.md)
- [Myrlet Agent Skill](../../../skills/myrlet/SKILL.md)
