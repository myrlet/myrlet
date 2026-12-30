# 备份与恢复

读完本指南，你将能够备份 Hub 及其 Worker、在保留 Artifact、Round 与 Result 状态的前提下恢复它们，并按正确顺序切换、升级或回滚部署。磁盘布局由[存储、配置与运行时状态](../../architecture/storage.md)定义；Round 与 Result 同步规则由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)定义。

## 需要备份什么

| 项目 | 原因 | 备注 |
| --- | --- | --- |
| Hub 的 `hub/hub.sqlite` | 任务、Round、Progress、Task Result、Worker、凭据（哈希形式）、Space、作用域 Prompt、Activity、独立 Schedule 与 occurrence | 在线备份；按敏感数据对待。指标仅存在于内存中（每个已连接 Worker 的最新心跳采样），不保存在 SQLite 中。 |
| Hub 的 `hub/artifacts/` | 已确认的 Artifact 文件 | 必须与数据库一起恢复。参见下面的警告。 |
| Hub 的 `hub/archives/` | 已确认的压缩任务归档 | 必须与数据库一起恢复，才能保持原始归档下载可用。 |
| Hub 与 Worker 的 YAML | 可复现的配置 | `hub/hub.yaml`、`worker/worker.yaml`。 |
| Worker 的 `worker/credentials.json` | 保留 Worker 身份 | 模式 `0600`；单独备份。 |
| Worker 的 `worker/tasks/` | 本地任务记录、待发送的生命周期报告、每轮 Progress、Task Result | 恢复后同步所需。 |

Hub 数据库包含 token 验证器，因此请以与在线数据根相同的谨慎程度保护备份。

**已确认的 Artifact 和任务归档都是数据库行加文件。** Hub 把 Artifact 元数据保存在 `hub.sqlite` 中，把已确认的字节保存在 `hub/artifacts/<taskId>/<artifactId>` 下；任务归档元数据保存在 `hub.sqlite` 中，已确认的压缩字节保存在 `hub/archives/<taskId>.gz` 下。只恢复数据库而不恢复文件时，元数据会保留，但缺失或损坏文件的下载都会返回 `404`。请把这些目录与数据库一起备份和恢复。

## 备份 Hub 数据库与 Artifact

在 Hub 主机上以 OS 管理员身份运行 `myrlet backup --local --output <path.tar.gz>`（经由 `$MYRLET_HOME/hub/admin.sock` 的 Hub-local Root 路径，例如 `sudo env MYRLET_HOME=/var/lib/myrlet myrlet backup --local --output /var/lib/myrlet/hub-backup.tar.gz`）。Hub 会原子写入私有 `0600` 归档，绝不覆盖已存在的目标；Hub 服务身份必须能够写入 `--output`，相对路径按 CLI 的工作目录解析。

`myrlet backup` 通过独立只读连接的 SQLite Online Backup API 为 `hub.sqlite` 生成快照，因此 Hub 在线写入继续时副本依然一致并保留 WAL 模式。`.tar.gz` 中相对于 `$MYRLET_HOME/hub/` 的路径包括：

- `hub.sqlite` —— 一致快照；
- `hub.yaml` —— 存在时；
- `archives/<taskId>.gz` 与 `artifacts/<taskId>/<artifactId>` —— 这两个根目录下的每个常规文件；
- `manifest.json` —— 记录 `formatVersion`、`createdAtMs`、`hubVersion`、每个归档文件的 `path`、`sizeBytes` 与 `sha256`，并明确列出排除的 `admin.sock`、`hub.lock` 与 `mcp-events.key`。

`admin.sock`、`hub.lock`、在线 SQLite 辅助文件（`hub.sqlite-wal`、`hub.sqlite-shm`）以及保留的上传暂存文件（`.myrlet-upload-*`）不会进入归档。解压归档并对照 `manifest.json` 校验每个文件即可验证备份。 静态 `hub.yaml` 可能含密，务必保护归档。Hub 本地的 `mcp-events.key` 不在备份中，仅恢复数据库不能还原密封的回调凭据。

