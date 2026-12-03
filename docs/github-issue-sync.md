# GitHub Issue → Task Board 同步（已实现）

状态：已实现（v0.2.0）
交互：工具栏上一个**云朵按钮**，点一次拉一次；另有 `Task Board: Pull GitHub Issues` 命令。
列来源：GitHub Projects v2 的 `Status` 单选项。

> 实现落在 `src/github.rs`（拉取与合并）、`src/model.rs`（外键、墓碑、指纹）、
> `src/lib.rs`（`sync-now` / `connect-github` / `disconnect-github` 三个命令）、
> `web/app.js`（按钮与卡片徽标）、`web/detail.js`（来源行与冲突按钮）。

---

## 1. 与草案的差异

起草时按「设置页填项目 + 按钮触发」设计，实现时被平台事实修正了三处：

| 草案 | 实际 | 原因 |
|---|---|---|
| 项目编号只在设置里 | 设置优先，为空时用当前项目的 `origin` 派生并存入看板 | 插件**没有写设置的 API**，连接时就近推导一个默认值；设置页非空时覆盖它 |
| 未连接时按钮隐藏 | 按钮**始终可见**，未连接时点击转为「连接」 | 隐藏会让纯本地用户永远找不到这个功能；一个按钮承担两个状态更省地方 |
| 冲突只保留本地 + 标记 | 冲突**同时保存远端快照** | 「采用 GitHub 的版本」不该再发一次请求去取回被覆盖的内容 |

另外 `net:setting:<key>`（企业版自定义 host）没有做：github.com 足够，留作 P1。

---

## 2. 一次点击做了什么

```
board 页面 → {op: "sync-now"}
  github::run(board, now, repo_hint)
    1. 令牌在吗？（host::secret_is_set）      否 → NotConnected，提示去设置
    2. project 解析成 (owner, number)         失败 → Config
    3. project_id 缓存命中？没有就发 PROJECT_QUERY 解析一次并缓存
    4. 仓库过滤：设置的值 / 当前 origin / 不过滤
    5. 循环：ITEMS_QUERY(after) → apply_issue 逐条合并 → 每页 save()
             直到 hasNextPage=false 或读满 10 页（truncated）
    6. detach_missing：这一轮没见到的卡片标 detached（不删）
    7. last_success_at = now，last_error = None
```

页面在过程中收到 `sync-start` / `sync-progress(page)` / `sync-done(计数)` 或 `sync-failed(原因)`；按钮同时显示「拉取中 · 第 N 页」。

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

`Todo` / `To do` / `Backlog` / `Next` / `Planned` / `New` → 待办；
`In Progress` / `In review` / `Doing` / `Review` / `Started` → 进行中；
`Done` / `Complete` / `Completed` / `Closed` / `Shipped` / `Released` → 已完成。

比较前 `trim` + 折叠空白 + 小写。Status 为空或选项名不认识时退回 issue 自身状态（`CLOSED` → 已完成，否则待办）。

## 5. 边界与失败

| 边界 | 行为 |
|---|---|
| 10 页 / 一次 | `truncated`，页面提示再点一次 |
| 项目 > 1000 项 | 第一页 `totalCount` 就拒绝，不写任何卡片 |
| 单次请求 | 10 秒超时 |
| 401 / 403（非限流） | `Failure::Auth`：令牌不认 |
| 403 + `x-ratelimit-remaining: 0` | `Failure::RateLimit`：等额度重置 |
| 404 | `Failure::NotFound`：项目不存在**或令牌无权访问**（GitHub 两者同码） |
| 403/429 | 同上 |
| 没授权 `net:` / `secrets` | `Failure::Denied`，提示去 设置 › 插件 |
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
    config { project, repo_filter, project_id, project_title, login },
    last_success_at, last_error,
    tombstones: [{ repo, number, at }],   // 上限 500
}
```

板子 `version` 升到 2；两个新字段都 `#[serde(default)]`，旧数据直接可读。`repair()` 会把 `repo` 空或 `number == 0` 的半坏外键降级成普通卡片。

## 7. 权限

```toml
required = ["storage"]
optional = ["ide.commands", "secrets", "vcs.read", "net:api.github.com"]
```

令牌由 `host::input` 收，存进 `secrets`，请求头写 `{{secret:github_token}}` 由 IDE 替换。看板 JSON 里永远没有令牌（有一条测试断言存储中不含它）。

## 8. 测试

`cargo test` 94 个用例。GitHub 侧全部离线（`MockHost::on_fetch`）：

- 项目 URL / `owner/number` 解析、origin 解析 `owner/repo`
- 时间戳 `2024-01-01T12:00:00.123Z` / `+01:00` → UTC ms
- 列映射与状态兜底
- 一页 → 建卡；翻页跟游标；同一份数据第二次不改动
- 就地更新；本地改动 + 远端改动 → 冲突 + 快照；两种和解都生效
- 「保留我的」之后再改一次 → 再次报冲突且本地文字还在；只有元数据变动不报
- 墓碑（含「GitHub 之后又动过」的复活）
- 移出项目 → detached 不删卡
- 归档 / PR / Draft 跳过；仓库过滤
- 项目解析一次并缓存标题
- 401 / 403 限流 / 404 / 未连接 / 无项目 / 超过 1000 项
- 页面层：按钮拉取、连接、取消、失败、冲突和解、中文提示、设置后点按钮即生效

浏览器侧（`scripts/interact.ps1`）：看板点云朵按钮会 post `sync-now` 并刷新卡片；详情对话框显示「来自 GitHub acme/api#41」，点「采用 GitHub 的」会 post `resolve-conflict` 并收起冲突块。

## 9. 已知未做

- 回写（本地拖列 → `updateProjectV2ItemFieldValue`），需要 `project` 写权限
- GHE：`net:setting:github.host`
- 自动轮询、多项目、label 过滤、`execute_at` ↔ 项目 Date 字段
- 项目里混有 PR 时只在客户端过滤（GraphQL 不支持按类型过滤 item）
