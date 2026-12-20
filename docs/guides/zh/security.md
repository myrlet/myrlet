# 安全运维

读完本指南，你将为一套部署落实操作控制：隔离每个 Worker、分离数据根、保护 Admin 凭据、验证 TLS、设置安全的文件权限，并审查信任门禁。授权模型、凭据规则、传输强制以及明确的非沙箱边界由[授权、Worker 信任与安全](../../architecture/authorization.md)定义。本指南告诉你该做什么；它不再重述规范规则。

## 隔离每个 Worker

Myrlet 以一种不受限的模式启动 Harness。Harness 可以访问 Worker 用户能访问的一切，因此：

- 把每个 Worker 运行在专用 VM 或容器中。Myrlet 本身不提供沙箱。
- 只给 Worker 其任务所需的仓库、挂载、网络路由和操作系统凭据。
- 不要在与其他敏感工作共享主机账户的 Worker 中运行不可信任务。

该边界由[非侵入式 Harness 边界](../../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox)定义。

## 让 Hub 与 Worker 使用独立的数据根

与 Hub 使用同一 `MYRLET_HOME` 的 Worker 属于共享主机部署：Hub 及其 Worker 通常以同一个操作系统身份运行，因此 Worker 启动的每个 Harness 都能读取 Hub 管理的文件。对于任何不可信内容，优先让 Worker 运行在具有自己 `MYRLET_HOME` 的独立 VM 或主机上。

当 Worker 在自己的数据根下发现 Hub 状态（`hub/hub.sqlite`、`hub/hub.yaml`、`hub/hub.lock`、`hub/artifacts/` 或 `hub/archives/`）且操作者未接受风险时，它会拒绝启动。请显式接受：

```bash
export MYRLET_WORKER_EXECUTION_BOUNDARY=shared
```

请在 Worker 服务环境中设置它（例如 systemd unit，或 Compose 中的服务 `environment:`）。只接受确切值 `shared`；空值视为未设置，任何其他值都是配置错误。该变量只由 Worker 读取。

该保护做什么、不做什么：

- 它检查 Worker 自己的数据根。它不会检测同一物理机器上使用不同数据根、容器、命名空间或网络的 Hub，也不证明 Hub 正在运行。不可读的标记路径会导致启动失败，而不是算作“没有 Hub”。
- 它在 Worker 连接前运行，并在每个 WSS 会话使用连接前再次运行，因此启动后在同一根下创建的 Hub 仍会让该会话以致命错误被拒绝，而不是重试连接。
- `shared` 记录操作者接受此部署。它不创建沙箱、不改变文件所有权，也不给 Worker 额外隔离；Harness 仍可访问 Worker 用户能访问的一切。
- 在没有任何 Hub 痕迹的独立 Worker 上设置 `shared` 不会改变任何东西：它会静默启动且不打印警告。
- `myrlet pair`、`myrlet check config` 和其余 `myrlet` CLI 不受影响，因此设置和诊断在守护进程启动前仍可工作。