在清理或 schema 切换前，可用 `myrlet export --space <id> [--since <ms>] --output <path.jsonl>`（或 `.md` 目标，或 `--format markdown`）以只读方式导出单个 Space 的复盘摘要。它包含 Tasks、Rounds、Usage、Links、Space Chat 与 Inbox 摘要，绝不包含凭据或 token 材料。导出会通过目标旁的私有临时文件增量流式写出，并在不覆盖既有文件的前提下原子发布；使用 `--since` 时，Space Chat 分页在遇到第一条早于截止时间的消息后停止。

以模式 `0600` 单独备份每个 Worker 的 `credentials.json`：

```bash
install -m 0600 /var/lib/myrlet-worker/worker/credentials.json /path/to/worker-credentials.json
```

复制 `worker/tasks/` 或对 Worker 数据卷做快照。它包含 `task.json`、Task 级 `result.md` 和 `rounds/<number>/progress.json`。重启时复用同一数据目录，以便任务记录、当前 Round 和待发送的生命周期报告得以保留。

## 清理旧任务归档与过期幂等键

若要在不清空 Hub 数据库的情况下回收磁盘空间，可在 Hub 主机上以 OS 管理员身份通过 `$MYRLET_HOME/hub/admin.sock` 运行 `myrlet prune --local --older-than <duration> [--dry-run]`，例如 `sudo env MYRLET_HOME=/var/lib/myrlet myrlet prune --local --older-than 30d --dry-run`。时长单位为 `ms`、`s`、`m`、`h`、`d` 或 `w`，且必须为正数。`--older-than` 只作用于状态为 `finished`、`failed` 或 `cancelled` 且 `terminalAtMs` 早于阈值的任务的已确认 `hub/archives/<taskId>.gz` 文件；活跃任务永远不会被触碰。过期的 `idempotency_keys` 继续使用固定的七天保留期，凭据、Space、Role、Prompt 与 Coordinator Document 也绝不会被删除。清理会保留所有 Task 与 `task_archives` 元数据行以便审计，写入 `pruned_at_ms`，并使归档下载返回 `404`。真实运行随后会执行 WAL checkpoint 与 SQLite `VACUUM`，并报告删除的归档文件数、过期幂等键数与释放字节数；`--dry-run` 仅报告可清理项，不修改文件或数据库。如需保留原始归档字节，请先备份。

## 恢复

恢复每个 Worker 的 `worker/tasks/` 目录对 Result 与 Round 同步很重要。卷缺失、读取失败或不完整恢复都无法证明操作者清除了 Result，因此它会保留 Hub 副本；只有恢复后确认缺失或为空才会清除它。旧的 Round 目录在恢复后绝不能归到更新的 Round；Worker 从自己的串行化状态解析当前 Round，而不是按文件顺序。

顺序：停止 Worker、停止 Hub、恢复 Hub 数据库和 Artifact 与归档目录、恢复 Worker 数据根、启动 Hub、核对回调，再启动 Worker。请把数据库和 `hub/artifacts/`、`hub/archives/` 一起恢复；未恢复文件的元数据仍会列出，但无法下载。

