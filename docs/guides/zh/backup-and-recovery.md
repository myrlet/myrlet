# 备份与恢复

读完本指南，你将能够备份 Hub 及其 Worker、在保留 Artifact、Round 与 Result 状态的前提下恢复它们，并按正确顺序切换、升级或回滚部署。磁盘布局由[存储、配置与运行时状态](../../architecture/storage.md)定义；Round 与 Result 同步规则由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)定义。

## 需要备份什么

| 项目 | 原因 | 备注 |
| --- | --- | --- |
| Hub 的 `hub/hub.sqlite` | 任务、Round、Progress、Task Result、Worker、凭据（哈希形式）、Space、作用域 Prompt、Activity、指标历史 | 在线备份；按敏感数据对待。 |
| Hub 的 `hub/artifacts/` | 已确认的 Artifact 文件 | 必须与数据库一起恢复。参见下面的警告。 |
| Hub 与 Worker 的 YAML | 可复现的配置 | `hub/hub.yaml`、`worker/worker.yaml`。 |
| Worker 的 `worker/credentials.json` | 保留 Worker 身份 | 模式 `0600`；单独备份。 |
| Worker 的 `worker/tasks/` | 本地任务记录、待发送的生命周期报告、每轮 Progress、Task Result | 恢复后同步所需。 |

Hub 数据库包含 token 验证器，因此请以与在线数据根相同的谨慎程度保护备份。

**已确认的 Artifact 是数据库行加文件。** Hub 把 Artifact 元数据保存在 `hub.sqlite` 中，把已确认的字节保存在 `hub/artifacts/<taskId>/<artifactId>` 下。只恢复数据库而不恢复文件时，Artifact 元数据会保留，但缺失或损坏文件的下载都会返回 `404`。请把该目录与数据库一起备份和恢复。

## 备份 Hub 数据库与 Artifact

Hub 运行时使用 SQLite 的在线备份，然后复制 Artifact 目录：

```bash
sqlite3 /var/lib/myrlet/hub/hub.sqlite ".backup '/path/to/backup.sqlite'"
tar -C /var/lib/myrlet -czf /path/to/hub-artifacts.tar.gz hub/artifacts
```

以模式 `0600` 单独备份每个 Worker 的 `credentials.json`：

```bash
install -m 0600 /var/lib/myrlet-worker/worker/credentials.json /path/to/worker-credentials.json
```

复制 `worker/tasks/` 或对 Worker 数据卷做快照。它包含 `task.json`、Task 级 `result.md` 和 `rounds/<number>/progress.json`。重启时复用同一数据目录，以便任务记录、当前 Round 和待发送的生命周期报告得以保留。

## 恢复

恢复每个 Worker 的 `worker/tasks/` 目录对 Result 与 Round 同步很重要。卷缺失、读取失败或不完整恢复都无法证明操作者清除了 Result，因此它会保留 Hub 副本；只有恢复后确认缺失或为空才会清除它。旧的 Round 目录在恢复后绝不能归到更新的 Round；Worker 从自己的串行化状态解析当前 Round，而不是按文件顺序。

顺序：停止 Worker、停止 Hub、恢复 Hub 数据库和 Artifact 目录、恢复 Worker 数据根、启动 Hub，然后启动 Worker。请把数据库和 `hub/artifacts/` 一起恢复；未恢复文件的 Artifact 仍会列出，但无法下载。

1. 干净地停止 Worker 和 Hub（`SIGTERM`）。
2. 把 `hub/hub.sqlite` 和 `hub/artifacts/` 目录恢复到 `$MYRLET_HOME/hub/`。
3. 恢复每个 Worker 的 `worker/` 目录，包括 `credentials.json` 和 `tasks/`。
4. 恢复 `hub.yaml` 和 `worker.yaml`，并保持文件模式为私有。
5. 启动 Hub，然后启动 Worker。
6. 验证 Worker 握手，并提交一个任务以确认其进入 `starting`、打开 Round、达到 `finished` 且 `claimReleasedAtMs` 已设置。

