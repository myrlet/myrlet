# Harness 设置

**可选的操作指导，不属于 Worker Core 契约。**

完成本清单后，Worker 能启动你选择的 Harness，`worker check-config` 通过，并且一次真实调用已经产生响应。Myrlet 不安装、配置、更新或认证 Harness；使用哪个可执行文件以及如何获取它，由你和你的 Agent 决定。

适配器契约和启动行为由 [Harness 集成](../../architecture/harness-integration.md)定义；`worker.yaml` 字段结构由 [`worker.yaml`](../../architecture/storage.md#workeryaml)定义。

## Worker 需要什么

1. Worker 可以启动的 Harness 可执行文件：Claude Code（`claude`）、Codex（`codex`）或 Pi（`pi`）。
2. 该可执行文件可通过 Worker 进程的 `PATH` 访问，或在 `worker.yaml` 中给出绝对 `path`。
3. 该 Harness 可用的模型或服务配置。
4. `worker.yaml` 中一个 `kind` 匹配的 `executors` 条目。
5. 成功的 `worker check-config`。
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

把占位 Hub URL 替换为 Worker 的真实 Hub。示例随后符合要求的 `worker.yaml` 结构，并且在具名可执行文件存在后即可运行 `worker check-config`。

每种 kind 最多出现一次。`process` kind 用于测试、演示和自定义桥接；它不捕获 Activity，也没有 session。

## 以 Worker 用户安装 Harness

已发布的 Worker 镜像包含 Node.js 22 和 `npm`，并把 Worker 家目录中的 `~/.local/bin` 放入 `PATH`；镜像不包含 Harness。以 UID `10001`（镜像的用户）把通过 npm 分发的 Harness 安装到持久化家目录，使其在容器重建后仍然存在。Worker 已停止时，在同一个家目录上运行一次性容器：

```bash
docker run --rm --entrypoint sh \
  -v /var/lib/myrlet-worker:/var/lib/myrlet \
  ghcr.io/myrlet/worker:edge \
  -c 'npm install -g --prefix "$HOME/.local" --ignore-scripts @earendil-works/pi-coding-agent@1.4.0'
```

Worker 正在 Compose 中运行时，在容器内执行同一命令：

```bash
docker compose exec worker sh -c \
  'npm install -g --prefix "$HOME/.local" --ignore-scripts @earendil-works/pi-coding-agent@1.4.0'
```

该命令写入 `~/.local/bin/pi`，包本身位于 `~/.local/lib/node_modules/`。由于镜像已经把 `~/.local/bin` 放在 `PATH` 中，Executor 只需在 `executors` 下写 `- kind: pi`；绝对路径 `path: /var/lib/myrlet/.local/bin/pi` 同样可用。Pi 按其自身默认值把配置、认证和 Session 保存在 `~/.pi/agent/`；默认部署中不要设置 `PI_CODING_AGENT_DIR`。以操作者身份配置模型提供商并完成认证。安装、配置和 Session 都持久化在家目录卷中；重复安装命令即可升级。

请以 Worker 用户而不是 root 安装，使文件归启动 Harness 的同一身份所有。使用 npm 分发时，Claude Code 和 Codex 也可以用相同方式安装。其他工具可以由操作者自行放入 `~/.local/bin`；其配置随后会持久化在同一家目录中，无需工具专用挂载。

## Harness 在 Task 内做什么

Worker 启动 Harness 后，Harness 只通过 Worker 控制套接字上的执行本地 `myrlet` CLI 与 Myrlet 通信。它从不接收 Hub 凭据，也从不直接与 Hub 通信。

开始时运行一次 `myrlet context <task-id>`，之后所有报告都使用同一个任务 ID。强制的引导流程、三个作用域 Prompt、Progress 与 Result 报告、Deliverable 以及连续性规则由 [Worker Harness 执行（英文）](../worker-harness-execution.md)介绍；具体契约由 [Harness 集成](../../architecture/harness-integration.md)定义。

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
