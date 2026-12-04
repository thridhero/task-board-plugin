# GitHub Issue → Task Board 同步（已实现）

状态：已实现（v0.2.9 起默认跟随**看板所在的当前项目**，只有附加了多个目录时才让用户选；v0.2.8 支持按看板选择同步哪个项目/仓库；v0.2.7 支持仓库 issue 与 Projects v2 两种来源；v0.2.5 令牌进设置页）
交互：工具栏上一个**云朵按钮**，点一次拉一次；旁边的小勾选按钮打开仓库菜单。另有 `Task Board: Pull GitHub Issues` 命令。
列来源：仓库 issue 的 `state` / 标签，或 Projects v2 的 `Status` 单选项。

> 实现落在 `src/github.rs`（拉取与合并）、`src/model.rs`（外键、墓碑、指纹）、
> `src/lib.rs`（`sync-now` / `connect-github` / `disconnect-github` 三个命令）、
> `web/app.js`（按钮与卡片徽标）、`web/detail.js`（来源行与冲突按钮）。

---

## 1. 与草案的差异

起草时按「设置页填项目 + 按钮触发」设计，实现时被平台事实修正了几处：

| 草案 | 实际 | 原因 |
|---|---|---|
| 项目编号只在设置里 | 设置留空 = 拉当前 GitHub 仓库的 **issue**；填了才拉 Projects v2 看板 | 插件**没有写设置的 API**；Git 里只有 `owner/repo`，项目编号是 GitHub 上的独立对象；`/issues` 页面不需要项目 |
| 未连接时按钮隐藏 | 按钮**始终可见**，未连接时点击转为「连接」 | 隐藏会让纯本地用户永远找不到这个功能；一个按钮承担两个状态更省地方 |
| 冲突只保留本地 + 标记 | 冲突**同时保存远端快照** | 「采用 GitHub 的版本」不该再发一次请求去取回被覆盖的内容 |
| 令牌用输入框收 | 令牌是 `[[contributes.secrets]]` 声明的密钥，在 **设置 › 插件 › 任务看板 › 密钥** 里填 | 平台规范：API key / token 不进设置项，声明式密钥由设置页收集、进系统凭证存储；插件从来看不到值 |

另外 `net:setting:<key>`（企业版自定义 host）没有做：github.com 足够，留作 P1。

---

## 2. 一次点击做了什么

```
board 页面 → {op: "sync-now"} 或菜单选择后的 {op: "sync-now", repo: "owner/repo"}
  候选仓库 = 看板所在项目的 checkout + 它附加的目录（.openidea/workspace.json）
             + sync.repos / sync.project 里显式写的仓库 + 已选仓库
  看板已选仓库（board.sync.config.repo）？有 → 直接拉它，不再问
  sync.project 是 Projects v2 → 拉看板，过滤器 = 已选仓库 或 当前项目 origin
  sync.project 是仓库/仓库链接   → 拉那个仓库
  否则（仓库 issue 模式）：
        候选里的 checkout > 1
              → 插件发 sync-choose(sources)，页面弹出菜单（带过滤框和「当前项目」标记）
              → 选择后带 repo 再发一次，写进 board.sync.config.repo
        恰好 1 个 checkout → 自动选中并直接拉取
        一个 checkout 都没有 → 用 sync.repos（再没有 → NotConnected 提示去设置）
  github::run(board, now, repo_hint)
    1. 令牌在吗？（host::secret_is_set）      否 → 提示去 设置 › 插件 › 任务看板 › 密钥，不发请求
    2. project 设置为空？
         是 → run_repository_issues：
                repos = 已选仓库 或 当前项目 origin（checkout 优先；sync.repos 只在没有 checkout 时用）
                每个 repo：REPO_ISSUES_QUERY(after, OPEN+CLOSED)
                → parse_repository_issue → apply_issue
         否 → run_project：
                解析 (owner, number)；
                失败时若是 GitHub 仓库 URL / owner/repo → 按该仓库拉 issue，
                否则 → Config
                project_id 缓存命中？没有就 PROJECT_QUERY 解析一次并缓存
                过滤器 = 已选仓库，否则 sync.repos（同 owner 的 origin 作为兜底）
                ITEMS_QUERY(after) → parse_item → apply_issue
    3. 每页 save；读满 10 页 → truncated
    4. detach_missing：没见到的卡片标 detached（只对完整读完的来源）
    5. last_success_at = now，last_error = None
```

