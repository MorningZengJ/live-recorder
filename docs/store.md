# GitHub 插件商店

## 发现机制

插件商店首版对接 GitHub：

- 打开插件商店即自动加载列表，不需要先输入关键词或点击搜索；支持附加关键词过滤（仓库名、简介、README）。
- 公开仓库（`topic:live-recorder-plugin is:public`）按每页 20 个分页展示；私有仓库（`topic:live-recorder-plugin is:private`，需要 Token 可访问）置顶显示在公开分页区域上方，不参与分页。
- 有 Token 时通过 GitHub GraphQL 只读查询各仓库 Release 中 `live-recorder-plugin.zip` 资产的累计 `download_count`（最多取最新 100 个 Release），公开和私有仓库均按“下载数降序、Star 降序”排序；无 Token 时无法使用 GraphQL，公开仓库回退为 Star 降序并隐藏下载数。
- 每次搜索最多取前 100 个公开候选仓库和前 100 个私有仓库参与排序；超过时界面会提示仅对前 100 个结果排序。
- 过滤 archived / fork 仓库（搜索结果层面）。
- 直接输入 `owner/repo`、`github.com/owner/repo` 或 `https://github.com/owner/repo` 会跳过 topic 搜索，直接查询单个仓库；未添加 topic 的私有仓库也可以通过这种方式安装。
- 请求由 Rust 后端发起，不经过 WebView，避免 CORS 暴露 Token。

私有仓库要出现在商店搜索结果中，需要同时满足：Token 对该仓库有读取权限、仓库添加了 `live-recorder-plugin` topic、仓库发布了包含 `live-recorder-plugin.zip` 的 Release。只缺 topic 时，直接输入 `owner/repo` 或仓库网址即可查看和安装；保存或清除 Token 后应用会清空商店缓存并立即重新执行当前搜索、回到第 1 页。

## 缓存与刷新

- 商店的搜索结果按「登录态 + 查询词 + 页码」持久化缓存到应用数据目录的 `store-cache.json`（最多保留约 100 条），进入商店、提交搜索和翻页时都会先立即展示缓存，再在后台刷新并静默替换。安装状态不写入缓存，读取时按当前已安装插件重新叠加。
- 打开应用后会在后台静默刷新默认列表并更新缓存；进入商店页时如缓存已超过 5 分钟也会触发后台刷新。同一登录态、查询词与页码 5 分钟内只刷新一次（成功或失败都计入节流），并发请求会合并为一次 GitHub 请求。
- 后台刷新失败时，已有缓存会继续展示且不弹出错误；只有完全没有缓存可用时才显示错误面板。错误面板的重试、Token 变更会强制立即刷新。
- 缓存条目按当前 Token 派生出的不可逆范围标识隔离，不写入原始 Token；更换或清除 Token 会删除缓存文件，并阻止在途的旧 Token 请求把结果写回。

## 插件图标

- 商店卡片展示插件自己的图标，而不是 GitHub 作者头像。
- 图标取自仓库默认分支根目录 `live-recorder-plugin.json` 的 `icon` 字段所指向的图片（须为相对路径，支持 png / jpg / jpeg / svg / webp，单张不超过 1 MB）。
- 未配置 Token 时通过 `raw.githubusercontent.com` 读取（不占用 GitHub API 配额）；配置 Token 时通过 GitHub Contents API 读取，因此私有仓库也能显示图标。
- 图标按仓库缓存在数据目录的 `store-icons.json`（24 小时有效，包含“无图标”的负缓存）。取不到或格式不支持时卡片显示默认占位图标，不会回退到作者头像。

## 定期检查更新与更新说明

