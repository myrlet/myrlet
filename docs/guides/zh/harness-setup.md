# Harness 设置

**可选的操作指导，不属于 Worker Core 契约。** Myrlet 不安装、配置、更新或认证 Harness。用户及其 Agent 决定使用哪个可执行文件以及如何获取它。

当你希望某个 Harness 可供 Worker 使用时，请使用本清单。适配器契约和启动行为由 [Harness 集成](../../architecture/harness-integration.md)定义；`worker.yaml` 字段结构由 [`worker.yaml`](../../architecture/storage.md#workeryaml)定义。

## Worker 需要什么

1. Worker 可以启动的 Harness 可执行文件：Claude Code（`claude`）、Codex（`codex`）或 Pi（`pi`）。
2. 该可执行文件可通过 Worker 进程的 `PATH` 访问，或在 `worker.yaml` 中给出绝对 `path`。
3. 该 Harness 可用的模型或服务配置。
4. `worker.yaml` 中一个 `kind` 匹配的 `executors` 条目。
5. 成功的 `worker check-config`。
6. 从 Worker 环境发起一次真实调用，并返回 Harness 自己的输出。

只配置你打算使用的 Harness 类型。Worker 可以暴露受支持 Executor 类型的任意非空子集。第一个配置的 Executor 是默认值。

Executor 还可以声明 `models`：一个参考性的原生 CLI 模型字符串列表，Task 提交者可以从中选择。该列表由操作者维护；Myrlet 从不探测、安装或验证它，未提供或为空时使用 Harness 默认值，Task 仍可请求任意值。参见 [`worker.yaml`](../../architecture/storage.md#workeryaml)。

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

把占位 Hub URL 替换为 Worker 的真实 Hub。示例随后符合要求的 `worker.yaml` 结构，并且在具名可执行文件存在后即可运行 `worker check-config`。

每种 kind 最多出现一次。`process` kind 用于测试、演示和自定义桥接；它不捕获 Activity，也没有 session。

## Harness 在 Task 内做什么

Worker 启动 Harness 后，Harness 通过 Worker 控制套接字上的执行本地 `myrlet` CLI 进行报告；它从不接收 Hub 凭据，也从不直接与 Hub 通信。每个 Task 开始时先运行一次 `myrlet context <task-id>`；其他每条命令都使用启动提示中的同一个 Task ID。确切标志和回复语义由 [CLI 参考](../../../skills/myrlet/references/cli.md)定义；报告契约由 [Harness 集成](../../architecture/harness-integration.md)定义。

```bash
myrlet context '<task-id>'                      # the complete Hub/Space/Worker/Task Context, read once
myrlet progress '<task-id>'                     # after each complete progress.json write
myrlet result '<task-id>'                       # reconcile the Hub Result copy now
myrlet result '<task-id>' --check               # advisory Markdown feedback
myrlet result '<task-id>' --status              # compare the local and Hub Result copies
myrlet attach '<task-id>' ./dist/report.pdf
myrlet link '<task-id>' https://example.com/report
myrlet done '<task-id>'                         # signals work finished; requests Result reconciliation
```

- **Context** 是一次调用取得的完整 claim 捕获输入：`# Hub`、`# Space`、`# Worker` 和 `# Task` Markdown 小节，包含三个可复用 Prompt 文本、Task 的原始分配，以及路径等 Worker 所有的执行事实。它读取本地快照，在 Hub 不可达时也能工作，并且从不分页。参见[作用域 Prompt 与 Context — Context](../../architecture/context.md#context)。
- **Progress** 是写入 `progress.json` 的一份完整 JSON 计划；Worker 验证它并同步最新快照。Progress 绝不改变 Task 状态。
- **Result** 是写入 `result.md` 的最新 Markdown；Worker 是唯一读取并同步它的组件。`done` 表示 Harness 已完成工作并请求 Result 同步；只有在 Worker 观察到执行结束时才报告 Finish。缺少 `done` 不会阻塞 Finish。
- **Deliverable** 是显式的：文件只有在 `attach` 后才成为 Artifact，URL 只有在 `link` 后才成为 Link。Worker 暂存文件并上传；Hub 在允许下载前验证长度和 SHA-256。由于每个 Task 都在自己的每 Task 目录中启动全新的原生 Session，请把具体结论和路径记录到 `result.md`，并用 `attach` 注册可复用文件，而不是依赖本地 Session 状态。
- 本地回执和 Hub 确认是两个不同事实；打印出的本地回执不能证明 Hub 已存储该值。只有已确认的写入才会令 `hubConfirmed` 为 true。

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
3. 运行 worker check-config。
4. 通过该 Harness 发起一次真实调用。
5. 报告已验证的内容以及仍然不可用的部分。

不要修改 Myrlet 源代码，也不要把 Harness 安装视为 Worker Core 的一部分。
```

## 验证清单

- Worker 运行时找到的命令就是预期的可执行文件。
- `worker.yaml` 命名了受支持的 `kind`，并在需要时给出可执行文件的 `path`。
- `worker check-config` 成功，且不暴露凭据。
- 所选 Harness 能从 Worker 环境产生一次真实响应。
- 重启 Worker 后，可执行文件和配置仍保留在预期持久化的位置。

认证、安装方式、软件包来源、模型提供商和凭据存储都是部署选择。本指南有意不规定它们。