页面在过程中收到 `sync-start` / `sync-progress(page)` / `sync-done(计数)` 或 `sync-failed(原因)`；按钮同时显示「拉取中 · 第 N 页」。`init` / `state` 里带 `sync.repo` 与 `sync.sources`（每项有 `repo`、`label`、`current`、`checkout`），页面据此决定是否显示勾选按钮、菜单里哪一项打勾、哪一项标「当前项目」。

附加项目（Attach Project）不会成为独立的 `Project`：附加目录写在主项目的 `.openidea/workspace.json` 里（主目录永远在第一个），插件按这张清单逐个找 `owner/repo`——该目录如果正好也是一个打开的项目，就用 IDE 的 `vcs_remotes()`，否则读它的 `.git/config`（worktree 会顺着 `gitdir:` 再读一次）。读不到时菜单仍可手填。

**不再把「其他窗口打开的项目」当作候选**：看板属于它所在的项目，别的窗口开的是别的项目，把它们的 issue 拉进这个看板正是这次要修的问题。只有没有项目的窗口（全局看板）才把每个打开的项目当作候选。

**首次点击的目标是当前项目，不是设置里的仓库列表**：`sync.repos` 曾经被当成默认来源，于是给 A 项目填的列表会把别人的 issue 拉进 B 的看板。现在只要当前项目有 GitHub checkout 就只跟随它；`sync.repos` 只服务于「当前目录本身不是 GitHub 仓库」的情况（并仍在 Projects v2 模式下充当过滤器）。

## 3. 合并规则（幂等）

对每个 issue（`(repo, number)` 为键）：

| 情况 | 行为 |
|---|---|
| 没有卡片 | `board.import()`，写入 `external` 与指纹 |
| 有卡片、`local_hash` 匹配（用户没动过） | 覆盖 title / details / status，刷新指纹与 `remote_updated_at` |
| 有卡片、`local_hash` 不匹配（用户动过） | **不覆盖**，置 `conflict`，保存远端快照 |
| 有卡片、远端内容没变 | 什么都不写（同一份数据跑两遍结果相同） |
| 有墓碑且 `remote_updated_at <= 墓碑时刻` | 跳过 |
| 有墓碑但 GitHub 之后更新过 | 删墓碑，重新导入 |

**「变没变」比的是内容**，不是 `updatedAt`：拿远端 `(title, body, 映射后的列)` 与「上次知道的远端版本」比较——有快照就用快照，没有就用卡片当前字段（用户没动过时它们就是远端的）。这样给 issue 加个 label（会刷新 `updatedAt`）不会被当成内容变化而凭空制造冲突。

**「保留我的」是一道锁**：选过之后 `local_wins = true`，此后 GitHub 再改这个 issue 会**再次**问一遍，而不是静默覆盖用户写下的文字；快照留着，「采用 GitHub 的」始终一键可达。只有选「采用 GitHub 的」才解锁。

## 4. 列映射

**Projects v2 看板**：

`Todo` / `To do` / `Backlog` / `Next` / `Planned` / `New` → 待办；
`In Progress` / `In review` / `Doing` / `Review` / `Started` → 进行中；
`Done` / `Complete` / `Completed` / `Closed` / `Shipped` / `Released` → 已完成。

比较前 `trim` + 折叠空白 + 小写。Status 为空或选项名不认识时退回 issue 自身状态（`CLOSED` → 已完成，否则待办）。

**仓库 issue**：

`CLOSED` → 已完成；
`OPEN` 且标签（忽略大小写/空白）属于进行中集合 → 进行中；
其余 `OPEN` → 待办。

关闭的 issue 一律已完成，忽略它残留的「进行中」标签；`In Progress` 等标签只对 OPEN issue 生效。GraphQL 的 `repository.issues` 本身不含 Pull Request。

## 5. 边界与失败