- 后台调度线程在应用启动时检查一次已安装商店插件的更新，之后每 6 小时检查一次（应用在托盘运行期间同样生效）；检查结果保存在内存快照中，已安装插件集合或 Token 变化时会重新检查，并通过 `store://updates` 事件推送到商店页面。
- 每次检查对每个已安装插件请求一次 `/repos/{owner}/{repo}/releases?per_page=30`，取最新的非 draft / 非 prerelease Release 判断是否可更新，同时收集从当前已安装 tag 之后到最新版本的所有 Release 说明（最多 30 个版本；当前 tag 不在本页范围内时标记 `notesTruncated`，当前 tag 缺失时只返回最新一条）。
- 可更新时商店卡片在「更新」按钮旁显示「更新说明」链接，点击弹窗按版本（新版本在前）用 Markdown 渲染 Release 说明正文；说明中的链接与「在 GitHub 上查看」通过系统浏览器打开（仅允许 `http` / `https`）。
- 打开商店页时先用快照填充更新状态（不阻塞列表、不弹提示）；手动点击「检查更新」会强制刷新并保留结果提示。

## 安装与更新

- 读取仓库最新 Release（`/releases/latest`），查找资产名 `live-recorder-plugin.zip`。
- 仓库可访问但没有发布 Release 时返回 `STORE_NO_RELEASE`，提示先发布包含该资产的 Release；Release 存在但缺少资产时返回 `STORE_NO_ASSET`。
- 公开仓库下载浏览器资产地址；配置 Token 时，公开与私有仓库都优先通过 GitHub API Release Asset 端点（`/repos/{owner}/{repo}/releases/assets/{asset_id}`，`Accept: application/octet-stream`）下载，以兼容私有仓库。
- 私有仓库的 API 资源请求携带 `Authorization: Bearer <Token>`。GitHub 随后返回重定向到短期签名存储地址，应用会使用**不含任何认证头**的独立请求跟随该重定向，避免 Token 外泄。
- 下载后进入与本地安装相同的暂存、体积/路径校验、清单校验和 QuickJS 冒烟加载流程。
- 用户确认清单与网络权限后，原子切换到新版本。
- 更新检查按 Release tag 与安装时记录的 tag 判断；manifest 的 semver 仍用于展示和插件自更新。
- 更新新增网络权限时不会静默激活：旧版本继续服务，设置 → 插件 中显示“待确认权限”。确认后热重载。
- 应用不执行仓库代码、不运行构建脚本，只安装 Release 资产。

## 限流与 Token

未认证 GitHub API 限额较低（搜索接口单独限流）。遇到 `GITHUB_RATE_LIMIT`：

- 在 设置 → 插件 → 插件商店 中填写 GitHub Token。Token 仅保存在 Windows 凭据管理器（keyring），不写入 `settings.json`，也不会发给插件。
- 公开仓库无需 Token；访问私有仓库需要读取权限：
  - classic PAT：授予 `repo` scope。
  - fine-grained PAT：将该仓库授权给该 Token，并授予 `Contents: Read`；创建 fine-grained Token 时还需 `Metadata: Read`。
- 应用只调用只读接口（搜索、GraphQL 下载数、仓库/Release 信息、资产下载），不会调用写入接口。
- 应用 API 请求使用 `X-GitHub-Api-Version: 2022-11-28` 与原生 User-Agent；Token 仅发送给 GitHub API/GraphQL，不会发送到签名存储地址或插件。
- 缺少权限时会显示可操作的错误提示，例如提示更换 Token 或确认 Contents 读取权限；GraphQL 下载数查询失败时商店自动降级为按 Star 排序，不影响搜索结果展示。

## 商店信任模型

商店是发现渠道，不是审核或签名机制。任何 GitHub 仓库只要添加 topic 并提供 Release 资产就能被公开搜索到；私有仓库则需要访问令牌且不会向其他用户展示。应用提供：

- 安装前展示来源、版本、作者、匹配网址与完整域名列表；
- 私有仓库在商店卡片上显示“私有仓库”标记；
- 第三方未审核提示；
- QuickJS 沙箱与网络白名单；
- 更新时的权限差异确认；
- 一键禁用/卸载。

请只安装可信来源的插件。插件返回的媒体 URL 会交给 ffmpeg 拉取，上游播放列表可引用其他 CDN 地址，这是当前版本的残余信任边界。

## 后续扩展

`store::github::StoreService` 是独立的商店实现；要增加其他来源（自建索引、GitLab、社区 registry），可沿用 `StagedPluginInfo` / 安装器 / PluginManager 的接口新增 provider，而不改变录制核心。
