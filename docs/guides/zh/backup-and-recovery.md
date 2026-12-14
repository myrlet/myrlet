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

Myrlet `0.1.0` 是预发布版本，不提供混合版本的线上兼容性。请一起升级 Hub 与 Worker：

1. 停止 Worker。
2. 停止 Hub。
3. 备份 Hub 数据库、Hub Artifact 目录、服务配置、Worker 凭据和每个任务目录。
4. 部署新二进制或镜像。
5. 启动 Hub，然后启动 Worker。
6. 验证握手，以及一个提交的任务被领取、打开 Round 并达到 `finished`。

要回滚，请停止所有进程，把匹配的备份和之前的二进制一起恢复，然后先启动 Hub 再启动 Worker。让 Hub 与 Worker 保持在同一版本。

## Schema 变更

SQLite `user_version` 为 `0x4D595203`（MYR，format 3）。它覆盖 Round 模型：`task_claims`、`task_rounds`、`task_activity` 和 `task_dependencies` 是彼此独立的表，Task 级 Progress、Usage 和 Summary 不再存储。不兼容的 schema 切换需要全新的 `hub.sqlite`；旧数据库既不会被重写，也不会被删除。遇到更早格式的 Hub 或 Worker 会安全拒绝——以格式版本错误失败并写入任何内容之前停止——而不是重新解释或破坏行。请从新数据库启动新 Hub，并在验证升级前保留旧文件。策略由 [Schema 切换](../../architecture/storage.md#schema-cutover)定义。

### 破坏性变更：Task/Round 模型

本版本用 Round 模型和 `starting`/`running`/`idle`/`closing` 生命周期取代了一次性 `dispatched` 生命周期，按 Round 存储 Progress，并移除了存储的 Task 级 Progress 与 Deliverable Summary。Task 的 `progress`、Snapshot 的 `progressSummary`、运行记录的 `usage` 以及任务读取中的 `executionState` 均已移除；请改为读取 `rounds` 统计、每轮 `usage`、`workerOnline`、`controlAvailable` 和 `claimReleasedAtMs`。没有增量迁移，也没有双写路径。切换前的 `hub.sqlite`（format 2 或更早）和切换前的 Worker `task.json` 会被安全拒绝而不会加载。请有意地切换： Hub 和 Worker 必须同时使用 `myrlet.worker/2`，旧连接会被拒绝。

1. 在**上一个**版本仍在运行时，用旧工具导出需要保留的内容：Hub 数据库在线备份、Artifact 目录、每个 Worker 的 `worker/tasks/` 和 `credentials.json`。若想保留新 Task 中的文字，把每个 Task 的持久 `result.md` 和任何已注册 Artifact 复制出来。
2. 停止 Hub 和每个 Worker。把旧的 `hub.sqlite` 另存为其他名称；它绝不会被自动删除。
3. 从全新的 `hub.sqlite` 启动新 Hub；它在首次启动时初始化 format-3 schema。新 Hub 会在旧文件上拒绝启动并说明原因。
4. 把每个旧的 `worker/tasks/` 目录移到一旁（或从全新的 `MYRLET_HOME` 启动 Worker）：新 Worker 会拒绝加载切换前的 `task.json` 记录，而不是重新解释它们。移动任何内容前确认确切路径。
5. 全新数据库没有凭据：通过 Local Root 重新创建首个 Admin（`myrlet create password --local` 或 `myrlet create webtoken --local`，然后 `myrlet login` 并通过批准），并重新登记和重新批准每个 Worker。
6. 用 `myrlet create space:<id> --name <name>` 重新创建你需要的每个 Space，并用 `myrlet update prompt:<scope> --file <path>` 重新发布每个作用域 Prompt。
7. 把要继续的工作作为新 Task 重新提交。恢复的旧 Task 不能作为实时执行继续；只沿用已导出的持久结果文本和 Artifact。

绝不要为了强制切换而删除操作者拥有的数据库、Worker 目录或凭据文件。把它们移到一旁，验证新部署，然后在确认满意后再有意删除。

### 更早的破坏性变更

- **Space 与作用域 Prompt。** 某个版本把逻辑 Workspace 重命名为 Space，并用每个 Hub/Space/Worker 作用域一个 Prompt 取代了命名 Prompt 目录、Skill 目录和有序绑定；该版本会在切换前的 `hub.sqlite` 上拒绝启动。请用上一个版本的 CLI（`myrlet prompts read <name>`、`myrlet skills read <name>`、`myrlet bindings show <scope>`）导出 Prompt/Skill/绑定内容，然后在全新数据库上用 `myrlet update prompt:<scope> --file <path>` 把该指导改写为每个作用域一个 Prompt。已移除的目录和替换规则由[作用域 Prompt 与 Context — 已移除的目录与 Skill](../../architecture/context.md#removed-catalog-and-skills)定义。
- **身份格式。** 在更早的身份格式下创建的 Hub 数据库或 Worker 凭据必须丢弃并重建；没有解析器或凭据迁移。参见[架构 — 权威顺序](../../architecture/README.md#authority-order)。