| 边界 | 行为 |
|---|---|
| 10 页 / 一个仓库或项目 | `truncated`，页面提示再点一次 |
| 来源 > 1000 项 | 第一页 `totalCount` 就拒绝，不写任何卡片 |
| 单次请求 | 10 秒超时 |
| 401 / 403（非限流） | `Failure::Auth`：令牌不认 |
| 403 + `x-ratelimit-remaining: 0` | `Failure::RateLimit`：等额度重置 |
| 404 / GraphQL 找不到仓库 | `Failure::NotFound`：来源不存在**或令牌无权访问** |
| 403/429 | 同上 |
| 没填令牌 | 按钮提示去 设置 › 插件 › 任务看板 › 密钥，不发请求 |
| 没授权 `secrets` | 按钮直接提示去 设置 › 插件 授权（在 `Failure::Denied` 之前） |
| 没授权 `net:api.github.com` | `Failure::Denied`，提示去 设置 › 插件 |
| `sync.project` 是 GitHub 仓库 URL / `owner/repo`（不是项目） | 当作仓库 issue 来源，不再报 `Config` |
| `sync.repos` / `sync.project` 里是 `https://github.com/o/r`、issue URL 或 `.git` | 解析成 `owner/repo` 后使用 |
| `sync.project` 为空、没有 `sync.repos`、origin 也不是 GitHub | `Failure::NotConnected`，提示去设置 |
| `sync.project` 为空、项目有 GitHub checkout | 只拉该 checkout 的 issue；`sync.repos` 不参与 |
| 选了仓库（`sync.config.repo`） | 只拉该仓库，不再叠加 `sync.repos` 的其他条目 |
| 附加了多个目录（多个 checkout）、还没选过 | 返回 `sync-choose`，页面弹出菜单，不直接拉取 |
| 只有一个 checkout、还没选过 | 自动选中它（写进 `config.repo`）并直接拉取 |
| 非 `github.com` remote | 不当作来源，按未配置处理 |
| GraphQL 的 scope 错误 | `Failure::Auth`，提示换令牌 |
| 某个仓库读满 10 页 | 该仓库不参与 `detach_missing`，避免把没读到的卡片误标 detached |
| 网络错误 | `Failure::Network(reason)` |

失败时只写 `sync.last_error`，卡片与 `last_success_at` 一律不动。

## 6. 数据

```rust
Task.external: Option<External> {
    provider, repo, number, url, item_id,
    remote_updated_at, remote_status,
    local_hash,        // (title, details, status) 的 FNV-1a
    detached, conflict, local_wins, conflict_snapshot,
}
Board.sync: SyncState {
    config { project, repo_filter, repo, project_id, project_title, login },
    last_success_at, last_error,
    tombstones: [{ repo, number, at }],   // 上限 500
}
```

板子 `version` 升到 2；两个新字段都 `#[serde(default)]`，旧数据直接可读。`repair()` 会把 `repo` 空或 `number == 0` 的半坏外键降级成普通卡片。

仓库 issue 模式：`config.project` 保持为空、`project_id` 不缓存，`project_title` 写仓库列表用于按钮显示；`external.remote_status` 存 OPEN issue 的进行中标签（没有则为空），项目模式仍存 Status 名。设置页与工具栏菜单都是入口：菜单选择写进 `config.repo`（按看板记住，优先于 `sync.repos`）；清空 `sync.project` 会同时清掉 board 里缓存的项目，下一次入口立即切到仓库 issue 模式。

## 7. 权限与令牌存储

```toml
[capabilities]
required = ["storage", "project.read", "project.write"]
optional = ["ide.commands", "secrets", "vcs.read", "net:api.github.com"]

[[contributes.secrets]]
name = "github_token"
label = "GitHub token"
description = "…"
```

令牌是**声明式密钥**，不是设置项，也不由插件收集：

