# Prompt 与 Role 架构

**读者：** 需要为 Hub、Space、Worker 或一组 Task 配置可复用指令、Role 蓝图与多 Task 工作流的运维人员与 Owner Agent。

Myrlet 把可复用指令保存在少数几个正交的位置。本指南介绍四层 Prompt、每类规则的归属，以及可直接复制使用的项目 Space Prompt、四个功能性 Role 蓝图、可复用命名 SOP 和由 Epic 组织的依赖图模板。

Prompt 的规范模型由[作用域 Prompt 与 Context](../../architecture/context.md#scoped-prompts)定义。Role、Space Chat 与 Space 文档由 [Space 协作、Role 与协调文档](../../architecture/collaboration.md)定义。完整命令语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

## 四层 Prompt

| 层 | Prompt ID | 是否自动捕获 | 用途 |
| --- | --- | --- | --- |
| Hub | `prompt:hub` | 是，每次首次 claim | 全局 Myrlet 使用方式、协作、Progress 与交付行为。 |
| Space | `prompt:space:<space-id>` | 是，适用于该 Space 内的 Task | 项目或领域约定、质量标准与权威参考。 |
| Worker | `prompt:worker:<worker-id>` | 是，适用于该 Worker 的 claim | 主机硬件、工具链、路径、账号与执行约束。 |
| 命名 SOP | `prompt:<key>` | 否，需显式选择 | 可复用流程；由 Owner 显式写入 Task prompt，或由 Role 通过 `promptKey` 引入。 |

Hub Prompt、Space Prompt 与 Worker Prompt 是首次提交的 claim 时快照的三个作用域。命名 SOP 不是第四个 claim 作用域：只有当 Owner 把它写进 Task prompt，或 Role 在 Task prompt 之前组合它时，其文本才会进入 Task。修改任何 Prompt 只影响之后的 claim 或提交，绝不改写已有 Task。参见 [Claim 快照](../../architecture/context.md#claim-snapshot)与[命名 Prompt](../../architecture/context.md#named-prompts)。

## 放置清单

在添加或修改一条规则前，先检查：

1. **作用域测试。** 这条规则适用于 Hub 上的所有 Space（`hub`）、某一台主机或工具链（`worker:<id>`）、某一个项目或领域（`space:<id>`），还是某一种可复用流程（命名 SOP）？把它放进仍能覆盖全部使用场景的最窄层。
2. **跨层零重复。** 每条规则只在其归属层写一次。下层只做特化或补充具体约束，绝不复制上层规则。
3. **Prompt 与 Space 文档的边界。** Prompt 定义如何执行；`doc:space:<id>:memory` 保存长期决策、事实与常驻上下文；`doc:space:<id>:board` 保存当前状态、阻塞项与下一步。Space 文档不会自动注入 Context，需要时再读取。
4. **功能性 Role 卫生。** Role 是静态 Task 蓝图（`create role:<name>`），不是 Worker、模型人格或副本控制器。使用功能性名称（`backend`、`ui`、`reviewer`、`auditor`），最多绑定一个简洁的主 `promptKey`，保持默认值最少，且绝不在 Role 名称中编码模型名。按需加载情境 SOP，不要把全部规则堆进 Role。

## 起步模板：项目 Space

在自有仓库或运维工作区中，每个 Prompt 保留一个源文件即可。一个简单的目录结构如下：

```text
prompts/
├── spaces/
│   └── project.md
├── named/
│   ├── owner.md
│   ├── implementation.md
│   ├── ui-verification.md
│   ├── review.md
│   └── audit.md
└── workers/
    └── <worker-id>.md
```

### 通用 `space:<project>` Prompt

将以下内容保存为 `prompts/spaces/project.md`，并替换示例 Space ID 与项目细节：

```markdown
# Space: project

你正在 `project` Space 中工作。修改共享工作前，先读取 `doc:space:project:memory`
了解长期决策，并读取 `doc:space:project:board` 了解当前状态、阻塞项与下一步。

## 工作约定

- 将改动限制在 Task 范围内，保留无关行为。
- 优先采用满足验收标准的最小清晰改动。
- 运行所改领域相关的检查，并在 Task Result 中准确记录实际执行了哪些检查。
- 在结束 Round 前，把结论、变更路径、revision 或链接、验证证据和未决项写入 `result.md`。
- 如实报告阻塞与部分完成；没有运行过的检查绝不声称已通过。

## 协作

- 常规同伴交接（例如评审请求、批准、要求修改）使用 Space Chat。
- 需要 Owner 或人工拍板的阻塞或选择，使用共享 Inbox 决策请求。
- 同一 Task 跨评审与修复 Round 保持存活；只有确实独立的工作才新建 Task。
- 绝不在 Prompt、Task 文本、Progress、Result 或消息中放置凭据或机密。

## 质量标准

- 遵循项目文档中的架构、约定与验证命令。
- 行为变化应新增或更新测试，并覆盖真实边界。
- 让工作区与记录的交付物处于可继续状态，便于下一 Round 或其他执行者接手。
```

创建 Space（内置的 `general` Space 始终存在）并发布 Prompt：

```bash
myrlet create space:project --name 'Project'
myrlet update prompt:space:project --file prompts/spaces/project.md
```

主机相关规则使用同样的模式发布到 Worker：

```bash
myrlet update prompt:worker:'<worker-id>' --file 'prompts/workers/<worker-id>.md'
```

## 起步模板：Owner Agent 章程（`prompt:owner`）

将以下章程保存为 `prompts/named/owner.md`，按授予 Owner Agent 的权限调整内容。

```markdown
从接收需求到验收，全程负责交付。在授权范围内，自主决定可逆的运营和工程事项并立即执行。

- 用 `myrlet answer` 答复决策请求，用 `myrlet append` 指导进行中的工作，用 `myrlet submit`
  发起新工作。对照验收标准核实成果后，再用 `myrlet close` 收尾。轮换常驻 Task 前先交接未完成的工作。
- 在 Space 的 board 上更新进展和下一步计划，在 memory 中记录长期有效的决策。
- 执行后向维护者抄送简报，概括决策、结果和下一步计划。
- 仅在操作不可逆或会对外部系统产生影响（如部署到生产环境、破坏性删除、变更凭据），
  或现有指引无法解决产品方向分歧且工作因此受阻时，才事先请维护者决策。
```

以 Admin 身份创建或替换该命名 Prompt：

```bash
myrlet update prompt:owner --file prompts/named/owner.md
```

通过 Webhook 驱动或接入外部 Owner Agent 时，在执行前将 `myrlet brief --space <id>` 和 `myrlet show prompt:owner` 的输出一起载入其上下文。

## 起步模板：可复用命名 SOP

命名 SOP 独立于任何 Space 或 Worker，适合被多个 Role 共用，或由 Owner 为单个 Task 显式选用。

### `prompts/named/implementation.md`

```markdown
# 实现 SOP

1. 编辑前先阅读 Task prompt、已接受的规格与相关邻近代码。
2. 说明最小且完整的改动范围，以及证明它所需的检查。
3. 沿用现有风格实现；避免无关重构，以及没有当前调用者的新抽象。
4. 先运行改动面的聚焦检查，再在可用时运行更广的必需检查。
5. 把改动内容、实际命令与结果、当前 revision 或链接及未决项写入 `result.md`。
6. 如果受阻，记录阻塞点与下一个具体动作，不要猜测。
```

### `prompts/named/ui-verification.md`

```markdown
# UI 验证 SOP

1. 修改界面前先阅读验收标准与项目设计规则。
2. 在保留既有导航与布局契约的前提下，实现满足标准的最小交互或视觉改动。
3. 使用真实数据在支持的视口上验证结果，包括键盘访问、焦点以及空态或错误态。
4. 捕获证据（截图或录屏），并记录所用视口、浏览器与数据。
5. 运行项目的 UI 检查，并在 `result.md` 中记录确切命令与结果。
```

### `prompts/named/review.md`

```markdown
# 评审 SOP

1. 只评审 Task 指定的确切 head 或 revision，不评审旧 head。
2. 检查正确性、边界行为、安全、测试以及与项目契约的一致性。
3. 区分阻塞性与非阻塞性意见。每条意见都给出精确的文件与行号或位置。
4. 不要修改被评审的改动，除非 Task 明确授权合并，否则不要合并。
5. 在 `result.md` 中记录结论表、已评审 revision、评审链接与后续项。
6. 通过 Space Chat 发送简洁状态与确切 revision 的交接。
```

### `prompts/named/audit.md`

```markdown
# 审计 SOP

1. 说明审计范围、来源与被审计的 revision 或快照。
2. 直接收集证据；不要把假设或摘要当作发现。
3. 每项发现都报告严重级别、带精确位置的证据、影响与建议的下一步。
4. 除非 Task 明确要求修复，否则保持只读审计。
5. 在 `result.md` 中记录范围、证据、局限与结论。
```

发布命名 SOP：

```bash
myrlet update prompt:implementation --file prompts/named/implementation.md
myrlet update prompt:ui-verification --file prompts/named/ui-verification.md
myrlet update prompt:review --file prompts/named/review.md
myrlet update prompt:audit --file prompts/named/audit.md
```

## 起步模板：四个功能性 Role 蓝图

Role 是静态 Task 蓝图。它通过 `promptKey` 绑定命名 SOP，并提供默认 Space、标签与执行默认值；Hub 只在提交 Task 时解析这些默认值。

| Role | `promptKey` | 默认 Space | 标签 | 结束策略 | 用途 |
| --- | --- | --- | --- | --- | --- |
| `backend` | `implementation` | `project` | `backend` | `manual` | 跨评审 Round 实现并验证限定范围内的后端改动。 |
| `ui` | `ui-verification` | `project` | `ui` | `manual` | 实现并验证用户界面改动，附带视口证据。 |
| `reviewer` | `review` | `project` | `review` | `manual` | 按确切 revision 评审并给出结论，不合并。 |
| `auditor` | `audit` | `project` | `audit` | `auto` | 在不改代码的前提下产出基于证据的发现。 |

创建或替换这些 Role：

```bash
myrlet create role:backend \
  --description 'Implements and verifies scoped backend changes' \
  --prompt-key implementation \
  --space project \
  --tag backend \
  --completion-policy manual

myrlet create role:ui \
  --description 'Implements and verifies user-facing interface changes' \
  --prompt-key ui-verification \
  --space project \
  --tag ui \
  --completion-policy manual

myrlet create role:reviewer \
  --description 'Independently reviews a change at an exact revision' \
  --prompt-key review \
  --space project \
  --tag review \
  --completion-policy manual

myrlet create role:auditor \
  --description 'Produces evidence-based findings without changing code' \
  --prompt-key audit \
  --space project \
  --tag audit \
  --completion-policy auto
```

只有 Hub 已定义某个 capability 时才添加 `--capability <name>`；除非确有路由需求，否则不要设置 `preferredWorkerId`、executor 或 model。Role 本身从不选择 Worker；就绪状态、Slot、capability 与路由共同决定由哪个 Worker 领取 Task。参见 [Role 与可读 Handle](../../architecture/collaboration.md#roles-and-readable-handles)。

一次性评审或审计可在提交时用 `--completion-policy auto` 覆盖 Role 默认值，前提是该 Task 不需要继续下一 Round。

## 快速上手：启动原生依赖图

### 1. 捕获草稿 Epic

草稿 Epic 提供稳定的父 Task ID，但不授权执行。把目标与验收标准写入它的 prompt：

```bash
myrlet --json create task --space project \
  --title 'Epic: ship release 1.2' \
  --prompt 'Coordinate the release. Track scope, acceptance criteria, and links to each child Task. Do not implement child work in this Epic.'
```

记下返回的 Task ID 作为 `<epic-id>`，让 Epic 保持 `draft`。只有当你希望 Worker 同时承担协调执行时，才触发该 Epic。

### 2. 原子提交子 Task

将上一步的草稿 Epic ID 赋给 shell 变量 `epic_id`。使用上面定义的 Role，先离线预览两个子 Task。

```bash
cat > release.yaml <<'YAML'
tasks:
  - clientRef: api
    parentTaskId: "{epic}"
    role: backend
    tags: [api, release]
    title: Implement API
    prompt: Implement and verify the API change in the Epic.
    execution: {completionPolicy: manual}
  - clientRef: audit
    parentTaskId: "{epic}"
    dependsOn: api
    role: auditor
    tags: [release]
    title: Audit API
    prompt: Check the API change against the Epic.
    execution: {completionPolicy: auto}
YAML
myrlet import --file release.yaml --var "epic=$epic_id" --dry-run
```

确认后运行 `myrlet import --file release.yaml --var "epic=$epic_id"`。Hub 在同一事务中提交两个子 Task，Epic 保持草稿状态。Hub 合并 Role 与 Task 的标签，显式的结束策略优先。验收后关闭手动模式的 API Task，等它进入 `finished` 后，审计 Task 才会进入队列。

#### 另一种方式是逐个提交子 Task

提交子 Task 时使用 `--parent-task-id <epic-id>`、Role 与标签。同级依赖必须引用同一父 Task 且同一 Space 的 Task：

```bash
api_id="$(myrlet --json submit --space project --role backend \
  --parent-task-id '<epic-id>' \
  --tag api \
  --title 'Implement the API change' \
  --prompt 'Implement the API change described in the Epic and attach the verification summary.' \
  | jq -er '.id')"

ui_id="$(myrlet --json submit --space project --role ui \
  --parent-task-id '<epic-id>' \
  --tag settings \
  --title 'Update the settings screen' \
  --prompt 'Update the settings screen described in the Epic and attach viewport evidence.' \
  | jq -er '.id')"

myrlet --json submit --space project --role auditor \
  --parent-task-id '<epic-id>' \
  --depends-on "$api_id" \
  --depends-on "$ui_id" \
  --tag audit \
  --title 'Audit release 1.2' \
  --prompt 'Audit both child changes for contract and security risks; report evidence-backed findings.'
```

- `--depends-on <id>` 等待前置 Task 进入 `finished`。
- `--depends-on-idle <id>` 在前置 Task 有持久 idle Round 或 Finish 后释放。
- `manual` 前置 Task 在 Round 结算后仍占用 Slot，验收完成后请关闭它。

不要构建外部轮询循环。Hub 会计算 `held` 与 `queued` 就绪状态，并在条件满足时唤醒符合条件的 Worker。需要阻塞等待时，使用有界前台等待，例如 `myrlet watch "$api_id" "$ui_id" --until settled --timeout 600`。

### 3. 在 `space:general` 中隔离主机运维

内置 `general` Space 向每个已批准 Worker 授予 `collaborate`，而项目 Space 只允许获得显式授权的 Worker 访问。把主机维护、Worker 运维和其他跨项目杂务放入 `space:general`，避免依赖项目授权：

```bash
myrlet --json submit --space general \
  --title 'Clean old build artifacts on the build Worker' \
  --prompt 'Remove stale build artifacts from the build Worker and report free disk space.'
```

如果具体主机很重要，请通过 Worker 的 capability 或软路由偏好选择目标 Worker；项目专属工作仍留在项目 Space。

### 4. 常规交接走 Space Chat，升级走 Inbox

常规同伴交接使用 Space Chat。只有确实想唤醒对方或追加输入时，才提及具体 Task、Role 或 handle：

```bash
myrlet chat post --space project --from-task "$api_id" \
  --message '@role:reviewer [review-requested] https://example.test/pr/42 head abc1234'
```

检查每个接收方的投递回执。`appended` 回执只表示消息被接受，不代表接收方已完成工作。

需要 Owner 或人工处理的决定、阻塞、部分交付或失败使用共享 Inbox：

```bash
myrlet create message --task-id "$api_id" \
  --message '[decision-needed] Which migration window should we use?' \
  --intent decision \
  --choice now='Now' \
  --choice next-window='Next maintenance window'
```

由 Task 发出的 `@owner` 或 `@admin` Space Chat 消息也会进入共享 Inbox。不要把常规同伴沟通放进 Inbox，以免注意力等待失去意义。参见 [Space Chat 与统一消息](../../architecture/collaboration.md#space-chat-and-unified-messages)。

### 5. 常驻 reviewer 最多五轮就轮换

每个 Space 或 reviewer Worker 保留一个常驻 `reviewer` Task，由 Role 创建，并把评审请求发送给 `@role:reviewer`：

```bash
myrlet --json submit --space project --role reviewer \
  --tag review \
  --title 'Standing reviewer' \
  --prompt 'Review changes handed off through Space Chat at the exact revision named. Record the verdict in result.md; do not merge.'
```

继续使用前先检查它的 Round 数：

```bash
myrlet rounds '<reviewer-id>'
```

当常驻 reviewer 达到五轮时，在完成当前评审后关闭它，并从同一个 Role 提交一个新的 reviewer Task。最多五轮就轮换可以避免上下文与缓存读取成本无限增长，同时保留相同的 SOP 与路由默认值。如果 reviewer 已空闲且评审完成，`myrlet close '<reviewer-id>'` 会排空并结束它。

## 验证配置

确认 Space、Prompt 与 Role 已存在，并读取当前项目文档：

```bash
myrlet list spaces
myrlet list prompts
myrlet list roles
myrlet show prompt:space:project
myrlet show doc:space:project:memory
myrlet show doc:space:project:board
```

确认 Prompt 文本与 Role 定义无误后，从一个 Role 提交一个小型测试 Task，确认它进入 `queued`、被领取并产出 Result。首次 claim 会快照 Hub、Space 与 Worker Prompt，之后的修改只对新的 claim 可见。

## 相关指南

- [Hub 与 Worker 管理](hub-worker-management.md)介绍 Space 授权、Prompt 管理与命名 Prompt。
- [任务工作流](tasks.md)介绍草稿、依赖、bundle、Round 与实时控制。
- [Owner Agent 指南](agent-integration.md)介绍 watch 循环、评审交接与 Inbox 决策。
- [Worker Harness 执行](worker-harness-execution.md)介绍 Harness 侧读取 Context、上报 Progress 与 Result 的流程。