1. 干净地停止 Worker 和 Hub（`SIGTERM`）。
2. 在 Hub 主机上以 OS 管理员身份把备份恢复到已停止的 Hub 目录（此处为 `$MYRLET_HOME/hub/`），例如 `sudo env MYRLET_HOME=/var/lib/myrlet myrlet restore --local --input /var/lib/myrlet/hub-backup.tar.gz --target /var/lib/myrlet/hub`。`restore` 会校验 `manifest.json` 及每个文件的大小与 SHA-256，拒绝不安全的路径；除非显式给出 `--force`，否则拒绝除 `hub.lock` 外还有内容的目标，并且目标 `hub.lock` 被持有时始终拒绝。安装暂存树之前，它先把 `hub.sqlite` 复制到私有临时目录，以只读方式校验该副本（拒绝空库或外来库）的 `PRAGMA integrity_check` 与 Myrlet 表结构，再仅在该副本上启用 WAL 模式并要求非 busy 的 `TRUNCATE` checkpoint。它恢复 `hub.sqlite`、`hub.yaml`、`archives/` 与 `artifacts/`，仅安装归档中的原始文件并写入私有的 `0600`/`0700` 权限，不留下 SQLite 辅助文件，同时保留目标目录的所有者与组到恢复树和锁文件。目标必须是已存在、权限为私有的目录，并归属于 Hub 服务账号；仅在停止 Hub 并确认没有活跃锁后使用 `--force`。
3. 恢复每个 Worker 的 `worker/` 目录，包括 `credentials.json` 和 `tasks/`。
4. 恢复 `worker.yaml` 以及未被备份恢复的 `hub.yaml`，并保持文件模式为私有。
5. 先启动 Hub。若缺少原密钥，在恢复投递期间保持受影响的动态 Webhook 禁用。重新订阅动态 MCP 回调，轮换或重新录入 Webhook 签名密钥和 bearer token。
6. 若自定义请求头无法解密，由 Admin 通过 PATCH 整体替换 `headers`，**不传** `headersPatch`。增量操作需要读取旧值。另一种方法是在获准丢弃旧值后，先用 `--clear-headers`，再逐个用 `--header-stdin <Name>` 录入。经接收方许可测试并核对回执，再重新启用投递。
7. 启动 Worker。验证握手、核对原 claim，提交一个小型自动任务，确认它达到 `finished` 且 `claimReleasedAtMs` 已设置。

