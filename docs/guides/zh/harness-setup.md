# 如何让 Myrlet Worker 运行 Claude Code 或 Codex？

为 Worker 账户安装并认证 `claude` 或 `codex`，在 `worker.yaml` 中添加对应的执行器，通过 Worker 的 `PATH` 或绝对路径指定可执行文件。运行 `myrlet check config`，再实际调用一次，确认能收到响应。

**可选的操作指导，不属于 Worker Core 契约。** Myrlet 不安装、配置、更新或认证 Harness；使用哪个可执行文件以及如何获取它，由你和你的 Agent 决定。

适配器契约和启动行为由 [Harness 集成](../../architecture/harness-integration.md)定义；`worker.yaml` 字段结构由 [`worker.yaml`](../../architecture/storage.md#workeryaml)定义。

## Worker 必须能启动哪个 CLI？

1. Worker 可以启动的 Harness 可执行文件：Claude Code（`claude`）、Codex（`codex`）、Pi（`pi`）或 ACP 兼容 Agent（例如 `dsh --profile acp` 或 `opencode acp`）。
2. 该可执行文件可通过 Worker 进程的 `PATH` 访问，或在 `worker.yaml` 中给出绝对 `path`。
3. 该 Harness 可用的模型或服务配置。
4. `worker.yaml` 中一个 `kind` 匹配的 `executors` 条目。
5. 成功的 `myrlet check config`（它还会校验每个已配置 Executor 的可执行文件存在、是普通文件且具备可执行权限）。
6. 从 Worker 环境发起一次真实调用，并返回 Harness 自己的输出。

只配置你打算使用的 Harness 类型。Worker 可以暴露受支持 Executor 类型的任意非空子集。第一个配置的 Executor 是默认值。

Executor 还可以声明 `models`：一个参考性的原生 CLI 模型字符串列表，任务提交者可以从中选择。该列表由操作者维护；Myrlet 从不探测、安装或验证它，未提供或为空时使用 Harness 默认值，任务仍可请求任意值。参见 [`worker.yaml`](../../architecture/storage.md#workeryaml)。

示例 `worker.yaml`：

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: claude
    path: /usr/local/bin/claude
    models: [claude-sonnet-5-5, claude-opus-5-5]
  - kind: codex
    models: [gpt-5-codex]
```

把占位 Hub URL 替换为 Worker 的真实 Hub。示例随后符合要求的 `worker.yaml` 结构，并且在具名可执行文件存在后即可运行 `myrlet check config`。

每种非 ACP kind 最多出现一次；`acp` 可以带唯一 `name` 别名出现多次。`process` kind 用于测试、演示和自定义桥接；它不捕获 Activity，也没有 session。

### ACP Agent

`kind: acp` 通过 stdio JSON-RPC 2.0 运行任意 Agent Client Protocol Agent。用 `path` 给出可执行文件，用 `args` 给出调用参数；省略 `path` 时会从 `PATH` 解析 `acp`。一个 Worker 可以在同一份 `worker.yaml` 中配置多个具名 `kind: acp` 实例：为每个实例给出唯一的小写 `name`（`[a-z0-9][a-z0-9-]*`，最多 32 字符）。单个无名条目仍然有效并保持向后兼容。

Myrlet 的 ACP 客户端不会进行交互式审批：按设计，它会取消所有 Agent 发起的 `session/request_permission`（并拒绝文件系统与终端请求），因为没有交互用户。在 Myrlet 中使用每个 Harness 前，必须将其配置为非交互、无人值守执行。

**安全警告：** 下面的非交互设置会主动移除或弱化 Harness 自身的审批提示：`DSH_PERMISSION_MODE=danger-full-access`、`GOOSE_MODE=auto`、Kimi 的 `yolo` 以及 Claude 的权限绕过都允许无人值守的工具执行。`IS_SANDBOX=1` 只是让 Claude CLI 在以 root 运行时可以使用非交互绕过，它**不会**创建沙箱。这也不会放宽 Myrlet 的不受限启动模型：请在隔离的容器或 VM 中以专用非 root 操作系统账户运行 Worker，并让凭据远离 Task 环境。

`worker.yaml` 没有环境变量映射，且拒绝未知键。Worker 会把自身环境继承给启动的 Harness。优先把 `path` 指向一个小包装脚本，只为该 Harness 导出所需的绕过变量后 `exec` 真实程序，而不是在 Worker 服务环境中全局设置这些变量。以下示例只展示最小 Executor 配置；请按实际安装位置调整路径，并保留你自己的 `hub` 等 Worker 设置。

在同一 Worker 上挂载 DeepSeek Harness（`dsh --profile acp`）与 OpenCode（`opencode acp`）：

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    name: dsh
    path: /usr/local/bin/dsh
    args: ["--profile", "acp"]
    models: [deepseek-chat]
  - kind: acp
    name: opencode
    path: /usr/local/bin/opencode
    args: ["acp"]
    models: [anthropic/claude-sonnet-4]
```

Task 通过软偏好 `preferredExecutorName`（精确匹配 `name`）或在实例的参考性 `models` 列表中精确匹配 `preferredModel` 来选择同类 ACP 实例；否则按声明顺序选择。Task 的 `preferredModel` 始终通过 `session/set_model` 原样传给选中的 Agent；省略则使用 Agent 默认模型。

以下每个条目都是最小单 ACP 配置；要在同一 Worker 上挂载多个 ACP Agent，请为每个条目添加唯一 `name`。

#### OpenCode（`opencode acp`）

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/opencode
    args: ["acp"]
```

验证过的 OpenCode 配置不需要 Myrlet 额外提供权限环境变量；如果你的 OpenCode 安装会请求审批，请配置 OpenCode 自身的权限策略。

#### DeepSeek 官方 dsh（`dsh --profile acp`）

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/dsh
    args: ["--profile", "acp"]
```

在 Worker 服务环境中设置 `DSH_PERMISSION_MODE=danger-full-access`。

#### Goose（`goose acp`）

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/goose
    args: ["acp"]
```

在 Worker 服务环境中设置 `GOOSE_MODE=auto`。

#### Kimi Code CLI（`kimi acp`）

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/kimi
    args: ["acp"]
```

在 Kimi Code CLI 自身配置（不是 `worker.yaml`）中设置 `default_permission_mode = "yolo"`。

#### Codex ACP（`@agentclientprotocol/codex-acp`）

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/codex-acp
```

安装并使用 `@agentclientprotocol/codex-acp`；`@zed-industries/codex-acp` 已弃用。验证过的配置不需要 Myrlet 额外提供权限环境变量；如果 Codex 自身配置会请求审批，请将其配置为非交互执行。

#### Claude Agent ACP（`@agentclientprotocol/claude-agent-acp`）

```yaml
hub: https://hub.example.invalid
slots: 2
executors:
  - kind: acp
    path: /usr/local/bin/claude-agent-acp
```

安装并使用 `@agentclientprotocol/claude-agent-acp`；`@zed-industries/claude-code-acp` 已弃用。以 root 运行时，还需在 Worker 服务环境中设置 `IS_SANDBOX=1`，以允许 Claude CLI 非交互执行。

ACP 支持空闲时的 `append`、通过 `session/cancel` 实现的 `pause` 以及 `manual` 结束策略。运行中的 `append` 返回 `unsupported`，因为 ACP 没有 Steer 操作。完整生命周期参见 [Harness 集成](../../architecture/harness-integration.md#interactive-execution)。

## Harness 在 Task 内做什么

托管 Harness 通常通过执行本地 `myrlet` CLI 和 Worker 套接字上报。Worker 不注入凭据。通过 CLI 调用普通 Hub 命令时使用启动它的 Worker 所绑定的凭据及实际层级；参见 [CLI 路径](../../architecture/platform.md#execution-local-cli-commands)。

开始时运行一次 `myrlet context <task-id>`，之后所有报告都使用同一个任务 ID。强制的引导流程、三个作用域 Prompt、每轮 Progress、Task 级 Result、Artifact 与 Link，以及连续性规则由 [Worker Harness 执行](worker-harness-execution.md)介绍；具体契约由 [Harness 集成](../../architecture/harness-integration.md)定义。

任务会跨 Round 持续存活，因此 Harness 应把空闲边界之后收到的每条授权输入视为同一原生 Session 中的下一个 Round。它应跨 Round 维护一份 Task 级 `result.md`，并把 Progress 写入当前 Round 目录（`rounds/<number>/progress.json`）。它不自行编号或结束 Round、也不自行 Finish；Worker 根据实际串行化执行推导这些边界。

## 在 Worker 环境中运行

Harness 必须在运行 Worker 的同一操作系统账户以及同一容器或 VM 下安装并认证。Myrlet 以一种不受限的模式启动它，因此 Worker 本身必须在外部隔离；参见[安全运维](security.md)和[授权 — 非侵入式 Harness 边界](../../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox)。

## 建议的设置提示

把以下内容发送给 Worker 机器上的 Agent，并按环境调整目标：

```text
为这个 Worker 准备一个 Myrlet 支持的 Harness。

首先检查 Worker 运行时、它的 PATH 和当前的 worker.yaml。确定哪些已经安装并可用。仅在需要时安装或配置所选 Harness，并让凭据远离仓库、Task prompt 和日志。

完成后：
1. 告诉我每个已配置 Harness 的可执行文件路径。
2. 展示我应该添加到 worker.yaml 的确切 executor 条目。
3. 运行 `myrlet check config`。
4. 通过该 Harness 发起一次真实调用。
5. 报告已验证的内容以及仍然不可用的部分。

不要修改 Myrlet 源代码，也不要把 Harness 安装视为 Worker Core 的一部分。
```

## 验证清单

- Worker 运行时找到的命令就是预期的可执行文件。
- `worker.yaml` 命名了受支持的 `kind`，并在需要时给出可执行文件的 `path`。
- `myrlet check config` 成功，且不暴露凭据。
- 所选 Harness 能从 Worker 环境产生一次真实响应。
- 设为 `completionPolicy: manual` 的任务在 Round 结算后（`idle`）仍可继续使用该 Harness，进一步的授权 `append` 会在同一原生 Session 中运行下一个 Round。
- 重启 Worker 后，可执行文件和配置仍保留在预期持久化的位置。重启后的 Worker 无法恢复已失去的原生控制通道；无法证明可达的任务会报告 `controlAvailable: false`。

认证、安装方式、软件包来源、模型提供商和凭据存储都是部署选择。本指南有意不规定它们。