- **设置页**：`[[contributes.secrets]]` 让 **设置 › 插件 › 任务看板 › 密钥** 出现一个 password 字段（显示「已存储 / 未设置」，可替换、可移除）。用户只在这里填一次，跨重启、跨项目、跨插件更新保留。
- **存储位置**：值进**系统凭证存储**——Windows Credential Manager、macOS Keychain、Linux Secret Service。IDE 的 `.data/plugin-secrets.json` 只保存服务 id 与键名，不保存值。没有可用凭证存储时（例如无头 Linux），IDE 会把值落到 `.data/<plugin>/secrets.json`（权限仅当前用户）并在日志里警告；这是平台兜底，不是应用层加密。
- **加密**：IDE **不做额外的应用层加密**，依赖操作系统凭证存储的静态加密（Windows 由当前用户登录态的 DPAPI 保护，macOS/Linux 由钥匙串/Secret Service 保护）。所以令牌不能写进任何明文设置或项目文件，也不该进日志。
- **插件侧**：只能 `host::secret_is_set("github_token")` 判断有没有填，以及把 `{{secret:github_token}}` 放进请求头由 IDE 替换；插件进程**拿不到值**，看板 JSON、日志、设置项里都不会出现它。
- **生命周期**：`Disconnect GitHub` 删除令牌；GitHub 拒绝的令牌**不会**自动删除（用户去设置页替换）；卸载插件时 IDE 删除该插件的密钥。
- **Settings Sync** 只同步设置项，声明式密钥不在其中；令牌不会随设置仓库外流。
- **权限**：仓库 issue 模式只需要 `repo`（私有仓库）或 Issues 读权限；拉 Projects v2 看板时才额外需要 `read:project` / Projects 读权限。令牌描述里写明了两种模式的差别。

看板 JSON 里永远没有令牌（有一条测试断言存储中不含它）。

## 8. 测试

`cargo test` 131 个用例。GitHub 侧全部离线（`MockHost::on_fetch`）：

- 项目 URL / `owner/number` 解析；仓库 URL / issue URL / `owner/repo` 解析（项目 URL 与 GitLab/GHE 不认）
- 时间戳 `2024-01-01T12:00:00.123Z` / `+01:00` → UTC ms
- 列映射：项目 Status；仓库 issue 的 CLOSED/OPEN 与进行中标签
- 一页 → 建卡；翻页跟游标；同一份数据第二次不改动
- 就地更新；本地改动 + 远端改动 → 冲突 + 快照；两种和解都生效
- 「保留我的」之后再改一次 → 再次报冲突且本地文字还在；只有元数据变动不报
- 墓碑（含「GitHub 之后又动过」的复活）
- 移出来源 → detached 不删卡；关闭的 issue → Done，不算 detached
- 归档 / PR / Draft 跳过；项目模式的仓库过滤
- 项目解析一次并缓存标题
- 401 / 403 限流 / 404 / 未连接 / 无项目 / 超过 1000 项
- 仓库 issue 模式：单仓库、多仓库 `sync.repos`、没有仓库提示、超过上限拒绝、GraphQL scope 错误 → Auth
- 来源选择：设置里的仓库列表**不覆盖**当前项目的 checkout；附加了多个目录时只发 `sync-choose` 不拉取，选中后只拉选中的那个；菜单候选是「当前项目 + 附加目录」，别的窗口打开的项目不在其中；设置里的仓库（不是 checkout）只在没有 checkout 时作为来源
- 令牌：设置里没有 → 提示去设置页且不发请求；Connect 校验别名；401 后令牌仍保留（不自动删）
- 页面层：按钮拉取、连接、失败、冲突和解、中文提示、设置后点按钮即生效

浏览器侧（`scripts/interact.ps1`）：看板点云朵按钮会 post `sync-now` 并刷新卡片；详情对话框显示「来自 GitHub acme/api#41」，点「采用 GitHub 的」会 post `resolve-conflict` 并收起冲突块。

## 9. 已知未做

- 回写（本地拖列 → Projects v2 字段；仓库 issue 的 state/labels 回写）
- GHE：`net:setting:github.host`
- 自动轮询、按 label 过滤、一次拉取多个项目（菜单一次只选一个，选中的那个按看板记住）、`execute_at` ↔ 项目 Date 字段
- 项目里混有 PR 时只在客户端过滤（GraphQL 不支持按类型过滤 item）
