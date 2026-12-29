# 快速开始

本指南带你从源码检出走到第一个在自有 Worker 上运行的任务。你会构建二进制与 Web UI、启动 Hub、创建第一个 Admin、配对并批准一个 Worker，然后提交一个任务。完成后，你可以在 CLI 和 Web UI 中看到该任务，Worker 也已准备好承接更多工作。

下面会用到这些概念：**Hub** 保存任务并协调 Worker；**Worker** 是一台已登记的机器，每个 Slot 同时运行一个任务；**Harness** 是 Worker 为任务启动的编码智能体（Claude Code、Codex、Pi 或 ACP 兼容 Agent）；**Owner Agent** 是你平时使用的编码智能体，通过 `myrlet` CLI 驱动 Myrlet。Hub 只记录发生的事实，不判断工作是否成功；成功与否由你或你的 Owner Agent 判断。

容器、TLS 和多主机部署请继续阅读[部署](deployment.md)。完整的命令语法见 [CLI 参考](../../../skills/myrlet/references/cli.md)。

选择启动方式：

- **从源码开始** —— 按本页操作。
- **使用容器** —— 参见[部署](deployment.md)。
- **借助 Agent** —— 把[仓库](https://github.com/myrlet/myrlet)和本指南交给它，让它搭建 Myrlet。

## 前置条件

- Git、稳定的 Rust、Node.js 22 及 npm、`curl` 和 `jq`。
- 回环地址上的 `4140` 端口可用。
- 在 Hub 主机上具有操作系统管理员权限，用于首次 Admin 引导。Hub Local Root 只接受本地管理员身份（UID 0），因此下面的 `myrlet … --local` 命令需要 `sudo`。
- 为本演练准备一个隔离的 VM 或容器。本地示例在同一台机器上运行 Hub 和 Worker，而 Myrlet 启动 Harness 时没有自己的沙箱。请确认所选 Harness 能在 Worker 账户下工作；参见 [Harness 设置](harness-setup.md)。

本演练使用**两个数据根**：Hub 与 Worker 共用一个（`$HOME/.local/share/myrlet`），Admin CLI 凭据放在其外部的独立操作者根（`$HOME/.local/share/myrlet-operator`）。绝不要把 Admin 凭据存放在 Hub/Worker 根中。由该 Worker 启动的 Harness 以同一个操作系统身份运行，因此能读取该身份可读的每个文件。在同一台主机上，把凭据放在独立目录可以让它不出现在 Worker 目录树中，但这不是安全隔离：同一个操作系统身份仍然能读取该凭据。对于任何不可信内容，请按[部署](deployment.md#1a-引导第一个-admin)所述，在另一台可信机器上运行操作者 CLI。

## 1. 构建二进制与 Web UI

**目标：** 在 `$REPO/target/release/` 得到 Hub、Worker、`myrlet-shim` 和 CLI 的 release 二进制。

Hub 在编译时嵌入浏览器应用，下面每条命令都运行 release 二进制。在仓库根目录执行：

```bash
npm --prefix apps/web ci
npm --prefix apps/web run build
cargo build --release -p hub -p worker -p myrlet

export REPO="$PWD"        # 仓库绝对路径；每个新终端都要重新导出
```

二进制位于 `$REPO/target/release/`：`hub`、`worker`、`myrlet-shim` 和 `myrlet`。请把 shim 放在 `worker` 旁边或 `PATH` 中，否则守护进程会回退到内置 shim。使用绝对路径可以避免依赖管理员 shell 可能没有的 `PATH` 条目。下面的每条命令都在自己的终端中运行，如果 shell 是新的，请在那里重新设置 `REPO`（或粘贴绝对路径）。完整的贡献者检查序列见[开发验证](../../contributing/verification.md#local-checks)。

## 2. 启动 Hub（终端 1）

**目标：** Hub 在 `127.0.0.1:4140` 上监听，此时还没有 Admin 凭据。

在 Git 检出之外的本地文件系统上使用绝对路径设置 `MYRLET_HOME`。启动时会拒绝仓库内的根目录，布局由[存储、配置与运行时状态](../../architecture/storage.md#data-root-myrlet_home)定义。

```bash
export MYRLET_HOME="$HOME/.local/share/myrlet"

"$REPO/target/release/hub"
```

Hub 启动时没有 Admin 凭据。`MYRLET_ADMIN_TOKEN` 不是 Hub 必需（也不会被读取）的；Admin 访问权限从 Hub 主机上配置。让 Hub 保持运行。

## 3. 引导第一个 Admin（终端 2 和 3）

**目标：** 在操作者根中得到可吊销的 Admin CLI 凭据，并创建用于浏览器访问的 Web 登录凭据（passphrase 或 Web Admin Token）。

打开第二个终端用于操作者、第三个终端用于 Hub 主机管理员，稍后第四个终端用于 Worker。Hub 主机管理员在 Hub 主机上创建共享 Web 登录凭据；随后操作者保存由已认证 Admin 操作签发的一条每设备 Admin CLI 凭据。

在终端 2 中检查存活：

```bash
curl --fail-with-body http://127.0.0.1:4140/v1/health
```

在终端 2 中设置操作者根和 Hub URL：

```bash
export REPO="$HOME/path/to/myrlet"                        # 与步骤 1 相同的仓库路径
export MYRLET_HOME="$HOME/.local/share/myrlet-operator"   # 与 Hub/Worker 根分开
export MYRLET_HUB_URL='http://127.0.0.1:4140'             # 后续命令保持导出
export HUB_HOME="$HOME/.local/share/myrlet"               # 步骤 2 中的 Hub/Worker 根
install -d -m 0700 "$MYRLET_HOME"  # 可选：login 会创建缺失的操作者根目录
```

在终端 3 中通过 Local Root 创建共享 Web 登录凭据。Local Root 是仅作用于 **Hub** 的 `$MYRLET_HOME/hub/admin.sock` 的本地操作系统能力；它只接受操作系统管理员身份（macOS/Linux 上为 UID 0），因此请以 root 身份针对 Hub 根运行，而不是操作者根。二选一：

```bash
export REPO="$HOME/path/to/myrlet"     # 与步骤 1 相同的仓库路径
export HUB_HOME="$HOME/.local/share/myrlet"

# 创建用于浏览器访问的 Web 登录凭据。二选一：
#  - 输入两次的 passphrase（禁用回显，不打印任何内容）：
sudo env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" create password --local
#  - 或随机生成的 token，只打印一次：
sudo env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" create webtoken --local
```

登录 `http://127.0.0.1:4140`，在 **Admin access** 中选择 **Issue credential** 并使用 `admin` 层级，或在终端 3 运行 `sudo env MYRLET_HOME="$HUB_HOME" "$REPO/target/release/myrlet" create credential --local`。在终端 2 的交互提示中粘贴完整的 `<credentialId>.<secret>`。CLI 会推断 ID、验证凭据并记住 Hub 来源。未显式指定操作者目录时，login 会以 `0700` 创建 `$XDG_CONFIG_HOME/myrlet` 或 `$HOME/.config/myrlet`：

```bash
"$REPO/target/release/myrlet" login --hub-url "$MYRLET_HUB_URL"
```

每台 CLI 设备都以同样方式获得可独立吊销的凭据；secret 始终从标准输入读取，绝不作为命令参数。`myrlet login` 会写入 `$MYRLET_HOME/credentials.json`（`0600`）；如果 `sudo` 无法执行仓库路径，请把二进制复制到 root 可读的目录并使用该路径。Web UI 是任务与 Schedule 监控器加操作者控制台。**Settings** 菜单分为 **This Browser**（外观和键盘快捷键）、**Spaces & Work**（Board & Memory、Space Chat、Spaces、Roles、Prompts、Schedules 和 Manage workers）以及 **Hub Configuration**（Capabilities、Admin access、Worker Approval Policy、Webhooks & deliveries）；**Disconnect** 位于配置分组下方，页脚显示可用时运行中 Hub 的版本与短 revision，以及 Remote MCP 状态。**Board & Memory** 在完整工作区阅读器中打开，提供 Board、Memory 和 Hub memory 槽位、大纲、修订历史与 Markdown 编辑；**Inbox** 是带筛选、内联决定回答和共享已读状态的紧凑信息流；**Space Chat** 是按时间排列的交接台账，显示发送方/接收方、标签、Hub 投递结果以及最近交接视图。Task 提交、工作流编排、独立 Schedule 编排以及直接实时 Harness 控制仍在 `myrlet` 中完成；Space Chat 可以把 Admin 对 `@task`、`@role` 或 `@handle` 的显式提及经由普通 Task `append` 路径路由，以唤醒活动任务。Hub 只保留独立的 HttpOnly 浏览器会话 cookie；凭据绝不由浏览器存储。

工作区的 **Topology** 画布在所有宽度下都保持自由平移与缩放，提供分级密度、谱系高亮、可选的低干扰 **Minimap** 和可调整大小的 **History** 停靠区。右上角的 **Metrics** 打开所选 Space 的耗时、Round、返工、角色效率和容量视图。协作方面，Space Chat 用有向交接与逐接收方 Hub 回执展示流转，Inbox 则用明确复核步骤呈现紧凑的平铺决定。画布与 Metrics 的解读和限制见[运维](operations.md)，协作界面见 [Owner Agent 指南](agent-integration.md)。

## 4. 配对并启动 Worker（终端 2 和 4）

**目标：** Worker 已批准、已连接，可以领取工作。

登记码是 Admin 操作，因此终端 2 继续使用操作者根和 Hub URL。Worker 本身使用共享的 Hub/Worker 根：

```bash
# 终端 2（操作者）：签发一次性代码
code="$("$REPO/target/release/myrlet" --json enroll | jq -er '.enrollmentCode')"

# 终端 2（操作者）：将其兑换到 Hub/Worker 根
worker_id="$(printf '%s\n' "$code" | env MYRLET_HOME="$HUB_HOME" \
  "$REPO/target/release/myrlet" --json pair --hub-url "$MYRLET_HUB_URL" | jq -er '.workerId')"
unset code
```

创建 `$HUB_HOME/worker/worker.yaml`，其 Worker 级结构由 [`worker.yaml`](../../architecture/storage.md#workeryaml) 定义：

```yaml
hub: http://127.0.0.1:4140
slots: 2
executors:
  - kind: claude
```

Hub 默认启用 Worker 批准门禁，因此刚配对的 Worker 处于 `pending`，在 Admin 批准前不领取任何工作。先在操作者终端确认配对成功并批准 Worker，再验证配置、启动服务。Worker 只读取自己的凭据，绝不读取 Admin 凭据：

```bash
# 终端 2（操作者）：批准待批准的 Worker
test -n "$worker_id" && \
  "$REPO/target/release/myrlet" --json approve "worker:$worker_id"

# 终端 4（Hub 主机，Hub 启动后）：验证并启动 Worker
export REPO="$HOME/path/to/myrlet"
export MYRLET_HOME="$HOME/.local/share/myrlet"
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
export PATH="$REPO/target/release:$PATH"
"$REPO/target/release/myrlet" check config

# Hub 共享此数据根，因此 Worker 需要显式确认。
export MYRLET_WORKER_EXECUTION_BOUNDARY=shared
"$REPO/target/release/worker"
```

本演练有意把 Hub 与 Worker 放在同一个数据根上，Myrlet 将此视为可信的共享主机部署，而不是隔离边界。`shared` 只表示确认该风险。对于不可信的 Harness，请让 Worker 运行在具有自己 `MYRLET_HOME` 的独立 VM 或主机上；这样无需任何设置。参见[安全运维 — 让 Hub 与 Worker 使用独立的数据根](security.md#让-hub-与-worker-使用独立的数据根)。

修改 `worker.yaml` 后，先用 `myrlet check config` 验证。可热更新的清单和 Executor 设置在收到 `SIGHUP` 后生效，不会中断在线任务；修改 `hub`、`hubCaFile` 或 `shutdownTimeoutMs` 则需要先 drain 再重启 Worker。参见[重载 Worker 配置](operations.md#重载-worker-配置)。

## 5. 提交并观察 Task（终端 2）

**目标：** 提交一个任务，由 Worker 领取并进入终态。

提交是 Admin 或 owner 操作，因此它在操作者上下文中运行，而不是在 Hub/Worker 根中：

```bash
export REPO="$HOME/path/to/myrlet"                      # 与步骤 1 相同的仓库路径
export MYRLET_HOME="$HOME/.local/share/myrlet-operator" # 步骤 3 中的操作者根
export MYRLET_HUB_URL='http://127.0.0.1:4140'

"$REPO/target/release/myrlet" submit \
  --idempotency-key local-task-1 \
  --title 'Verify local Worker' \
  --prompt 'Run the configured Executor'

"$REPO/target/release/myrlet" --json list tasks
"$REPO/target/release/myrlet" show '<task-id>'
"$REPO/target/release/myrlet" watch
```

提交即授权执行。没有前置依赖时，任务变为 `queued`，Hub 唤醒一个符合条件的 Worker，该 Worker 为一个空闲 Slot 领取它：claim 使任务进入 `starting`，实际执行打开第 1 个 Round 并进入 `running`，Round 结算后任务可能进入 `idle`，或关闭为 `finished`。`draft` 是例外：`myrlet create task --title …` 捕获它但不授权执行，使用 `myrlet trigger <task-id>` 手动释放，或由独立的 [Schedule](tasks.md#使用独立-schedule-安排工作) 在到期时创建普通任务。生命周期和就绪规则由 [任务模型](../../architecture/task-model.md#lifecycle)定义。`finished` 表示处理已结束，并不是成功或失败的判定。

Harness 可以把每轮的执行步骤发布到任务目录中的 `rounds/<number>/progress.json`，把 Task 级 Markdown 报告发布到 `result.md`。Worker 会把两者同步到 Hub，即使 Worker 之后断开连接，`myrlet show <task-id>`、`myrlet rounds <task-id>` 和 `myrlet show <task-id> --round <number>` 也会显示各 Round、Round Result 和 Task Result。具体文件规则由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)定义。

## 后续步骤

- [部署](deployment.md)介绍已发布镜像、容器、TLS 和多主机安装。
- [Hub 与 Worker 管理](hub-worker-management.md)介绍批准、权限层级、capability、Space 和作用域 Prompt。
- [任务工作流](tasks.md)介绍依赖、编辑、Round、飞行中的 `append`、取消、后续任务、重试、bundle，以及由 Owner 驱动的 Review/Fix 示例。
- [Owner Agent 指南](agent-integration.md)展示你的编码 Harness 如何通过 `myrlet` 协调和评估跨主机工作。
- [运维](operations.md)介绍监控、drain、关闭和故障排查。
