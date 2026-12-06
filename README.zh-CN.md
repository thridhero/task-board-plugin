# 任务看板 · Task Board

[English](README.md) | **简体中文**

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![OpenIDEA plugin](https://img.shields.io/badge/OpenIDEA-%5E1.18-4f46e5.svg)](https://github.com/l0ng-ai/openidea)

开源仓库：<https://github.com/thridhero/task-board-plugin>

一个活在 OpenIDEA 工具窗口里的本地任务看板：每张卡片有**标题 / 详情 / 状态**，点卡片从看板弹出一个**独立的详情窗口**（IDE 自己的对话框，可拉伸），可以给任务定一个**执行时间**，也可以一键**发送到 Agent**（预填新的 Agent 任务）。界面与命令全量本地化（中文 / English），跟随 IDE 语言和明暗主题。

<!-- 截图由 scripts/preview.ps1 生成在 screenshots/ 中 -->

| 文件 | 内容 |
| --- | --- |
| `screenshots/board-narrow-dark-zh.png` | 380×880、深色、中文界面：三列变成**竖排分组**（3 / 2 / 1 张），窄工具窗口里卡片不会被挤成一条；到期卡片带警示色细轨与「到期」标记，从 GitHub 拉来的卡片带 `acme/api#41` 引用和「两边都改过」标记。工具条保留「新建任务」、缩短的搜索框、到期计数以及拉取 / 清除 / 刷新三个图标按钮。 |
| `screenshots/board-wide-light-zh.png` | 1180×760、浅色、中文界面：同样六张卡片排成并排三列（每列 377 px）；到期的卡片在「待办」，GitHub 冲突卡片在「进行中」，已完成的在「已完成」。工具条是完整的搜索框与同一组图标按钮。 |
| `screenshots/board-wide-dark-en.png` | 同一块看板换到深色 + 英文目录：**New task**、**Todo / Doing / Done**、**Due·today …**、**Changed on both sides** 全是英文；卡片标题与详情保持原样（这里是中文），说明切换语言只换界面、不动数据。 |
| `screenshots/board-empty-dark-zh.png` | 380×880、深色、中文界面：空看板——居中的空状态标题与说明，下面是「新建任务」按钮；三列隐藏，工具条（新建任务、搜索框、图标按钮）仍在。 |
| `screenshots/board-menu-dark-zh.png` | 卡片右键菜单（172×139 px）：「查看详情 / 编辑 / 发送到 Agent」，分隔线后是危险色的「删除」；菜单贴着指针、保持在 380 px 窗口内、默认焦点在第一项，并在被打开的卡片上留强调色边框。 |
| `screenshots/detail-dark-zh.png` | 720×620、深色、中文界面：详情页的**预览**状态——标题、渲染后的 Markdown（标题、加粗、行内代码、三项勾选清单、链接、引用）以及就地显示的粘贴截图；随后是状态与执行时间字段，页脚是「发送到 Agent」（主按钮）与「删除」。 |
| `screenshots/detail-light-en.png` | 同一任务在 720×620、浅色 + 英文下：表单文案与按钮是英文，Markdown 内容仍是中文——语言只换界面、不改用户写的字；同一张粘贴截图照样内联显示。 |
| `screenshots/detail-new-dark-zh.png` | 720×620、深色、中文界面：空白的新建任务表单（编辑状态）——标题、详情输入框（下方是粘贴提示）、状态默认「待办」、执行时间留空，页脚是「新建任务」（主按钮）与「取消」；此时还没有时间戳和 GitHub 来源。 |

## 功能

- **位置**：工具窗口声明在**底部停靠区**（`location = "bottom"`），按钮默认落在左侧工具窗口栏的下段（也就是左下角），看板沿工作区底部展开；你把按钮拖到别处之后，IDE 会记住你自己的布局。
- **入口**：左下角工具窗口栏里的看板图标按钮（视图自带的按钮，不再占用顶部主工具栏），以及状态栏右下角常驻的 `共 N 个任务 · M 个到期`；首次激活还会弹一条一次性提示（带「打开看板」按钮）。Find Action 里 `Task Board: Open` 同样可用。
- **看板**：`待办 / 进行中 / 已完成` 三列。窄侧边栏（< 640px）自动改为竖排分组，不会把卡片挤成一条。
- **卡片**：标题（最多两行）、详情预览、执行时间、到期标记、已发送标记。左侧细轨的颜色表示状态，到期时变为警示色。
- **卡片右键菜单**：在卡片上右击（键盘用 `Shift+F10`）弹出看板自己画的菜单——**查看详情 / 编辑 / 发送到 Agent / 删除**，不使用浏览器自带的右键菜单；卡片外的区域仍然保留系统菜单。菜单会贴着指针、在窗口边缘自动翻折；`Esc` 关闭，`↑`/`↓` 选择。删除会弹出看板自己的**确认弹窗**：写明要删除哪张卡片，默认焦点在「取消」，`Esc` 或点遮罩都能取消；发送成功会像详情窗口里一样给卡片打上「已发送」。
- **详情在独立窗口里**：点卡片（或回车，或右键菜单的「查看详情」）从看板**弹出对话框**（`contributes.dialogs`，API 1.18）——IDE 自带的标题栏、关闭按钮、`Esc` 和拉伸把手，默认 720×620，可拉大，位置和大小由平台记住。菜单里的「编辑」打开同一个表单，但详情直接进入可输入状态。标题、详情、状态、执行时间**改动即时保存**，没有「保存」按钮。详情支持 **Markdown**（见下）。
- **粘贴截图**：在详情里 `Ctrl+V` 直接粘贴图片（截图、复制的图），自动缩到 1600px、存进插件私有目录、预览里立刻显示，发送到 Agent 时把图片的**文件路径**交给 Agent。一个任务最多 4 张，单张 ≤ 300 KB（见下）。
- **引用项目文件**：在详情里输入 `@` 打开项目文件列表，继续输入即可筛选；`↑`/`↓` 移动，`Enter`/`Tab` 插入 `@相对路径 `（与 Agents 输入框的引用格式一致），`Esc` 关闭。列表每个对话框只向插件取一次，筛选在页面内完成。
- **拖拽**：在 `待办 / 进行中 / 已完成` 三列内和列之间拖动卡片改状态、改顺序（三列都是放置区，列内也能重排）。拖动时源卡片变成虚线空槽，被拖起的卡片带阴影和轻微倾斜；指针进入目标列时整列背景高亮、外框变虚线，并有一条吸附线指出松手后会插到哪两张卡片之间；松手后卡片回弹落位，位置写进看板数据，重启插件后保持。也可以打开对话框改状态（键盘可达，改状态时卡片追加到新列末尾）。
- **执行时间**：任意时刻，到点由插件提醒（见下）。
- **发送到 Agent**：在卡片右键菜单或详情窗口里点「发送到 Agent」，把 `标题 + 空行 + 详情` 交给 IDE 的 `agents.newTask`，在 Agent 面板里生成一条**已预填**的新任务，你确认后再发送。
- **搜索 / 刷新 / 清除已完成 / 从 GitHub 拉取**：工具条上的输入框与图标按钮；云朵按钮拉取 GitHub，旁边的勾选按钮用来选择哪个仓库（见下）。
- **状态栏**：右下角常驻 `共 N 个任务 · M 个到期`，点击打开看板。
- **全量本地化**：视图标题、命令、对话框标题、通知按钮、状态栏、网页文案全部来自 `locales/<tag>.json`；页面文案由插件下发的字典渲染。切换 IDE 语言后，最迟下一次检查（≤ 60 秒）或下一次操作时生效，无需重开看板或对话框。

## 命令

在 Find Action（`Ctrl+Shift+A`）里以 `Task Board` 分组出现，也可绑定快捷键：

| 命令 | 作用 |
| --- | --- |
| `Task Board: Open` | 打开看板；带任务 id 时同时弹出该任务的详情对话框 |
| `Task Board: New Task` | 打开看板并弹出新建任务的对话框 |
| `Task Board: Send to Agent` | 发送指定任务（通知按钮用它） |
| `Task Board: Snooze 10 Minutes` | 顺延指定任务 10 分钟 |
| `Task Board: Snooze All Due` | 顺延当前所有到期任务 10 分钟 |
| `Task Board: Pull GitHub Issues` | 拉一次 Projects v2 看板或仓库 issue（工具条上的云朵按钮就是它） |
| `Task Board: Connect GitHub` | 校验存在 **设置 › 插件 › 任务看板 › 密钥** 里的令牌，并记下 GitHub 登录名 |
| `Task Board: Disconnect GitHub` | 删除已保存的令牌；卡片留在看板上，只是不再同步 |

## 从 GitHub 拉取

工具条右侧的云朵按钮**按一次拉一次**，不做后台轮询。

- **连接**：令牌是一个**声明的密钥（secret）**，在 **设置 › 插件 › 任务看板 › 密钥** 里填写（就在来源设置同一页；字段显示「已存储 / 未设置」，可以替换或移除）。classic PAT 需要 `repo` 权限（只有拉 Projects v2 看板时才加 `read:project`）；fine-grained 令牌需要 Repository › Issues: Read（只有项目模式才加 Organization › Projects: Read）。值进**系统凭证存储**（Windows 凭据管理器 / macOS 钥匙串 / Linux Secret Service），**不进 `settings.json`、不进看板文件、不进日志**；请求头里由 IDE 替换 `{{secret:github_token}}`，插件本身从来看不到它。**Connect GitHub**（以及第一次点按钮）只用来确认令牌属于谁；没有令牌时按钮会直接告诉你该去哪里填。密钥属于 IDE 用户而不是项目：一个令牌服务所有项目。
- **来源**：拉取的是**看板所在的当前项目**的 issue（读它这个 GitHub checkout 的 `origin`，也就是仓库的 `/issues` 页面）。`sync.repos` 只在当前项目**本身不是 GitHub 仓库**时作为来源。填上 Projects v2 看板链接或 `owner/number`，则拉取那个**看板**（跨多个仓库的看板会被收窄到当前项目）；填仓库链接或 `owner/repo`，则拉取该仓库的 issue。Git 只给出仓库，给不出项目编号；没关联到仓库的看板必须显式填写。
- **附加项目（Attach Project）**：附加目录属于同一个项目，所以按钮**先问一次**而不是猜：菜单里列出当前项目与它的附加目录（当前项目在最前并标「当前项目」），还有**过滤框**收紧长列表。选择**按看板记住**，之后点云朵就跟随那个项目，不会悄悄拉成别的项目；云朵旁边的勾选按钮随时可以重新打开菜单。IDE 没暴露出来的 checkout，可以在菜单输入框里填 `owner/repo` 或仓库链接。
- **列**：Projects v2 看板用它的 `Status` 单选项——`Todo`/`Backlog` → 待办，`In Progress`/`In review` → 进行中，`Done` → 已完成；选项名比较时忽略大小写和多余空格。仓库 issue 用自己的状态：`CLOSED` → 已完成，`OPEN` → 待办；OPEN 且带 `In Progress`/`Doing`/`In review` 标签 → 进行中。
- **只拉 issue**：仓库 issue 连接本身不含 Pull Request；项目看板模式会跳过 Pull Request、DraftIssue 和已归档条目。
- **你的改动不会被覆盖**：插件记住每张卡片上次同步后的指纹。你改过标题/详情/列，GitHub 又改过同一个 issue 的**内容**时，卡片打上「两边都改过」，内容保持**你的版本**，详情里给「保留我的 / 采用 GitHub 的」两个按钮。选了「保留我的」之后，GitHub 再改这个 issue 会**再问一次**，而不是悄悄覆盖你写的字；只有「采用 GitHub 的」才解锁。只改标签之类的元数据不会制造冲突。
- **删掉的卡片不会被拉回来**：本地删除会留一条墓碑；GitHub 之后又更新了这个 issue（重开、改标题…）才会重新导入。
- **移出来源的卡片留在看板上**，标「已不在该项目中」并停止同步，不会消失；关闭的 issue 不算“消失”，会移到「已完成」。
- **配额与上限**：一个仓库一次最多读 10 页（每页 100 个 issue）；来源超过 1000 项会直接拒绝并提示缩小范围；单次请求超时 10 秒。GraphQL 配额 5000 点/小时，一次点击通常只花几个点。
- 令牌失效、来源无权访问、限流，都会在按钮提示里给出一句能读懂的话，看板数据一律不动。

## 详情支持 Markdown

详情字段按 Markdown 渲染，对话框里「预览 / 编辑」两种模式可切换：

- 有内容的详情默认显示**预览**；点预览区、或按「编辑」进入编辑；点「预览」先把改动存库再渲染。
- 支持的语法：`#`～`####` 标题、段落与换行、`**粗体**`、`*斜体*`、`~~删除线~~`、`` `行内代码` ``、围栏代码块（```` ``` ````，可带语言标注）、`[文字](https://…)` 链接、有序/无序列表、`- [ ]` / `- [x]` 复选框、`>` 引用、`---` 分隔线。
- **复选框可以直接点**：在预览里点一下，源码里对应的那一行会从 `[ ]` 变 `[x]`（或反过来）并立即保存——适合把验收标准写成清单。
- **链接会用 IDE 的浏览器打开**：点击预览里的链接，页面把 URL 交给插件，插件调用 `host::open_url`。只放行 `http` / `https`，`javascript:`、`file:` 等只作为文字显示。
- **安全**：页面在沙箱帧里渲染自己写的 Markdown，所有内容先转义再生成标记；`<img onerror=…>`、`<script>` 之类只会显示成文字。渲染器是本地的 `web/markdown.js`（不联网、不引入第三方库）。
- 卡片上的详情预览仍是**纯文本**：`web/markdown.js` 的 `plain()` 去掉标记后截取一行，卡片不会被撑高。
- 发送到 Agent 时**保留原始 Markdown**（Agent 读 Markdown 比读纯文本更顺）。

## 粘贴截图

在详情输入框里 `Ctrl+V` 粘贴一张图片（系统截图、复制的图、网页上复制下来的图）即可：

- **自动缩小**：长边缩到 1600px 以内，再逐步压到 300 KB 以内（都是本地 canvas，不联网）。屏幕截图里的文字仍然清晰。
- **存在插件自己的私有目录**（`host::fs::plugin_dir()`，API 1.3，随插件安装/卸载、不随项目，**不需要任何文件权限**），文件名形如 `shot-<任务 id>-<时间>.png`。
- **详情里写的是紧凑引用**：`![截图](open-task:shot-1-1764...png)`，所以 `details` 仍然很小，看板的快照不会被图片拖大。
- **预览里直接显示**：打开任务时插件把图片读回来，按 `data:` URL 交给页面；`web/markdown.js` 只认插件给过的引用，别的东西（`http(s)` 图片、别的 `open-task:` 名）既不会联网也不会被加载，缺图时显示「截图已不在」。
- **粘贴时就地插入**：光标位置、独立一行；原本在「预览」模式会先切到编辑、插完再切回预览并保存。页面上有「用 Ctrl+V 直接粘贴截图」的提示。
- **发送到 Agent**：Agent 只收文本，所以引用会被替换成文件的**绝对路径**——`[screenshot: C:\…\shot-1-…png]`，Agent 可以用它自己的读文件工具打开这张图。这是平台能给的最近一步：`agents.newTask` 没有附件通道。
- **限制**：单张 ≤ 300 KB（超过就继续缩，缩到 240×160 还不行就拒绝并提示）、每个任务 ≤ 4 张（新人表单同样计 4）。插件也自己再数一遍，不依赖页面自觉。
- 删掉任务不会回收图片文件；它们留在私有目录里，卸载插件时随之删除。

## 为什么详情是独立窗口

看板是**底部工具窗口**，高度通常只有 380px 左右，表单塞在里面会挤成一行。所以详情表单放进了 IDE 自己的对话框（`[[contributes.dialogs]]`，API 1.18）：

- 平台提供标题栏（标题来自字典，中文显示「任务详情」）、关闭按钮、`Esc`、右下角拉伸把手；默认 720×620，可拉大到 1600×1200，平台记住你最后给的大小。
- 插件用 `host::reveal_view("detail")` 打开它；已经打开时再 reveal 只会把它提到前面，所以插件会先把新任务**推给已打开的页面**，点另一张卡片就直接切内容。
- 页面和插件之间还是同一套 JSON 消息，页面额外能用 `openidea.dialog.close()` 自己关窗（删除任务后就这么关）。
- 对话框关闭时插件收到 `closed` 视图事件，随即清掉「当前任务」，下次打开是一张干净的表单。
- 一个窗口同时只有一个详情对话框；它属于打开它的那个窗口。
- 卡片拖拽改状态仍然留在看板上；在对话框里也能改状态。

## 执行时间与提醒

- 插件通过 `on-schedule:60` **每 60 秒**检查一次（这是平台允许的最小周期），所以到点误差不超过 1 分钟。
- 到期时弹出一条通知：
  - 只有 1 个任务到期：正文是任务标题，按钮为 `发送到 Agent` / `10 分钟后提醒` / `打开看板`；
  - 多个任务同时到期：一条聚合通知，按钮为 `打开看板` / `全部顺延 10 分钟`。
- 同一个任务只提醒一次；改了执行时间或顺延后会再次提醒。状态为「已完成」的任务不会提醒。
- IDE 关着的时候到点的任务，下次启动后的第一次检查会补提醒。
- **为什么不是自动运行**：`Event::Scheduled` 没有窗口上下文，插件无法在该时刻调用 IDE 动作；而且平台也没有「插件直接启动一个 Agent 任务」的接口——`agents.newTask` 只会打开并预填新任务页面。所以到点做的是「通知 + 一键发送」。任务被发送后会记录发送时间，卡片上显示「已发送」。

## 数据与权限

- 任务存在**项目里**：`<项目根>/.openidea/open-task/board.json`，一个项目一份，最多 500 个任务。写入用 `project.write`（它会创建缺失的 `.openidea/open-task/` 目录），**卸载插件不会删它**；重装后打开同一个项目，看板就回来。文件在项目里，会随项目同步/提交，不想进 Git 就在 `.gitignore` 里忽略它。
- 没有打开项目的窗口仍用插件存储（`storage`，键 `board`）。升级后第一次在某个项目打开看板时，旧的全局看板会**导入这个项目并删除全局副本**；之后以项目文件为准，别的项目从空看板开始。状态栏和定时提醒这类后台检查只读取磁盘上已有的看板：不会把旧看板导入到某个没打开过看板的项目。
- 截图仍在插件私有目录（`host::fs::plugin_dir()`，名字 `shot-<任务 id>-<时间>.png`），跨重启/更新保留，但**卸载插件会一起删除**；看板文件里只有紧凑的 `open-task:` 引用，截图丢了预览会显示「截图已不在」。
- 权限：`storage`、`project.read`、`project.write` **必需**（`project.write` 是**高风险**：允许插件在项目内创建/替换文件）；`ide.commands`、`secrets`、`vcs.read`、`net:api.github.com` 是**可选**。拒绝 `ide.commands` 时看板照常可用，只是发送按钮会提示去 **设置 › 插件** 授权；不授权 `net:api.github.com` 或 `secrets`，GitHub 按钮会提示缺哪个授权而不是重试轰炸。
- 令牌通过声明的密钥存在**系统凭证存储**里；`settings.json` 和看板文件都不会有它——看板文件只保存仓库名、issue 编号和来源名称。它跨重启、跨插件更新保留，卸载插件时才删除。
- 没有打开项目时无法发送（Agent 任务属于项目），插件会明确提示且不会把任务标成已发送；没有项目时看板用全局的那一份，不随项目切换。
- 多窗口：每个窗口的页面持有自己的快照；每次操作都会重读存储，因此写入一致，但另一个窗口的画面要靠「刷新」按钮或重开看板同步。远程项目的插件跑在服务端，其存储也在服务端。

## 安装

四种方式任选：

1. **从插件市场安装**（社区登记仓库收录该版本后）：打开 **设置 › 插件 › 市场**，搜索 **Task Board** 安装，后续更新也走这里。
2. **链接开发目录（推荐给开发）**
   ```powershell
   scripts\build.ps1
   scripts\link.ps1
   ```
   然后在 IDE 里 **设置 › 插件** 点 **Reload**。之后每次改完 `scripts\build.ps1` 再 Reload 即可。
   `scripts\link.ps1 -Remove` 取消链接。
3. **从磁盘安装**：**设置 › 插件 › 齿轮菜单 › 从磁盘安装插件…**，选择本文件夹（需要已存在 `dist/plugin.wasm`）。
4. **插件包**：
   ```powershell
   scripts\pack.ps1
   ```
   产出 `dist/thridhero.open-task-<version>.oiplugin`（未签名，安装时 IDE 会提示）。市场用的签名包由 `openidea-plugin pack` 生成（见[发布](#发布)）。**更新**：改完代码把 `plugin.toml` 的 `version` 递增，再 `pack` 并重新安装即可（同一版本号重复安装可能被拒）。

## 构建与测试

```powershell
scripts\build.ps1            # cargo test，然后 dist/plugin.wasm
scripts\build.ps1 -SkipTest
```

- 工具链：`cargo +1.96.0`。本机默认 `stable` 是 1.81，既没有 `wasm32-wasip2` 也没有 `edition 2024`。
- 依赖：SDK 来自 OpenIDEA 的 tag `v0.1.55`（插件 API 1.18，与本机 OpenIDEA 0.1.56 匹配）。首次构建需要 cargo 能拿到该仓库；之后走本地缓存（脚本默认 `--offline`）。没有缓存或没有网络时，用 `-SdkPath <sdk 目录>`，脚本会把包复制到临时目录、改用本地 SDK 构建，不修改仓库里的 `Cargo.toml`。
- 测试：`cargo +1.96.0 test`（125 个用例，含 MockHost 行为测试：对话框的打开/切换、卡片菜单的查看/编辑/发送/删除、关闭后不再串数据、Markdown 链接只放行 http(s)、截图落到私有目录并在预览里回读、非图片/超限/超额被拒、发给 Agent 的文本换成文件路径；GitHub 一侧用 `MockHost::on_fetch` 桩掉整个 GraphQL 层：分页、幂等、本地改动不被覆盖、「保留我的」之后的再询问、墓碑、移出项目、401/403/429/404、超过 1000 项被拒、设置后点按钮即生效、仓库 issue 拉取（状态/标签映射、多仓库 `sync.repos`、选中的仓库替换设置列表、项目设置里误填仓库链接、关闭的 issue 不算 detached、上限、没有仓库）与 Projects v2 拉取；也会检查两个页面用到的每个 `ui.*` 键在中文目录里都有译文、且目录里没有没人用的 `ui.*` 键，以及清单声明了代码引用到的每个命令、能力与设置）。页面侧另有 `node dev\markdown-test.mjs`（38 项渲染/转义/截图引用检查）与 `scripts\interact.ps1`（真实浏览器里跑两个页面的完整交互，含右键菜单、模拟粘贴与冲突处理）。

## 发布

社区市场通过 [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins) 登记：用发布者私钥签名的包挂在 GitHub Release 上，再由一个 PR 固定它的下载地址与 SHA-256。发布者是 `thridhero`，因此插件 id 为 `thridhero.open-task`（插件 id 必须带发布者前缀）。

```powershell
# 每次发布，在仓库根目录执行（私钥只在仓库之外创建过一次）：
scripts\build.ps1
openidea-plugin pack . --key <thridhero.key 的路径> --publisher thridhero --out dist\thridhero.open-task-0.2.10.oiplugin
openidea-plugin check dist\thridhero.open-task-0.2.10.oiplugin
shasum -a 256 dist\thridhero.open-task-0.2.10.oiplugin
```

把包挂到与版本对应的 Release（`v0.2.10`），再往登记仓库的 `plugins/thridhero.open-task.toml` 增加一条 `[[versions]]`，写上包的下载地址与 SHA-256。`publishers/thridhero.toml` 里已经登记了这把公钥。私钥和 `.oiplugin` 包都不要提交进仓库。

## 页面与 Dev 脚本

插件代码与网页之间只有 JSON 消息（`openidea.postMessage` / `host::post_view_message`）。两个页面（看板 `index.html` 与对话框 `detail.html`）都在沙箱帧里运行：不透明源、无网络、无 localStorage、`alert/confirm/prompt` 被禁用——因此看板的删除用页面自己画的确认弹窗（默认聚焦「取消」，`Esc` 可取消；详情页仍是两次点击确认），卡片右键菜单也由页面自己画（卡片外仍交给系统菜单），所有文案来自插件字典，主题来自 `--openidea-*` 变量。

| 脚本 | 作用 |
| --- | --- |
| `scripts/preview.ps1` | 用 `dev/preview.js`（替代 IDE 桥的桩）渲染两个页面，并用 DevTools 协议在真实视口尺寸下截图到 `screenshots/` |
| `scripts/probe.ps1 -Page board\|detail` | 测量页面：列宽、是否溢出、屏幕上的文案、主题色、对话框里的 Markdown 块数；加 `-Menu` 会先打开卡片右键菜单，同时报告菜单位置与文案。用于无法看图时的验收 |
| `scripts/interact.ps1 -Page board\|detail` | 在真实浏览器里跑交互：看板（新建、点卡片要对话框、**右键菜单的详情/编辑/发送 Agent/删除确认弹窗/键盘 Shift+F10**、拖拽改状态与列内重排、过滤、清除已完成、**仓库菜单与拉 GitHub**）与对话框（改状态、勾选复选框、点链接、**模拟粘贴截图**、**处理冲突**、Esc 前先存、发送、二次确认删除、新建） |
| `node dev\markdown-test.mjs` | 不启浏览器直接检查 Markdown 渲染器：每种语法、`<script>` 转义、只给 http(s) 做链接、复选框回写、截图引用只认插件给过的名字 |
| `node dev\layout.mjs` | 连上预览页打印每个元素的实际坐标（标题、预览区、页脚按钮…），截图之外的布局证据 |

这些脚本只用于开发，不属于插件包（`pack.ps1` 不会打包它们）。

## 目录

```
open-task/
├─ plugin.toml            清单：视图、对话框、命令、状态栏、能力、设置、密钥、activation
├─ settings.json          设置页的 schema：sync.project / sync.repos
├─ Cargo.toml             组件 crate（SDK tag v0.1.55，edition 2024）
├─ src/
│  ├─ lib.rs              插件实现：命令、调度、看板/对话框消息、状态栏、截图粘贴、同步入口
│  ├─ model.rs            Task/Status/Board：校验、到期判定、限额、id、外键、墓碑、指纹
│  ├─ github.rs            GitHub 拉取：仓库 issue 与 Projects v2、GraphQL、列映射、合并与冲突
│  ├─ store.rs            storage 读写与损坏恢复
│  ├─ i18n.rs             目录、语言解析、页面字典
│  ├─ protocol.rs         两个页面↔代码的 JSON
│  ├─ dispatch.rs         发送到 Agent 与顺延
│  ├─ shots.rs            截图的私有文件、引用、回读与给 Agent 的路径
│  └─ base64.rs           粘贴图片的 base64（不引依赖）
├─ web/                   index.html + app.js（看板）、detail.html + detail.js + dialog.css（对话框）、
│                         style.css（共用控件与 Markdown）、markdown.js（无框架、无构建步骤）
├─ locales/               en.json、zh-CN.json（同一套键）
├─ icons/                 包图标（明/暗）与视图图标
├─ dev/                   preview.js 桩、probe.mjs、layout.mjs、interact*.mjs、markdown-test.mjs、inspect.py（仅开发）
├─ scripts/               build / link / pack / preview / probe / interact
└─ dist/plugin.wasm       构建产物
```

## 限制

- **插件不能替你"默认展开"工具窗口**：IDE 的工具窗口是否打开由用户控制，插件的 `reveal_view` 必须有窗口上下文，而启动激活时没有窗口，manifest 也没有"默认打开"字段。所以：打开一次之后 IDE 会记住，下次启动就默认在底部展开；在那之前用左下角的工具窗口按钮、状态栏条目或通知里的按钮打开。
- **详情对话框也需要一次窗口上下文**：点卡片、命令、通知按钮都有窗口，所以都能打开；但插件无法在没有任何窗口时凭空调出对话框。
- 到点提醒的精度是 1 分钟（平台的下限），且只能「通知 + 一键发送」，不能无人值守启动 Agent。
- 发送依赖 IDE 动作 `agents.newTask`（预填），最终由你在 Agent 面板确认发送；它只收文本，所以截图以**文件路径**交给 Agent，附件形态的平台通道还不存在。
- 任务在该 IDE 配置下只有一块；未做多板、按项目分板。列内顺序是手动持久化的，但不是全局自由排序：同一列内按 `order` 排序，旧看板首次读取时按原来的「执行时间 → 创建时间」顺序补上 `order`。
- **GitHub 是单向的**：只拉不写。本地拖列、改标题不会回写到 GitHub 的 Status 或 issue（回写需要 `project` 写权限，留作后续）。
- **同步只在你点按钮时发生**：没有后台轮询，IDE 关着时不会拉取。
- 多窗口不实时推送画面更新（每次操作都重读存储，写入是一致点）。
- 一个窗口同时只有一个详情对话框；对话框属于打开它的那个窗口。
- 删除任务不会删除已保存的截图文件（私有目录随插件卸载一起删除）。

## 加一门语言

1. 复制 `locales/zh-CN.json` 为 `locales/<tag>.json` 并翻译；
2. `src/i18n.rs` 里给 `Lang` 加一个成员、`source()` 与 `lang_for()` 各加一行；
3. `cargo test` 会校验两份目录的键完全一致。

## 参与

Issue 和 PR 都欢迎。提交前请先本地跑一遍：

```powershell
scripts\build.ps1          # cargo test + dist/plugin.wasm
node dev\markdown-test.mjs # Markdown 渲染器
```

改动页面或交互时，再用 `scripts\preview.ps1` / `scripts\interact.ps1` 验收截图与交互。提交信息用一句话说清「改了什么、为什么」，不要在 PR 里带上 `target/`、`build-target/`、`dist/` 等构建产物。

## 许可

本项目以 [MIT License](LICENSE) 开源，Copyright (c) 2026 open-task contributors。
