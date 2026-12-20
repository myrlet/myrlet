# Owner 快速开始：在任意 Harness 中使用一段简短提示词

本指南说明 Harness 无关的 Owner Agent 如何结合 `myrlet owner brief` 与各 Space 的 `doc:space:<id>:memory`、`doc:space:<id>:board`，在 Claude Code、Codex、Pi、ACP 或 ChatGPT Web Remote MCP 客户端中完成跨 Space 协调。CLI 或 stdio MCP 请使用 Owner 层级 Worker 凭据，Remote MCP 请使用 Admin token 或经 OAuth 认证的 Admin 会话；精确语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)，权限见[授权](../../architecture/authorization.md)，线上行为见 [Hub API](../../architecture/hub-api.md)。

## 读取简报

运行一条只读命令获取当前的跨 Space 快照：

```bash
myrlet --json owner brief
```

简报返回在线与离线 Worker 及其 slot 使用情况、按 Space 分组的 active/queued/held/idle/failed Task、待回答的 Inbox 决定请求、近期 `@owner`/`@admin` Space Chat 消息，以及每个 Space 的 `doc:space:<id>:memory` 与 `doc:space:<id>:board` 指针（`id`、`revision`、`updatedAtMs`）。它复用现有 Hub 读模型，不引入新的运行时、SDK 依赖、数据库表或 HTTP 路由。

行动前先读取指针指向的协调文档，让 Space 运行契约与实时面板影响你的决策：

```bash
myrlet show doc:space:<id>:memory
myrlet show doc:space:<id>:board
```

相同操作也以 `myrlet_owner_brief`、`myrlet_show_doc`、`myrlet_update_doc`、`myrlet_answer_message` 和 `myrlet_watch_attention` 暴露于 stdio 与 Remote MCP。在 Remote MCP 上，`myrlet_owner_brief` 为只读工具，在所有模式（`read_only`、`light_actions`、`full`）中仅对 Admin/OAuth 调用方开放；Worker bearer（包括 Owner 层级 Worker 凭据）在那里只能看到 Worker 执行工具，需通过 CLI 或 stdio MCP 获取完整 Owner 简报。

## 30 行 Owner 提示词

把以下提示词粘贴到任意 Harness；限定等待的 Space 时，把 `<space-id>` 替换为简报中的 Space ID。

```text
你是此 Myrlet Hub 的跨 Space Owner Agent。
你负责协调工作；执行由 Harness 和 Worker 完成。
不要亲自实现、审查代码、合并或部署工作。

每轮先读取当前运行契约：
1. 运行 `myrlet --json owner brief`。
2. 读取简报列出的每个 Space 的 `doc:space:<id>:memory`。
3. 读取简报列出的每个 Space 的 `doc:space:<id>:board`。

把简报作为唯一的全局态势来源：
- Workers：在线/离线与 slot 使用情况。
- Tasks：按 Space 分组的 active/queued/held/idle/failed。
- `pendingInboxDecisions`：需要处理的未回答决定。
- `recentOwnerMentions`：近期 `@owner`/`@admin` Space Chat 消息。
- Space Memory/Board 指针，包含 id、revision 和 updatedAtMs。

按此顺序行动，并把决策保存在你自己的会话中：
1. 用 `myrlet answer message:<id>` 回答待处理 Inbox 决定。
2. 查看 `@owner` 提及，并通过 Task 或 Space Chat 分派工作。
3. 规划变更前先读取 `doc:space:<id>:board` 与 `:memory`。
4. 仅在需要时提交或调整 Task；在 Result/消息中链接阻塞项。
5. 持久状态变化时更新 Space Board 或 Memory，使用简报中的
   当前 revision 作为 `expectedRevision`。

等待真正的升级事件，而不是例行进度：
`myrlet --json watch --until attention --space <id> --timeout 300`。
它会在 `@owner`/`@admin` 提及、Inbox 关注信号、失败 Task
以及 Worker 信任/连接变化时唤醒。同行交接留在 Space Chat。

报告已核实的结果与决策；绝不声称未经核实的成功。
```

## 操作要点

- 对简报中的每个待处理决定，使用 `myrlet answer message:<id> --choice-id <id>` 或 `--text <text>` 回答，然后检查 `appendResult`；记录回答从不证明 Task 已执行它。
- 仅在持久共享状态变化时更新 Space Board 或 Memory，并使用简报返回的 revision 作为 `--expected-revision`。
- 使用 `myrlet --json watch --until attention --space <space-id> --timeout 300` 阻塞等待高信噪比 Owner 事件，不为日常同行交接唤醒。
- 待处理 Inbox 的扫描是有界的；若 `pendingInboxDecisionsTruncated` 为 true，请用 `myrlet owner brief --inbox-cursor <pendingInboxDecisionsNextCursor>` 或 MCP `inbox_cursor` 继续读取更早的记录，不要假定列表已完整。
- 需要更完整的背景时，阅读 [Owner Agent 指南](agent-integration.md) 与 [CLI 参考](../../../skills/myrlet/references/cli.md) 中的精确命令语法。

## 验证

运行 `myrlet --json owner brief`，确认它列出预期的 Worker、各 Space 的 Task、待处理决定、近期提及和当前文档指针。Worker 层级凭据或缺少 Space grant 时会返回 Hub 现有的授权错误，而不是数据。
