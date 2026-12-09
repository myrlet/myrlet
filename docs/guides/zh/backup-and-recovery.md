# 备份与恢复

读完本指南，你将能够备份 Hub 及其 Worker、在保留 Artifact 与 Result 状态的前提下恢复它们，并按正确顺序升级或回滚部署。磁盘布局由[存储、配置与运行时状态](../../architecture/storage.md)定义；Result 同步规则由 [Harness 集成 — Progress 与 Result 文件](../../architecture/harness-integration.md#progress-and-result-files)定义。

## 需要备份什么

| 项目 | 原因 | 备注 |
| --- | --- | --- |
| Hub 的 `hub/hub.sqlite` | 任务、Worker、凭据（哈希形式）、Space、作用域 Prompt、事件 | 在线备份；按敏感数据对待。 |
| Hub 的 `hub/artifacts/` | 已确认的 Deliverable Artifact 文件 | 必须与数据库一起恢复。参见下面的警告。 |
| Hub 与 Worker 的 YAML | 可复现的配置 | `hub/hub.yaml`、`worker/worker.yaml`。 |
| Worker 的 `worker/credentials.json` | 保留 Worker 身份 | 模式 `0600`；单独备份。 |
| Worker 的 `worker/tasks/` | 本地任务记录、待处理报告、Progress/Result 内容 | 恢复后同步所需。 |
| Worker 家目录中 `worker/` 之外的部分 | 操作者安装的工具、原生 Harness 配置、Session、CLI 认证 | 可选；可能包含 Provider 凭据和 token。 |

Hub 数据库包含 token 验证器，因此请以与在线数据根相同的谨慎程度保护备份。

**已确认的 Artifact 是数据库行加文件。** Hub 把 Artifact 元数据保存在 `hub.sqlite` 中，把已确认的字节保存在 `hub/artifacts/<taskId>/<artifactId>` 下。启动时，它会移除任何文件缺失或不再通过验证的已确认 Artifact 行，因此只恢复数据库会静默删除那些 Deliverable。请把该目录与数据库一起备份和恢复。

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

复制 `worker/tasks/` 或对 Worker 数据卷做快照。重启时复用同一数据目录，以便任务记录和待处理报告得以保留。

在容器布局中，Worker 家目录同时是 Worker 的操作系统家目录。安装工具或登录会把数据写入该卷：`~/.local/bin` 与 `~/.local/lib`、`~/.pi/agent/`、`~/.claude*`、`~/.codex/` 和 `~/.config/gh/`。只有 `worker/` 是恢复 Myrlet 身份和任务记录所必需的；其余属于操作者状态。整个家目录的备份可能包含 Provider 凭据和 CLI token，请加密备份或排除这些路径。参见[部署 — Worker 家目录中持久化的内容](deployment.md#worker-家目录中持久化的内容)。

## 恢复

恢复每个 Worker 的 `worker/tasks/` 目录对 Result 同步很重要。卷缺失、读取失败或不完整恢复都无法证明操作者清除了 Result，因此它会保留 Hub 副本；只有恢复后确认缺失或为空才会清除它。

顺序：停止 Worker、停止 Hub、恢复 Hub 数据库和 Artifact 目录、恢复 Worker 数据根、启动 Hub，然后启动 Worker。请把数据库和 `hub/artifacts/` 一起恢复；只恢复数据库而不恢复其 Artifact 文件，会在下次 Hub 启动时丢弃所有已确认的 Artifact。

1. 干净地停止 Worker 和 Hub（`SIGTERM`）。
2. 把 `hub/hub.sqlite` 和 `hub/artifacts/` 目录恢复到 `$MYRLET_HOME/hub/`。
3. 恢复每个 Worker 的 `worker/` 目录，包括 `credentials.json` 和 `tasks/`。
4. 恢复 `hub.yaml` 和 `worker.yaml`，并保持文件模式为私有。
5. 启动 Hub，然后启动 Worker。
6. 验证 Worker 握手，并提交一个任务以确认其达到 `finished`。

如果 Worker 一直处于待批准状态或任务一直处于 `held`，请参见[运维](operations.md#故障排查)。

## 升级与回滚

Myrlet `0.1.0` 是预发布版本，不提供混合版本的线上兼容性。请一起升级 Hub 与 Worker：

1. 停止 Worker。
2. 停止 Hub。
3. 备份 Hub 数据库、Hub Artifact 目录、服务配置、Worker 凭据和每个任务目录。
4. 部署新二进制或镜像。
5. 启动 Hub，然后启动 Worker。
6. 验证握手，以及一个提交的任务被领取并达到 `finished`。

要回滚，请停止所有进程，把匹配的备份和之前的二进制一起恢复，然后先启动 Hub 再启动 Worker。让 Hub 与 Worker 保持在同一版本。

## Schema 变更

不兼容的 schema 切换需要全新的 `hub.sqlite`；旧数据库既不会被重写，也不会被删除。请从新数据库启动新 Hub，并在验证升级前保留旧文件。策略由 [Schema 切换](../../architecture/storage.md#schema-cutover)定义。删除数据库或 Worker 任务目录具有破坏性：确认确切路径并先做备份。

### 破坏性变更：Space 与作用域 Prompt

某个版本把逻辑 Workspace 重命名为 Space，并用每个 Hub/Space/Worker 作用域一个 Prompt 取代了命名 Prompt 目录、Skill 目录和有序绑定；该版本会在切换前的 `hub.sqlite` 上拒绝启动。它会安全失败，而不是重写或删除文件。请有意地迁移：

1. 使用**上一个**版本的 CLI，导出你依赖的内容：对每个 Prompt 运行 `myrlet prompts read <name>`，对每个 Skill 运行 `myrlet skills read <name>`，对每个作用域运行 `myrlet bindings show <scope>`。
2. 停止 Hub 并保留旧的 `hub.sqlite`；从全新的 `hub.sqlite` 启动新 Hub。
3. 停止每个 Worker，在备份后把其 `worker/tasks/` 目录移到一旁（或从全新的 `MYRLET_HOME` 启动 Worker）：新 Worker 会拒绝加载切换前的 `task.json` 记录，而不是重新解释它们。移动任何内容前确认确切路径。
4. 全新数据库没有凭据：通过 Local Root 重新创建首个 Admin（`myrlet create password --local` 或 `myrlet create webtoken --local`，然后 `myrlet login` 并通过批准），并重新登记和重新批准每个 Worker。
5. 用 `myrlet create space:<id> --name <name>` 重新创建你需要的每个 Space。
6. 把导出的指导改写为每个作用域一个 Prompt，并用 `myrlet update prompt:<scope> --file <path>` 发布它。
7. 把每个 Skill 原生安装到需要它的 Harness 中；Hub 不再存储 Skill 内容。

已移除的目录和 Prompt 替换规则由[作用域 Prompt 与 Context — 已移除的目录与 Skill](../../architecture/context.md#removed-catalog-and-skills)定义；存储策略由 [Schema 切换](../../architecture/storage.md#schema-cutover)定义。
