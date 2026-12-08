# 快速开始

Myrlet 是自托管、CLI 优先的 Task Broker。一个 Hub 持有 Task 记录；你控制的机器上已登记的 Worker 领取就绪的 Task，在一个全新的原生 Session 中启动所配置的编码 Harness（Claude Code、Codex 或 Pi），并把 Progress、Markdown Result、Deliverable 和 Activity 回报给 Hub。日常使用时，你把自己的编码 Harness 当作 Owner Agent 来对话——把多轮规划和上下文留在那里，由它通过无界面的 `myrlet` CLI 驱动 Hub——并把内置 Web UI 当作可视化集群监控器和 Admin 控制台。Owner Agent 或操作者决定工作的含义；Hub 从不宣布成功或失败。

本指南构建一个本地 Hub、配对并批准一个 Worker，然后提交第一个 Task。容器、TLS 和多主机部署请继续阅读[部署](deployment.md)。完整命令面见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

选择启动方式：

- **从源码开始** —— 按本页操作。
- **使用容器** —— 参见[部署](deployment.md)。
- **借助 Agent** —— 把[仓库](https://github.com/myrlet/myrlet)和本指南交给它，让它搭建 Myrlet。

## 前置条件

- Git、稳定的 Rust、Node.js 22 及 npm、`curl` 和 `jq`。
- 回环地址上的 `4140` 端口可用。
- 在 Hub 主机上具有操作系统管理员权限，用于首次 Admin 引导。Hub Local Root 只接受本地管理员身份（UID 0），因此下面的 `myrlet … --local` 命令需要 `sudo`。
- 为本演练准备一个隔离的 VM 或容器。本地示例在同一台机器上运行 Hub 和 Worker，而 Myrlet 启动 Harness 时没有自己的沙箱。请确认所选 Harness 能在 Worker 账户下工作；参见 [Harness 设置](harness-setup.md)。

本演练使用**两个数据根**：Hub 与 Worker 共用一个（`$HOME/.local/share/myrlet`），Admin CLI 凭据则放在其外部的独立操作者根（`$HOME/.local/share/myrlet-operator`）。绝不要把 Admin 凭据存放在 Hub/Worker 根中：由该 Worker 启动的 Harness 以同一个操作系统身份运行，能读取该身份可读的每个文件。在同一台主机上，两个根能让凭据避开 Worker 目录树，但这只是**路径隔离，不是隔离**；对于任何不可信内容，请按[部署](deployment.md#1a-引导第一个-admin)所述，在另一台可信机器上运行操作者 CLI。

## 1. 构建二进制与 Web UI

Hub 在编译时嵌入浏览器应用，下面每条命令都运行 release 二进制。在仓库根目录执行：

```bash
npm --prefix apps/web ci
npm --prefix apps/web run build
cargo build --release -p myrlet-hub -p myrlet-worker-daemon -p myrlet-cli

export REPO="$PWD"        # absolute repository path; re-export it in every new terminal
```

二进制位于 `$REPO/target/release/`：`hub`、`worker` 和 `myrlet`。使用绝对路径可以避免依赖管理员 shell 可能没有的 `PATH` 条目。下面的每条命令都在自己的终端中运行，如果 shell 是新的，请在那里重新设置 `REPO`（或粘贴绝对路径）。完整的贡献者检查序列见[开发验证](../../contributing/verification.md#local-checks)。

## 2. 启动 Hub（终端 1）

在 Git 检出之外的本地文件系统上使用绝对路径设置 `MYRLET_HOME`。启动时会拒绝仓库内的根目录，布局由[存储、配置与运行时状态](../../architecture/storage.md#data-root-myrlet_home)定义。

```bash
export MYRLET_HOME="$HOME/.local/share/myrlet"

"$REPO/target/release/hub"
```

Hub 启动时没有 Admin 凭据。`MYRLET_ADMIN_TOKEN` 不是 Hub 必需（也不会被读取）的；Admin 访问权限从 Hub 主机上配置。让 Hub 保持运行。

## 3. 引导第一个 Admin（终端 2 和 3）

打开第二个终端（终端 2），以将持有 Admin 凭据的操作者身份登录；再打开第三个终端（终端 3）用于 Hub 主机管理员；稍后再打开第四个终端（终端 4）用于 Worker。`myrlet login` 会轮询直到其请求获批，因此批准操作必须在另一个终端中运行。

在终端 2 中检查存活状态：

```bash
curl --fail-with-body http://127.0.0.1:4140/v1/health
```

在终端 2 中，设置操作者根和 Hub URL，然后启动 Device Authorization。它会打印 Request ID 并持续轮询；让它保持运行。

```bash
export REPO="$HOME/path/to/myrlet"                        # same repository path as step 1
export MYRLET_HOME="$HOME/.local/share/myrlet-operator"   # separate from the Hub/Worker root
export MYRLET_HUB_URL='http://127.0.0.1:4140'             # keep exported for later commands
export HUB_HOME="$HOME/.local/share/myrlet"               # the Hub/Worker root from step 2
install -d -m 0700 "$MYRLET_HOME"                         # login fails if the root is absent

"$REPO/target/release/myrlet" login
```

在终端 3 中，通过 Local Root 批准该请求。Local Root 是作用于 **Hub 的** `$MYRLET_HOME/hub/admin.sock` 的本地操作系统能力；它只接受操作系统管理员身份（macOS/Linux 上的 UID 0），因此要以 root 身份、针对 Hub 根（而不是操作者根）运行：

```bash
export REPO="$HOME/path/to/myrlet"     # same repository path as step 1
export HUB_HOME="$HOME/.local/share/myrlet"

sudo env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" approve device:<request-id> --local

# Create the Web Admin Token for browser access (shown once):
sudo env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" create web-token --local
```

终端 2 停止轮询，并把新凭据保存到 `$HOME/.local/share/myrlet-operator/credentials.json`（`0600`），该凭据绑定到 Hub 的 `hubId` 和来源。如果 `sudo` 无法执行仓库路径，请把三个二进制复制到 root 可读的目录并使用该路径。

打开 `http://127.0.0.1:4140` 使用内置 Web UI，用该 Web Admin Token 登录。Web UI 是只读的 Task 监控器加操作者控制台（Worker、capability、作用域 Prompt、Security & Trust 和设备批准）；Task 提交与协调仍保留在 `myrlet` 上。浏览器只把 token 存在持久化的 HttpOnly cookie 中。以后要给另一台机器授予 Admin 访问权限，请在那台机器上运行 `myrlet login`，并用 `myrlet approve device:<request-id>` 批准其请求。

## 4. 配对并启动 Worker（终端 2 和 4）

登记码是 Admin 操作，因此终端 2 继续使用操作者根和 Hub URL。Worker 本身使用共享的 Hub/Worker 根：

```bash
# Terminal 2 (operator): issue a one-time code
code="$("$REPO/target/release/myrlet" --json enroll | jq -er '.enrollmentCode')"

# Terminal 2 (operator): redeem it into the Hub/Worker root
printf '%s\n' "$code" | env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/worker" pair --hub-url "$MYRLET_HUB_URL"
```

创建 `$HUB_HOME/worker/worker.yaml`，其 Worker 级结构由 [`worker.yaml`](../../architecture/storage.md#workeryaml) 定义：

```yaml
hub: http://127.0.0.1:4140
slots: 2
executors:
  - kind: claude
```

Hub 默认启用 Worker 批准门禁，因此刚配对的 Worker 处于 `pending`，在 Admin 批准前不领取任何工作。验证该文件，在操作者上下文中批准 Worker，然后启动它。Worker 只读取自己的凭据，绝不读取 Admin 凭据：

```bash
# Terminal 2 (operator): approve the pending Worker
worker_id="$(jq -er '.workerId' "$HUB_HOME/worker/credentials.json")"
"$REPO/target/release/myrlet" --json approve "worker:$worker_id"

# Terminal 4 (Hub host, after the Hub is running): validate and start the Worker
export MYRLET_HOME="$HOME/.local/share/myrlet"
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
"$REPO/target/release/worker" check-config

# The Hub shares this data root, so the Worker needs the explicit acknowledgement.
export MYRLET_WORKER_EXECUTION_BOUNDARY=shared
"$REPO/target/release/worker"
```

本演练有意把 Hub 与 Worker 放在同一个数据根上，Myrlet 将此视为可信的共享主机部署，而不是隔离边界。`shared` 只表示确认该风险。对于不可信的 Harness，请让 Worker 运行在具有自己 `MYRLET_HOME` 的独立 VM 或主机上；这样无需任何设置。参见[安全运维 — 让 Hub 与 Worker 使用独立的数据根](security.md#让-hub-与-worker-使用独立的数据根)。

Hub 依据 Worker 在 `worker.hello` 中报告的清单进行调度；没有单独的配置应用步骤。之后对 `worker.yaml` 的调度变更会让 Worker 重新连接并立即应用新清单。参见[调度变更重载](../../architecture/worker-protocol.md#scheduling-change-reload)。

## 5. 提交并观察 Task（终端 2）

提交是 Admin 或 owner 操作，因此它在操作者上下文中运行，而不是在 Hub/Worker 根中：

```bash
export REPO="$HOME/path/to/myrlet"                      # same repository path as step 1
export MYRLET_HOME="$HOME/.local/share/myrlet-operator" # the operator root from step 3
export MYRLET_HUB_URL='http://127.0.0.1:4140'

"$REPO/target/release/myrlet" submit \
  --idempotency-key local-task-1 \
  --title 'Verify local Worker' \
  --prompt 'Run the configured Executor'

"$REPO/target/release/myrlet" --json list tasks
"$REPO/target/release/myrlet" show '<task-id>'
"$REPO/target/release/myrlet" watch
```

提交即授权执行。没有前置依赖时，Task 变为 `queued`，Hub 唤醒一个符合条件的 Worker，该 Worker 为一个空闲 Slot 领取它。`draft` 是例外：`myrlet create task --title …` 捕获它但不授权执行，只有 `myrlet trigger <task-id>` 才会释放它。六个状态及其就绪规则由 [Task 模型](../../architecture/task-model.md#lifecycle)定义。`finished` 表示处理已结束，并不是成功或失败的判定。

Harness 可以把执行步骤发布到 Task 目录中的 `progress.json`，把 Markdown 报告发布到 `result.md`。Worker 会把两者同步到 Hub，即使 Worker 之后断开连接，`myrlet show <task-id>` 也会列出步骤和最新的 Result。具体文件规则由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)定义。

## 后续步骤

- [部署](deployment.md)介绍已发布镜像、容器、TLS 和多主机安装。
- [Hub 与 Worker 管理](hub-worker-management.md)介绍批准、权限层级、capability、Space 和作用域 Prompt。
- [Task 工作流](tasks.md)介绍依赖、编辑、飞行中的 `append`、取消、后续 Task、重试和 bundle。
- [Owner Agent 集成](agent-integration.md)展示你的编码 Harness 如何通过 `myrlet` 协调和评估跨主机工作。
- [运维](operations.md)介绍监控、drain、关闭和故障排查。