恢复后绝不盲目重放 claim。备份时仍在执行的任务可能已失去原生 stdin；Hub 保留最后确认的生命周期与连接性，无法证明可用控制通道的 Worker 不会伪造恢复后的控制。如果恢复后的任务没有进展，请参见[运维 — Harness 退出后任务仍被 claim](operations.md#harness-退出后任务仍被-claim)。

如果 Worker 一直处于待批准状态或任务一直处于 `held`，请参见[运维](operations.md#故障排查)。

## 升级与回滚

切换或回滚前，先让旧版本完成正在处理的工作。暂停外部提交和计划触发，检查尚未领取的任务，并在原有 Hub 与 Worker 仍能通信时关闭每个手动任务。空闲任务仍占用槽位。等待进程组退出、报告确认、交付物上传和原始归档完成。逐台核对 Worker 的本地记录，尤其是已取消但尚未确认停止的任务。遇到离线 Worker、执行状态不明或未确认的写入时，中止切换并用原版本核实。禁止盲目重放输入。

先停 Worker，再停 Hub。保留整套数据根的匹配备份，包括数据库及 SQLite 辅助文件、Artifact 目录、配置和每台 Worker 的本地任务与凭据。备份必须沿用原有的私有权限。回滚时先按同样步骤排空新版本并单独保存它的数据，再将旧版本二进制和匹配的备份一起恢复。先启动 Hub，再启动 Worker。两个版本间不会自动合并任务或外部副作用。

## Schema 变更

当前初始化不写入格式或 schema 版本标记（`PRAGMA user_version`）；已有安装可能保留旧版本写入的值，但当前代码不会读取它。当前 schema 覆盖 Round 模型、结构化依赖条件、按 Space 的 Worker 授权（`read`/`collaborate`）、不可变的 `created_by_worker_id` 来源记录、独立的 `schedules` / `schedule_occurrences`、不含 `updated_at_ms` 且归属任务的不可变 Inbox 内容、认证签发的 Admin CLI 凭据（不再有 `admin_device_requests`），并且没有 `worker_metric_samples` 表。初始化只为空数据库创建 schema。它也会就地迁移带有上一版 `task_rounds` 列结构的已有数据库，先回填强类型派生 Round Summary 列，再删除旧的 JSON Usage 列；迁移失败时旧数据库保持不变。其他已有非空数据库按原样打开，不迁移也不校验。不兼容的切换前数据库会在首次使用时失败，必须由操作者导出并重新创建；旧数据库既不会被重写，也不会被删除。对于这种不兼容切换，请从新数据库启动新 Hub，并在验证升级前保留旧文件。切换前缺少已验证任务来源的 Inbox 行不会被迁移、改写或分配伪造任务；请在重建前导出。策略由 [Schema 切换](../../architecture/storage.md#schema-cutover)定义。

### 破坏性变更：Task 控制、Schedule、指标与认证合并

本版本移除了 Device Authorization 与 `admin_device_requests`（改用已认证的 `create credential` / `POST /v1/admin/credentials`）、Space 的 `execute` 授权（改用 `read` 或 `collaborate`）、把 Task 调度迁移到独立的 `schedules` 和 `schedule_occurrences`、移除 `triggerAtMs`/`repeatEverySeconds`/`repeat` 与后继草稿链、移除 `worker_metric_samples` 和 HTTP 指标历史路由（最新指标随 `worker.heartbeat` 上报）、移除 Append 的 delivery 模式字段（运行中的 Append 使用 Harness 原生 Steer；使用 `pause`/`interrupt` 进行会话保留的中断）、让 Inbox 内容不可变且不再包含 `updated_at_ms`，同时要求每条 Inbox 消息引用发送 Worker 已领取的任务。TaskDefinition 与 Worker 协议会拒绝已移除的字段；已有数据库必须导出并重新创建。

### 破坏性变更：Task/Round 模型

本版本用 Round 模型和 `starting`/`running`/`idle`/`closing` 生命周期取代了一次性 `dispatched` 生命周期，按 Round 存储 Progress，并移除了存储的 Task 级 Progress 与 Deliverable Summary。Task 的 `progress`、Snapshot 的 `progressSummary`、运行记录的 `usage` 以及任务读取中的 `executionState` 均已移除；请改为读取 `rounds` 统计、每轮 `usage`、`workerOnline`、`controlAvailable` 和 `claimReleasedAtMs`。没有增量迁移，也没有双写路径。切换前的 `hub.sqlite` 和切换前的 Worker `task.json` 不兼容且不会被迁移。Hub 和 Worker 必须一起升级：WSS 帧不携带协议版本，携带已移除版本字段的旧帧会被拒绝。

1. 在旧版本上导出需保留的任务、结果、附件和提示词。记录外部链接和待处理工作。
2. 按[升级与回滚](#升级与回滚)中的要求排空、停止并备份。验证备份可读，旧数据根保持不动。
3. 同步升级 Hub、Worker、CLI、SDK 客户端和 Web 资源。在单独的新数据根启动 Hub，首次启动时初始化当前 schema。
4. 为每台 Worker 使用新的私有数据根。保留旧的 `worker/tasks/` 供原版本恢复，切勿混入新记录。
5. 全新数据库没有凭据：通过 Local Root 重新创建首个 Admin（`myrlet create password --local` 或 `myrlet create webtoken --local`；再用 `myrlet create credential --local` 签发 CLI 凭据并通过标准输入把 secret 交给 `myrlet login --credential-id <id>` 保存），并重新登记和重新批准每个 Worker。
6. 用 `myrlet create space:<id> --name <name>` 重新创建你需要的每个 Space，并用 `myrlet update prompt:<id> --file <path>` 重新发布每个作用域或命名 Prompt。
7. 确认握手成功，用一个小型自动任务验证开轮、结算、`finished` 和槽位释放。仅重新提交已核实需要继续的工作。恢复的旧 Task 不能作为实时执行继续；只沿用已导出的持久结果文本和 Artifact。

绝不要为了强制切换而删除操作者拥有的数据库、Worker 目录或凭据文件。把它们移到一旁，验证新部署，然后在确认满意后再有意删除。
