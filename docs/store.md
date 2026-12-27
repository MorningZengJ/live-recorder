# GitHub 插件商店

## 发现机制

插件商店首版对接 GitHub：

- 搜索 `topic:live-recorder-plugin`，按最近更新排序；支持附加关键词（仓库名、简介、README）。
- 过滤 archived / fork 仓库（搜索结果层面）。
- 直接输入 `owner/repo` 或 `https://github.com/owner/repo` 可查看/安装单个仓库。
- 请求由 Rust 后端发起，不经过 WebView，避免 CORS 暴露 Token。

公开仓库可通过 topic 搜索发现；私有仓库取决于当前 Token 对该仓库的可见性与 GitHub 搜索行为。私有仓库最可靠的方式是直接输入 `owner/repo` 或完整仓库网址，并在应用中配置具备读取权限的 Token。

## 安装与更新

- 读取仓库最新 Release（`/releases/latest`），查找资产名 `live-recorder-plugin.zip`。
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
- 应用只调用只读接口（搜索、仓库/Release 信息、资产下载），不会调用写入接口。
- 应用 API 请求使用 `X-GitHub-Api-Version: 2022-11-28` 与原生 User-Agent。
- 缺少权限时会显示可操作的错误提示，例如提示更换 Token 或确认 Contents 读取权限。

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