恢复后绝不盲目重放 claim。备份时仍在执行的任务可能已失去原生 stdin；Hub 保留最后确认的生命周期与连接性，无法证明可用控制通道的 Worker 不会伪造恢复后的控制。如果恢复后的任务没有进展，请参见[运维 — Harness 退出后任务仍被 claim](operations.md#harness-退出后任务仍被-claim)。

如果 Worker 一直处于待批准状态或任务一直处于 `held`，请参见[运维](operations.md#故障排查)。

## 升级与回滚

切换或回滚前，先让旧版本完成正在处理的工作。暂停外部提交和计划触发，检查尚未领取的任务，并在原有 Hub 与 Worker 仍能通信时关闭每个手动任务。空闲任务仍占用槽位。等待进程组退出、报告确认、交付物上传和原始归档完成。逐台核对 Worker 的本地记录，尤其是已取消但尚未确认停止的任务。遇到离线 Worker、执行状态不明或未确认的写入时，中止切换并用原版本核实。禁止盲目重放输入。

先停 Worker，再停 Hub。保留整套数据根的匹配备份，包括数据库及 SQLite 辅助文件、Artifact 目录、配置和每台 Worker 的本地任务与凭据。备份必须沿用原有的私有权限。回滚时先按同样步骤排空新版本并单独保存它的数据，再将旧版本二进制和匹配的备份一起恢复。先启动 Hub，再启动 Worker。两个版本间不会自动合并任务或外部副作用。

### 重启兼容的 Worker，保持 Harness 运行

仅当已确认原生 Worker 新二进制兼容当前 Hub、数据和运行中的独立 shim 时，才使用此流程。兼容性不明、schema 变更、回退到 `worker shim` 或存在普通 `process` 作业时，按上文排空。保留原数据根、套接字和 `myrlet-shim` 可执行文件（包括 macOS 代码身份）。暂停新工作，保留旧 Worker 二进制以备恢复。

1. 从同一发行版下载对应平台的文件和可信的 `SHA256SUMS.txt`。例如在 Linux amd64 上运行 `sha256sum worker-linux-amd64 myrlet-linux-amd64`，在 Apple 芯片上运行 `shasum -a 256 worker-macos-arm64 myrlet-macos-arm64`。按完整文件名逐项核对全部摘要；缺项或不一致就停止。
2. 在 Worker 主机的仓库根目录操作，使用能读取统计数据的运维凭据，并确保可查看进程。从 `MYRLET_HOME` 下各活跃任务的 `worker/tasks/<taskId>/task.json` 记录 `shimPid`。将示例 PID 换成这些值，运行 `scripts/verify-worker-upgrade.sh 1234 5678`，私下保存输出。没有运行中的 shim 就无法验证连续性。
3. 把已校验的 `worker` 和 CLI 暂存为各自安装路径旁的新文件，设置正确的属主和执行权限。在同一文件系统内逐个重命名替换（例如在安装目录执行 `mv worker.new worker`），切勿原地覆写运行中的文件。只重启 Worker：
   - **Linux/systemd：** 重启前用 `systemctl show "$unit" -p KillMode` 确认 Worker 单元显示 `KillMode=process`。必要时用 `systemctl edit "$unit"` 在 `[Service]` 下设置 `KillMode=process`，运行 `systemctl daemon-reload` 后复查。按组终止会连带杀掉已分离的 shim。执行 `systemctl restart "$unit"`。
   - **macOS/launchd：** 确认正常退出也会自动拉起（`KeepAlive`），用 `launchctl print "$target"` 核实 Worker 服务目标，再对该目标执行 `launchctl kill SIGTERM "$target"`。保留已分离的 shim 会话，不卸载服务，不向进程组发信号。
4. 确认新 Worker PID、可执行文件路径和 Hub 重连状态。用**原来的** PID 再运行脚本。核对 shim PID 和启动时间不变、任务仍有活动、CLI 修订号符合预期（`myrlet --version` 不是 Worker 版本）、`myrlet doctor` 健康、`myrlet stats` 的在线数和积压符合预期。失败时继续暂停提交，检查服务日志并核实任务退出情况后再试。切勿重放状态不明的输入。

## Schema 变更

在新版打开已有数据库前先备份。查阅[针对性的 schema 切换](../../architecture/storage.md#schema-cutover)，复核旧 API 凭据：补入的 `tier` 默认是 `admin`。不会自动迁移不兼容的数据库。

要切换到当前 schema，请先导出所需内容并使用全新的数据根：

1. 在旧版本上导出需保留的任务、结果、附件和提示词。记录外部链接和待处理工作。
2. 按[升级与回滚](#升级与回滚)中的要求排空、停止并备份。验证备份可读，旧数据根保持不动。
3. 同步升级 Hub、Worker、CLI、SDK 客户端和 Web 资源。在单独的新数据根启动 Hub，首次启动时初始化当前 schema。
4. 为每台 Worker 使用新的私有数据根。保留旧的 `worker/tasks/` 供原版本恢复，切勿混入新记录。
5. 全新数据库没有凭据：通过 Local Root 重新创建首个 Admin（`myrlet create password --local` 或 `myrlet create webtoken --local`；再用 `myrlet create credential --local` 签发 CLI 凭据并通过标准输入把 secret 交给 `myrlet login --credential-id <id>` 保存），并重新登记和重新批准每个 Worker。
6. 用 `myrlet create space:<id> --name <name>` 重新创建你需要的每个 Space，并用 `myrlet update prompt:<id> --file <path>` 重新发布每个作用域或命名 Prompt。
7. 确认握手成功，用一个小型自动任务验证开轮、结算、`finished` 和槽位释放。仅重新提交已核实需要继续的工作。恢复的旧 Task 不能作为实时执行继续；只沿用已导出的持久结果文本和 Artifact。

绝不要为了强制切换而删除操作者拥有的数据库、Worker 目录或凭据文件。把它们移到一旁，验证新部署，然后在确认满意后再有意删除。
