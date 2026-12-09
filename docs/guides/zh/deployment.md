# 部署

读完本指南，你会有一个正在运行的 Hub，以及至少一个已登记、已批准并已连接的 Worker；你可以使用已发布镜像或源码构建。下面依次介绍数据根、原生启动、Worker 登记与批准、TLS 和容器布局。首次本地运行请从[快速开始](getting-started.md)开始；备份、恢复和升级见[备份与恢复](backup-and-recovery.md)。

Myrlet 提供三个二进制——`hub`、`worker` 和 `myrlet`——或对应的已发布镜像（`ghcr.io/myrlet/{hub,worker,myrlet}`）。Hub 和一体化镜像从同一来源提供内置 Web UI。

## 数据根

把 `MYRLET_HOME` 设置为任何检出之外的本地文件系统上的绝对路径，例如 `/var/lib/myrlet`。把所有权交给服务账户，并设置模式 `0700`。Hub 与 Worker 可以运行在不同的主机上。规范布局由[存储、配置与运行时状态](../../architecture/storage.md#data-root-myrlet_home)定义；文件和路径安全由[授权 — 传输与文件系统安全](../../architecture/authorization.md#transport-and-filesystem-safety)定义。

| 要查看 | 到哪里找 |
| --- | --- |
| 任务、Activity、Progress 和最新 Result | Hub，位于 `hub/hub.sqlite` |
| 原始 Harness stdout 和 stderr | 领取该任务的 Worker，位于 `worker/tasks/<taskId>/events.jsonl` 和 `stderr.log` |

Hub 保存解析后的 Activity，因此即使 Worker 本地的原始日志已被清理，工具调用仍然可读。Worker 会保留任务目录，至少直到 Hub 将该任务标记为已归档（首次观测到终态后 24 小时）并再经过 72 小时，且只有确认 Finish、没有待处理的 Deliverable 写入、暂存 Artifact 文件已删除并确认 stdout 归档后才删除。请按大约 96 小时加清扫间隔来规划；具体门禁由 [Worker 任务目录保留](../../architecture/storage.md#worker-task-directory-retention)定义。

## 从源码构建

先构建 Web UI，再构建 Hub，以便二进制将其嵌入。在仓库根目录使用 Node.js 22 和稳定的 Rust 运行：

```bash
npm --prefix apps/web ci
npm --prefix apps/web run build
cargo build --release -p hub -p worker -p myrlet
```

二进制位于 `target/release/` 下。

## 原生 Hub 与 Worker

### 1. 启动 Hub

```bash
export MYRLET_HOME=/var/lib/myrlet
hub
```

Hub 启动时没有 Admin 凭据；它不读取 `MYRLET_ADMIN_TOKEN`。Hub 在持有 `hub/hub.lock` 后创建 `$MYRLET_HOME/hub/admin.sock`（`0600`）。

### 1a. 引导第一个 Admin

Hub Local Root 是首个 Admin 的路径，也是恢复路径。它只对 Hub 主机上的操作系统管理员开放，通过本地套接字提供，绝不通过 HTTP：

```bash
# 在另一台可信操作者机器上，设置 Hub URL 以及将保存
# 新凭据的数据根，然后启动 Device Authorization 登录并记下 Request ID：
export MYRLET_HOME="$HOME/.local/share/myrlet"     # 可信操作者路径，不是 Worker 根
export MYRLET_HUB_URL='https://hub.example.invalid'
install -d -m 0700 "$MYRLET_HOME"
myrlet login

# 在 Hub 主机上，通过 Local Root 批准该请求：
sudo env MYRLET_HOME=/var/lib/myrlet myrlet approve device:<request-id> --local
```

`myrlet login` 需要 `MYRLET_HOME`，因为它要把每设备凭据写到那里（`$MYRLET_HOME/credentials.json`，`0600`）；未设置时，命令以用法错误退出。绝不要把该根指向 Worker 或 Harness 环境。操作者机器随后接收并保存自己的凭据，该凭据绑定到 Hub 的 `hubId` 和来源。需要浏览器访问时，在 Hub 主机上创建唯一的共享 Web 登录凭据——passphrase（输入两次，回显关闭）或随机 token（只打印一次）：

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create password --local
# 或：
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create webtoken --local
```

其他 CLI 设备运行 `myrlet login`，并由现有 Admin 或 Web UI 通过 `myrlet approve device:<request-id>` 批准。用 `myrlet revoke credential:<credential-id>` 吊销丢失的设备；只有 Local Root 可以 `revoke --all --local`。在容器中，请在 Hub 容器内以 UID 0 运行这些命令，例如 `docker exec --user 0 --env MYRLET_HOME=/var/lib/myrlet <hub-container> myrlet approve device:<request-id> --local`。

Hub 默认监听 `127.0.0.1:4140`，并从同一来源提供 Web UI。配置只存在于 `$MYRLET_HOME/hub/hub.yaml`；环境变量绝不覆盖它。要只提供 API 而不提供 Web UI，请在那里设置 `uiEnabled: false`。可用键见 [`hub.yaml`](../../architecture/storage.md#hubyaml)，边界见[固定常量](../../architecture/storage.md#fixed-constants)。对任何非回环网络，请在 Hub 前放置 TLS 反向代理。

Hub 在其进程生命周期内持有 `hub/hub.lock`。同一个 `MYRLET_HOME` 上的第二个 Hub 会以非零状态退出，并指出持有者的 PID；参见[单实例锁](../../architecture/storage.md#single-instance-locks)。

### 2. 配置、登记并配对 Worker

在 Admin shell（已运行 `myrlet login` 并保存凭据的 shell）中，申请一次性登记码，并通过私密渠道把 `enrollmentCode` 值交给 Worker 操作者。当 Hub 使用私有 CA 时，还要让 Admin CLI 指向 CA 包：

```bash
export MYRLET_HUB_URL='https://hub.example.invalid'
export MYRLET_HUB_CA_FILE='/etc/myrlet/hub-ca.pem'   # 仅私有 CA 需要
myrlet --json enroll
```

在 Worker 主机上，配对前创建 `$MYRLET_HOME/worker/worker.yaml`。配对会从该文件读取 Hub URL 和任何 `hubCaFile` 信任锚。使用 [`worker.yaml`](../../architecture/storage.md#workeryaml) 定义的结构，其中包括 `hub`，以及使用私有 CA 时的 `hubCaFile`（例如 `/etc/myrlet/hub-ca.pem`）。

然后兑换该代码。配对会打印新的 Worker ID；请保留它用于批准。

```bash
export MYRLET_HOME=/var/lib/myrlet
export MYRLET_HUB_URL='https://hub.example.invalid'
read -rs -p 'Enrollment code: ' code; printf '\n'
printf '%s\n' "$code" | worker pair --hub-url "$MYRLET_HUB_URL"
unset code
```

配对后，以 Worker 服务账户验证并启动 Worker：

```bash
chmod 600 "$MYRLET_HOME/worker/worker.yaml"
worker check-config
worker
```

### 3. 批准 Worker

批准门禁默认开启。新配对的 Worker 会连接并报告其清单，但在 Admin 批准前不领取任何工作：

```bash
myrlet --json list workers
myrlet --json approve worker:<worker-id>
```

批准只影响之后的决定，绝不追溯作用于已提交的 claim。轮换保留批准决定；吊销 Worker 并重新配对同一 ID 会重新开始批准流程。相同的操作也位于 Web UI 的 Workers 页面；**Settings → Security & Trust** 编辑策略。权限层级、轮换、吊销和 capability 见 [Hub 与 Worker 管理](hub-worker-management.md)。

### Worker 配置重载

Worker 会监视 `worker.yaml`。无效编辑会在本地被拒绝，最后一个有效的运行时配置保持生效。有效的调度变更会让 Worker 重新连接，新的 `worker.hello` 清单立即生效；飞行中的工作不受影响。完整重载规则由[调度变更重载](../../architecture/worker-protocol.md#scheduling-change-reload)定义。

### Worker TLS

`wss://` 始终验证 Hub 证书链和主机名；无法禁用验证。Mozilla 公共根开箱即用。对于私有 CA，把 `worker.yaml` 中的 `hubCaFile` 设置为 CA 包（例如 `/etc/myrlet/hub-ca.pem`）。明文 `ws://` 仅用于回环或私有容器网络。该规则由[授权 — 传输与文件系统安全](../../architecture/authorization.md#transport-and-filesystem-safety)定义。

### Harness 环境边界

Myrlet 不捆绑 Harness、不管理 Provider 凭据，也不为执行提供沙箱。它以一种不受限的模式启动 Harness，因此请把每个 Worker 运行在隔离的 VM 或容器中，并在外部安装 Harness、配置操作系统用户、挂载和网络控制。参见[授权 — 非侵入式 Harness 边界](../../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox)和[安全运维](security.md)。

## 容器

仓库根目录的 [`Dockerfile`](../../../Dockerfile) 是一个多阶段构建，与三个已发布镜像一一对应：

| 目标 | 镜像 | 入口 |
| --- | --- | --- |
| `hub` | `ghcr.io/myrlet/hub` | `hub`（带内置 Web UI 的 Hub；捆绑 `myrlet` 供容器内管理） |
| `worker` | `ghcr.io/myrlet/worker` | `worker`（仅 Worker；捆绑 `myrlet` 供容器内的 Harness 使用） |
| `myrlet` | `ghcr.io/myrlet/myrlet` | 本地/家庭实验室一体化镜像：Hub、Web UI 和自动配对的本地 Worker |

每次推送到 `main` 都会发布 `edge` 和 `sha-*` 标签；`v*` 标签还会发布 `latest` 和 semver 标签。直接拉取镜像：

```bash
docker pull ghcr.io/myrlet/hub:edge
docker pull ghcr.io/myrlet/worker:edge
docker pull ghcr.io/myrlet/myrlet:edge
```

如果拉取被拒绝，说明该环境中的包不可公开读取：请用 `docker login ghcr.io` 认证，或在本地构建同一目标（`docker build --target hub|worker|myrlet -t myrlet/<target>:0.1.0 .`）。让 Hub 与 Worker 保持在同一标签或摘要上。

镜像是无界面的：`debian:bookworm-slim` 上的 release 二进制加 `ca-certificates`，没有 Python、工具链、开发工具或演示夹具。Worker 镜像还带有 Node.js 22 运行时（`node`、`npm`、`npx`），以便以 Worker 用户安装通过 npm 分发的 Harness；镜像本身不捆绑任何 Harness。Hub 与 Worker 镜像以非特权 UID/GID `10001` 运行，数据根为私有的 `0700` 目录 `MYRLET_HOME=/var/lib/myrlet`；Worker 的操作系统家目录就是这个目录（`HOME=/var/lib/myrlet`），并且 `~/.local/bin` 已在其 `PATH` 中。一体化入口先以 root 完成两个引导步骤，然后降为同一身份（参见[一体化镜像的信任边界](#一体化镜像的信任边界)）。

示例把 4140 端口绑定到主机回环。仅 Hub 镜像和一体化镜像都以 UID/GID `10001` 运行，因此在启动任一示例前，请用该所有者准备主机绑定挂载目录：

```bash
sudo install -d -m 0700 -o 10001 -g 10001 /var/lib/myrlet
```

对于仅 Hub 镜像，还要在 `hub/hub.yaml` 中设置 `bindAddr: 0.0.0.0:4140`；未挂载配置时，一体化入口会写入该默认值。一次只运行一个示例。

```bash
# 仅 Hub：API，以及默认在同一来源提供的内置 Web UI
docker run --rm \
  -v /var/lib/myrlet:/var/lib/myrlet \
  -p 127.0.0.1:4140:4140 \
  ghcr.io/myrlet/hub:edge

# 一体化本地/家庭实验室：Hub、Web UI 和自动配对的本地 Worker。
# 共享数据根需要操作者显式确认。
docker run --rm \
  -e MYRLET_WORKER_EXECUTION_BOUNDARY=shared \
  -v /var/lib/myrlet:/var/lib/myrlet \
  -p 127.0.0.1:4140:4140 \
  ghcr.io/myrlet/myrlet:edge
```

不会向任一镜像传入共享 Admin token。对于仅 Hub 容器，请按[引导第一个 Admin](#1a-引导第一个-admin)所述，用 `docker exec --user 0` 引导首个 Admin。一体化入口会在首次启动时通过 Local Root 引导自己的 Admin 凭据（见下文）。

一体化镜像总是让其 Hub 和本地 Worker 共用一个 `MYRLET_HOME`，因此除非服务环境恰好设置 `MYRLET_WORKER_EXECUTION_BOUNDARY=shared`，否则拒绝启动；该值从不使用默认值。在 Compose 文件中，把 `MYRLET_WORKER_EXECUTION_BOUNDARY: shared` 加入服务的 `environment:`。参见[安全运维 — 让 Hub 与 Worker 使用独立的数据根](security.md#让-hub-与-worker-使用独立的数据根)。

一体化镜像不改变批准策略。其入口只批准自己登记的 Worker，并在每次重启时再次收敛；任何其他 Worker 仍受所配置的门禁约束。本地 Worker 运行 `slots: 2`，并使用单个 `process` Executor 展示第一个任务。`process` Executor 仅用于测试、演示和自定义桥接：它不捕获 Activity，也没有 session。生产 Worker 在隔离的 VM 或容器中运行真实 Harness。

#### 一体化镜像的信任边界

把 `ghcr.io/myrlet/myrlet` 视为可信的本地或演示部署，而不是隔离边界。容器以 root 启动，只为执行两个步骤：在数据根不存在时创建服务数据根（归 UID/GID `10001` 所有，模式 `0700`），以及创建仅 root 可访问的 `MYRLET_ADMIN_HOME`（`/var/lib/myrlet-operator`，`0700`，凭据 `0600`）。`MYRLET_HOME` 下写入的所有内容——Hub 与 Worker 状态树、生成的 `hub.yaml` 或 `worker.yaml`，以及 Worker 凭据——都由服务身份通过 `setpriv` 创建，绝不由 root 创建，因此不会有特权写入或 `chown` 跟随服务用户可以替换的路径。入口会拒绝作为符号链接的受管目录。因此 Worker 和每个 Harness 都无法读取该凭据，也没有任何 Admin 凭据通过环境传入。Hub、Worker 和 Harness 仍共享容器与 `MYRLET_HOME`，所以此镜像中归 UID `10001` 所有的数据对 Harness 仍然可读。

不要用一体化镜像执行不可信的 Agent 或 Harness。生产环境中，请分别运行 Hub 和每个 Worker，并按 [Harness 环境边界](#harness-环境边界)和[安全运维](security.md)所述，把每个 Worker 隔离在各自的 VM 或容器中。

### Compose：独立的 Hub 与 Worker

[`docker/compose.yaml`](../../../docker/compose.yaml) 是默认的分离部署。每个服务使用独立挂载，因此 Worker 家目录绝不会包含 Hub 状态：

| 服务 | 主机目录（默认） | 容器路径 | 内容 |
| --- | --- | --- | --- |
| Hub | `/var/lib/myrlet-hub` | `/var/lib/myrlet` | `hub/hub.yaml`、`hub/hub.sqlite`、`hub/artifacts/` |
| Worker | `/var/lib/myrlet-worker` | `/var/lib/myrlet` | `worker/`（身份、`worker.yaml`、任务记录）以及操作者安装的工具和原生 Harness 状态 |

两个容器都以 UID/GID `10001` 运行，因此在启动前用该所有者、模式 `0700` 创建主机目录，并以 `10001`、模式 `0600` 写入两个配置文件：

```bash
sudo install -d -m 0700 -o 10001 -g 10001 \
  /var/lib/myrlet-hub /var/lib/myrlet-hub/hub \
  /var/lib/myrlet-worker /var/lib/myrlet-worker/worker
sudo install -m 0600 -o 10001 -g 10001 /dev/stdin /var/lib/myrlet-hub/hub/hub.yaml <<'YAML'
bindAddr: 0.0.0.0:4140
YAML
sudo install -m 0600 -o 10001 -g 10001 /dev/stdin /var/lib/myrlet-worker/worker/worker.yaml <<'YAML'
hub: http://hub:4140
slots: 2
executors:
  - kind: pi
YAML
```

在环境中设置 `MYRLET_HUB_HOME` 或 `MYRLET_WORKER_HOME` 可以移动任一主机目录；示例会用上述默认值替换这两个变量。让两个目录都位于任何 Git 检出之外，绝不要让 Worker 挂载指向 Hub 目录。如果 Worker 在自己的根下发现 Hub 状态，除非操作者接受共享边界，否则它会拒绝启动（参见[安全运维](security.md#让-hub-与-worker-使用独立的数据根)）。

启动 Hub 并按照[引导第一个 Admin](#1a-引导第一个-admin)引导首个 Admin，使用 `docker compose exec --user 0 hub myrlet ... --local`。然后通过 Compose 网络登记并配对 Worker：

```bash
docker compose -f docker/compose.yaml up -d hub

# 在指向 http://127.0.0.1:4140 的 Admin shell 中：
code="$(myrlet --json enroll | jq -er '.enrollmentCode')"
printf '%s\n' "$code" | docker compose -f docker/compose.yaml run --rm -T --no-deps \
  worker pair --hub-url http://hub:4140
unset code

# 启动 Worker 使其连接并上报 inventory，然后批准它：
docker compose -f docker/compose.yaml up -d worker
myrlet --json list workers
myrlet --json approve worker:<worker-id>
```

`pair` 会把 `worker/credentials.json` 写入 Worker 家目录。复用该挂载正是保留 Worker 身份和任务记录的方式；之后的启动无需重新登记，只有新配对或被吊销的 Worker 才需要再次批准。

#### 首次启动：以 Worker 用户安装 Harness

Worker 镜像提供 Node.js 和全新的家目录，但不安装 Harness。以 UID `10001`（镜像的默认用户）通过受支持的 npm 路径安装 Pi，让安装落在持久化家目录中：

```bash
docker compose -f docker/compose.yaml run --rm --no-deps --entrypoint sh worker -c \
  'npm install -g --prefix "$HOME/.local" --ignore-scripts @earendil-works/pi-coding-agent@1.4.0'
```

该命令写入 `~/.local/bin/pi`，包本身位于 `~/.local/lib/node_modules/`。镜像已经把 `~/.local/bin` 放在 `PATH` 中，因此 `worker.yaml` 只需按 kind 声明 Executor（`- kind: pi`）；绝对路径 `path: /var/lib/myrlet/.local/bin/pi` 同样可用。Pi 按其自身默认值把配置和 Session 保存在 `~/.pi/agent/`，不需要 `PI_CODING_AGENT_DIR` 覆盖。以操作者身份配置模型提供商并完成认证。正在运行的 Worker 会在下一个 Task 启动时解析已安装的二进制；如果尚未运行，请用 `docker compose -f docker/compose.yaml up -d worker` 启动。[Harness 设置](harness-setup.md#以-worker-用户安装-harness)介绍升级和其他工具。

#### Worker 家目录中持久化的内容

| `/var/lib/myrlet` 下的路径 | 内容 | 所有者 / 模式 |
| --- | --- | --- |
| `worker/worker.yaml` | Worker 的 Hub URL、Slot、capability、Executor | `10001`，`0600` |
| `worker/credentials.json` | Worker 身份；重建容器不会重新登记 | `10001`，`0600` |
| `worker/tasks/<taskId>/` | Myrlet 任务记录、本地 Progress/Result、stdout 捕获 | `10001`，`0700` |
| `worker/metrics-spool.json` | 持久化的指标序列与待发送样本 | `10001`，`0600` |
| `.local/bin`、`.local/lib` | 操作者安装的用户级工具 | `10001` |
| `.pi/agent/` | Pi 配置、认证与 Session | `10001`，私有文件 |
| `.claude/`、`.claude.json`、`.codex/` | Claude Code 与 Codex 配置和 Session | `10001`，私有文件 |
| `.config/gh/hosts.yml` | GitHub CLI 认证 | `10001`，`0600` |

只要重启或重建时挂载同一个家目录，上述每一行都会保留。Hub 挂载是独立的，因此 Worker 无法读取 `hub.sqlite` 或 `hub/admin.sock`。保留原生 Session 历史不会改变执行方式：Worker 仍会为每个 Task 在任务目录中启动全新的原生 Session，绝不恢复之前的 Session（参见 [Harness 集成 — 启动与隔离](../../architecture/harness-integration.md#launch-and-isolation)）。

#### 持久化家目录中的凭据

Worker 凭据必须持久化；重建后保留同一 `workerId` 正是依靠它。Admin 凭据绝不能持久化到这里：请放在 Worker 家目录之外的可信操作者根中，绝不要以 Worker 用户身份运行 `myrlet login`。

原生工具的认证默认会持久化，因为它位于同一个家目录。与容器本地文件系统相比，`~/.config/gh/hosts.yml`、`~/.pi/agent/auth.json` 以及任何 Claude Code 或 Codex 登录现在会在重建后保留，并进入卷备份。这些文件仅所有者可读，但以 UID `10001` 运行的每个进程（包括每个 Harness）都能读取；Myrlet 既不检查也不脱敏。

若要保留某一工具认证的临时性，请在其配置目录上挂载 tmpfs，并在每次启动后重新登录，或通过服务环境注入短期 token。例如：

```yaml
services:
  worker:
    environment:
      GH_CONFIG_DIR: /run/gh
    tmpfs:
      - /run/gh:mode=0700,uid=10001,gid=10001
```

只有在接受卷中可能包含 Provider 凭据和 CLI token 时才备份整个 Worker 家目录；否则只备份 `worker/`，事后重新安装工具并重新登录。包含整个家目录的备份必须加密。磁盘布局由[存储、配置与运行时状态](../../architecture/storage.md#data-root-myrlet_home)定义。

#### 采用现有的 Worker 家目录

如果现有部署已经把持久化目录挂载到 `/var/lib/myrlet`，并在其中保留 `worker/`，它已经符合目标布局：升级镜像、保留挂载，并在同一个家目录中安装或重新指向工具。此前添加过工具专用挂载（例如 Pi 运行时目录或独立的 `gh` 配置目录）的部署也属于这种情况；请把这些工具移入家目录并移除额外挂载。

如果挂载直接指向旧的 `worker/` 目录，文件就高了一层。请停止 Worker，把它们移入 `worker/`，并把工具目录保留在家目录根下：

```bash
sudo install -d -m 0700 -o 10001 -g 10001 /var/lib/myrlet-worker/worker
# 旧目录中存在 metrics-spool.json 时一并移动：它保留持久化的指标序列，
# 复用较低的序列会被 Hub 作为冲突拒绝。
sudo mv /path/to/old/worker.yaml /path/to/old/credentials.json \
  /path/to/old/tasks /path/to/old/metrics-spool.json \
  /var/lib/myrlet-worker/worker/
sudo chown -R 10001:10001 /var/lib/myrlet-worker
sudo find /var/lib/myrlet-worker/worker -type d -exec chmod 0700 {} +
sudo chmod 0600 /var/lib/myrlet-worker/worker/worker.yaml \
  /var/lib/myrlet-worker/worker/credentials.json \
  /var/lib/myrlet-worker/worker/metrics-spool.json
```

把任何指向已移除工具挂载的 Executor `path` 更新为 `~/.local/bin` 下的新位置，或去掉 `path` 让 kind 从 `PATH` 解析。

在删除旧布局前进行验证：`worker check-config` 成功，`myrlet --json list workers` 显示同一个 `workerId` 在线，旧的 `worker/tasks/` 记录仍在，并且一个新 Task 达到 `finished`。Pi 之前的 Session 仍保留在 `~/.pi/agent/sessions/` 下。回滚时，停止新 Worker 并恢复之前的挂载和镜像。Myrlet 不会移动或重写数据；文件仍位于旧位置的 Worker 会一直无法通过配置校验，直到它们被移动。

### 第二台主机上的独立 Worker

Worker 向 Hub 发起出站连接。在本地磁盘上创建 Worker 的持久化家目录，归 UID/GID `10001` 所有、模式 `0700`；它同时是 Worker 的操作系统家目录，Myrlet 状态位于 `worker/` 下：

```bash
worker_home=/var/lib/myrlet-worker
sudo install -d -m 0700 -o 10001 -g 10001 "$worker_home" "$worker_home/worker"
sudo install -m 0600 -o 10001 -g 10001 /dev/stdin "$worker_home/worker/worker.yaml" <<'YAML'
hub: https://hub.example.invalid
slots: 1
executors:
  - kind: process
    path: /bin/true
YAML
```

把 URL 替换为 Hub 可访问的 HTTPS 地址。当 Hub 使用私有 CA 时，向该文件添加 `hubCaFile`；配对会从同一挂载目录读取它。在登记步骤获取一次性代码，然后在 Worker 主机上配对一次：

```bash
read -rs -p 'Enrollment code: ' code
printf '\n'
printf '%s\n' "$code" | docker run --rm -i \
  -v "$worker_home:/var/lib/myrlet" ghcr.io/myrlet/worker:edge pair
unset code
```

配对会把 `worker/credentials.json` 写到 `worker.yaml` 旁边。每次启动都复用该挂载，以保留 Worker 身份、任务记录、操作者安装的工具以及原生 Harness 配置和 Session；该挂载既是 Worker 家目录，也是其数据根。对于已配对的 Worker，跳过配对：

```bash
docker run --rm -v "$worker_home:/var/lib/myrlet" ghcr.io/myrlet/worker:edge check-config
docker run -d --name myrlet-worker --restart unless-stopped \
  -v "$worker_home:/var/lib/myrlet" ghcr.io/myrlet/worker:edge
```

批准 `pair` 打印的 ID，并确认 `myrlet --json list workers` 显示它在线。对于真实 Harness，请按 [Harness 设置](harness-setup.md#以-worker-用户安装-harness)以 Worker 用户身份安装到 `~/.local/bin`，在同一家目录下提供其凭据，并准备其任务所需的任何仓库检出。[Compose 示例](#compose独立的-hub-与-worker)展示了使用相同布局的两个服务。

### 就绪与健康

`GET /health`（以及 `/v1/health`）是容器健康检查使用的未认证存活探针。调度就绪是另一项事实：Worker 在 `GET /v1/workers` 中以 `online: true` 和 `approval: "approved"` 出现。待批准的 Worker 是健康的，但不领取任何工作。监控参见[运维](operations.md)。

镜像由 [`.github/workflows/docker.yml`](../../../.github/workflows/docker.yml) 在 `main`（标签 `edge` 和 `sha-*`）和 `v*` 标签（`latest` 和 semver）上发布；拉取请求会构建但不推送，以验证 Dockerfile。让 Hub 与 Worker 保持在同一标签或摘要上。