一体化镜像（`ghcr.io/myrlet/myrlet`）总是共享一个数据根，因此除非服务环境恰好设置 `MYRLET_WORKER_EXECUTION_BOUNDARY=shared`，其入口会拒绝启动。参见[部署 — 容器](deployment.md#容器)。该规则由[授权 — 非侵入式 Harness 边界](../../architecture/authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox)定义。

## 把 Admin 凭据保存在可信的操作者机器上

Admin 有三种凭据面，由[授权 — Admin 凭据生命周期](../../architecture/authorization.md#admin-credential-lifecycle)定义：

- **Hub Local Root** 是作用于 `$MYRLET_HOME/hub/admin.sock` 的操作系统能力，只接受操作系统管理员（UID 0）。它只用于 Hub 主机上的 `myrlet … --local` 命令（或 `docker exec --user 0`），绝不通过 HTTP 使用。
- **Admin CLI 凭据**是每设备且可独立吊销的。经过认证的 Admin 操作（`POST /v1/admin/credentials`、Web Admin 对话框或 Local Root `myrlet create credential --local`）一次性签发 secret；在 `MYRLET_HOME` 指向可信操作者根时通过标准输入执行 `myrlet login`，CLI 验证后保存 `$MYRLET_HOME/credentials.json`（`0600`）。绝不要把 secret 作为命令参数，绝不要在 Worker/Harness 身份下运行远程 `login`，也绝不要把 Admin 凭据放进共享的 Hub/Worker 运行时根。
- **共享 Web 登录凭据**是每个 Hub 一个凭据：要么是随机生成的 Web Admin Token，要么是操作者选择的 passphrase。CLI 会为 passphrase 派生加盐、带代价的验证器；浏览器持有一个独立的 opaque 会话 cookie。它从 Hub 主机创建和轮换。

三者的规则：

- 把它们放在独立的可信操作者环境中。
- 绝不把它们暴露给 Worker 或 Harness 环境。Worker 不会向 Harness 注入 Admin 凭据，并会从其环境中移除 `MYRLET_ADMIN_TOKEN`。
- 不要把它们放进任务 Prompt、命令、仓库文件、镜像或日志中。
- `MYRLET_ADMIN_TOKEN` 仍是仅供 CLI 用于非交互场景的可选覆盖；它是普通的可吊销 Admin 凭据，绝不授予 Local Root。

Worker 启动 Harness 时会移除 `MYRLET_ADMIN_TOKEN` 并设置 `MYRLET_CREDENTIAL_MODE=worker`。在该模式下，CLI 只使用绑定到该 Worker 所配置 Hub 的启动 Worker 凭据；Worker 凭据缺失、无效或来源不匹配时会直接失败，绝不回退到 Admin token 或 `$MYRLET_HOME/credentials.json`。该模式选择身份，并不会隔离或隐藏同一操作系统账号仍可读取的 Admin 文件，Harness 也可以修改自己的环境。它是防止误选身份的机制，不是同一 UID 下的凭据隔离。

Worker 或 Owner Agent 使用位于 `$MYRLET_HOME/worker/credentials.json` 的 Worker 凭据，并继承 Hub 分配的层级。该文件把凭据绑定到配对或导入时的 Hub 来源，Worker 和 CLI 拒绝把它发送到其他来源。没有单独的 Agent 凭据。

要恢复访问，请在 Hub 主机上使用 Local Root：

```bash
sudo env MYRLET_HOME=/var/lib/myrlet myrlet list credentials --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create credential --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create password --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet create webtoken --local
sudo env MYRLET_HOME=/var/lib/myrlet myrlet revoke --all --local
```

## 在回环之外使用经过验证的 TLS

`wss://` 始终验证 Hub 证书链和主机名；没有禁用开关。对于私有 CA，把 `worker.yaml` 中的 `hubCaFile` 指向 CA 包。只在回环或私有容器网络上使用明文 `ws://` / `http://`；非回环的明文连接会在没有加密的情况下传输凭据。对暴露到回环之外的 Hub，请在其前面放置 TLS 反向代理。

## 保护数据根与文件

- 把 `MYRLET_HOME` 设置为任何 Git 检出之外的本地文件系统上的绝对路径。
- 把所有权交给服务账户，并保持目录私有（`0700`）；在需要处，Myrlet 创建的文件为 `0600`。
- 不要对数据库、凭据、锁、状态目录、`worker.yaml` 或任务目录建立符号链接。
- 遇到不安全的路径或模式时，Myrlet 会安全失败，而不是更改操作者文件。请自行修复路径或模式；不要绕过检查。
- Harness 写入的 `rounds/<number>/progress.json` 和 `result.md` 应以模式 `0600` 创建；可编辑的 Hub Prompt 会告诉 Harness 如何原子地替换它们。

路径和锁规则由[传输与文件系统安全](../../architecture/authorization.md#transport-and-filesystem-safety)和[单实例锁](../../architecture/storage.md#single-instance-locks)定义。

## 把捕获的内容视为敏感数据

每轮 Progress、Round Result、Task Result、Activity、工具输入输出、运行记录以及从 Harness stderr 捕获的受限零轮 `failureDiagnostic` 都是不可信文本，且不会被脱敏。它们遵循任务的读取范围（领取的 Worker、Owner、Admin）。Task Result Markdown 由 Web UI 渲染，原始 HTML 被禁用，且不加载远程图片。之前各轮的 Result 与 Progress 属于任务历史，对同一读者范围可见。

- 不要把凭据或机密放进任务 Prompt、Hub 中配置的 Prompt，或你预期会被捕获的 Harness 输出。
- 把 Harness Provider 凭据保存在 `MYRLET_HOME` 之外；Myrlet 从不存储或注入它们。
- 相应地限制 Admin 和 Owner 访问；Owner 和 Admin 可以读取所有任务数据，并可能看到被捕获的机密。

## 轮换与吊销凭据

使用 [Hub 与 Worker 管理 — 轮换与吊销凭据](hub-worker-management.md#轮换与吊销凭据)中的完整轮换生命周期。轮换会使之前的凭据失效并保留层级；吊销会断开 Worker。只在 Worker 停止时导入替换凭据，绝不要把凭据放进命令参数、shell 历史、日志或共享文件。规则由[配对与 Worker 凭据](../../architecture/authorization.md#pairing-and-worker-credentials)定义。

## 保护 Web UI

Web UI 由 Hub 从同一来源提供，带有严格的 CSP，并使用共享 Web 登录凭据认证——随机生成的 Web Admin Token 或操作者选择的 passphrase。凭据通过原生登录表单提交一次；Hub 验证它（passphrase 对照其加盐、带代价的验证器），并在持久化的 HttpOnly `myrlet_admin` cookie（`SameSite=Strict`，HTTPS 上为 `Secure`）中签发一个独立的 opaque 浏览器会话。凭据和会话都不会进入 JavaScript、浏览器存储或 URL。会话在浏览器中最多持续 365 天且没有应用层过期。

- 使用 `myrlet rotate password --local` 把凭据替换为新的 passphrase，或使用 `myrlet rotate webtoken` / `myrlet rotate webtoken --local` 生成新的随机 token。任一方式都会立即删除所有浏览器会话，因此每个现有 cookie 都会被拒绝并需要重新登录。
- `create password` 和 `create webtoken` 仅用于初次创建，会拒绝替换现有凭据；替换请使用 `rotate`。
- 注销只结束该浏览器的会话；它不会轮换共享凭据。
- 不要把凭据复制到截图、共享浏览器配置文件或工单系统中。V1 没有每浏览器身份：使用共享凭据登录的每个浏览器都拥有完整 Admin 权限。
- passphrase 绝不以明文保存，也绝不作为命令参数接受。在终端提示中两次输入；不一致或缺少终端都不会改变任何东西。

完整的凭据、cookie 与升级规则由[授权 — 单一 Web 登录凭据](../../architecture/authorization.md#single-web-login-credential)定义。

## 检查信任门禁与 capability

- 保持 `requireWorkerApproval` 启用，除非你有意信任自动登记。只批准你认识的 Worker。
- 为环境约束发布 capability 名称，而不是为 Harness 可以自行安装的软件发布。

操作命令参见 [Hub 与 Worker 管理](hub-worker-management.md)，策略语义参见 [Worker 信任与批准](../../architecture/authorization.md#worker-trust-and-approval)。

## 报告漏洞

不要使用公开 Issue 报告安全敏感问题。请遵循 [SECURITY.md](../../../SECURITY.md)，并使用 GitHub 私有漏洞报告。
