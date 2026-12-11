# Harness 设置

**可选的操作指导，不属于 Worker Core 契约。**

完成本清单后，Worker 能启动你选择的 Harness，`myrlet check config` 通过，并且一次真实调用已经产生响应。Myrlet 不安装、配置、更新或认证 Harness；使用哪个可执行文件以及如何获取它，由你和你的 Agent 决定。

适配器契约和启动行为由 [Harness 集成](../../architecture/harness-integration.md)定义；`worker.yaml` 字段结构由 [`worker.yaml`](../../architecture/storage.md#workeryaml)定义。

## Worker 需要什么

1. Worker 可以启动的 Harness 可执行文件：Claude Code（`claude`）、Codex（`codex`）或 Pi（`pi`）。
2. 该可执行文件可通过 Worker 进程的 `PATH` 访问，或在 `worker.yaml` 中给出绝对 `path`。
3. 该 Harness 可用的模型或服务配置。
4. `worker.yaml` 中一个 `kind` 匹配的 `executors` 条目。
5. 成功的 `myrlet check config`。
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

每种 kind 最多出现一次。`process` kind 用于测试、演示和自定义桥接；它不捕获 Activity，也没有 session。

## Harness 在 Task 内做什么

Worker 启动 Harness 后，Harness 只通过 Worker 控制套接字上的执行本地 `myrlet` CLI 与 Myrlet 通信。它从不接收 Hub 凭据，也从不直接与 Hub 通信。

开始时运行一次 `myrlet context <task-id>`，之后所有报告都使用同一个任务 ID。强制的引导流程、三个作用域 Prompt、Progress 与 Result 报告、Deliverable 以及连续性规则由 [Worker Harness 执行（英文）](../worker-harness-execution.md)介绍；具体契约由 [Harness 集成](../../architecture/harness-integration.md)定义。

## 指向原生 Session 存储（可选）

默认情况下，Myrlet 为每个 Task 启动全新的原生 Session，并且只根据 Harness 的 stdout 描述工作，不读取 Harness 的 Session 文件。你可以在 `worker.yaml` 中声明该 Harness 的 Session 根目录，使 Worker 被配置为定位 Task 的 Session 并确认其可读：

```yaml
hub: https://hub.example.invalid
slots: 1
executors:
  - kind: pi
    sessionDir: /srv/pi/agent/sessions
  - kind: codex
    sessionDir: /srv/codex-home/sessions
  - kind: claude
    sessionDir: /srv/claude-config/projects
```

该目录必须是绝对路径、对 Worker 运行用户可读，并指向你已安装 Harness 实际写入的根目录。Myrlet 实测版本（Pi `1.6.0`、Claude Code `2.1.340`、Codex CLI `0.174.0`）的根目录如下：

| Harness | `sessionDir` 根目录 | Worker 定位的文件 |
| --- | --- | --- |
| Pi | `<PI_CODING_AGENT_DIR>/sessions`（默认 `~/.pi/agent/sessions`） | `<cwd>/<timestamp>_<sessionId>.jsonl` |
| Claude Code | `<CLAUDE_CONFIG_DIR>/projects`（默认 `~/.claude/projects`） | `<cwd>/<sessionId>.jsonl` |
| Codex | `<CODEX_HOME>/sessions`（默认 `~/.codex/sessions`） | `YYYY/MM/DD/rollout-<timestamp>-<threadId>.jsonl` |

`sessionDir` 只是**读取定位器，不是存储覆盖**：Myrlet 从不设置 `HOME`、`PI_CODING_AGENT_DIR`、`CLAUDE_CONFIG_DIR`、`CODEX_HOME` 或任何 Harness 参数，也从不写入、重命名、移动或删除 Session 文件。请按各 Harness 自己的受支持方式安装和配置，然后告诉 Worker 该 Harness 已经将会话保存在哪里。

**本版本接受并校验 `sessionDir`，并提供了路径解析器，但 Task 运行路径尚未调用它。** 因此 Task 不会记录 Session 位置或诊断。解析器使用 Worker 从 stdout 观察到的原生 Session ID，在配置的根目录下匹配已验证的文件名，并打开该文件一次以确认读取权限，但不读取任何记录。它是有界的，并且从不跟随符号链接；未完成的搜索不会声称唯一匹配。它从不读取、解析、报告或上传会话内容，不会向 Activity 添加 Session 条目，也不改变 Task 状态。省略 `sessionDir` 时行为完全不变；目录缺失或不可读也从不会影响执行。

对容器化 Worker，把 Harness 写入的同一个目录挂载进去即可。当 Harness 独立写入时，只读挂载就足够：

```yaml
# docker compose，Worker 服务
volumes:
  - /srv/pi/agent:/srv/pi/agent:ro
```

挂载必须对 Worker 的 UID 可读；如果二者共用同一个目录，该 UID 也必须与运行 Harness 的身份一致。暴露 Harness 的整个配置目录同时也把它的凭据暴露给 Worker 用户；在 Harness 允许时尽量只挂载 Session 根目录，共享 UID 的边界见[安全运维](security.md)。Session 的持久化、保留与备份由操作者负责。

限制：仅支持这三种 Harness，且仅限当前 Task 自己的 Session；只做定位和读取权限验证，使用固定的目录条目预算并且不跟随符号链接。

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
- 重启 Worker 后，可执行文件和配置仍保留在预期持久化的位置。

认证、安装方式、软件包来源、模型提供商和凭据存储都是部署选择。本指南有意不规定它们。
