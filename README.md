# Live Recorder

插件驱动的桌面直播录制应用。应用**不内置任何站点解析规则**：粘贴网址后，由你安装的插件把页面解析成直播流，Rust 后端负责拉流、边看边录、后台录制和无损合成。

> Windows 11 优先，Tauri 2 · Rust · React / TypeScript · QuickJS · ffmpeg

## 功能

- **插件商店**（设置 → 插件）：打开即自动加载 GitHub 上带有 `live-recorder-plugin` topic 的仓库，从最新 Release 安装 `live-recorder-plugin.zip`；公开仓库按每页 20 个分页，私有仓库置顶显示（配置 Token 后可访问），有 Token 时按 Release 资产下载数与 Star 排序、无 Token 时按 Star 排序；支持权限变更确认、卸载与检查更新。
- **本地插件**（设置 → 插件）：安装 zip/文件夹，或链接开发目录；安装、更新、卸载**无需重启**，文件变化自动热重载，失败自动保留上一版本。
- **每次解析使用隔离的 QuickJS 上下文**：插件只能访问用户确认过的网络域名，无法读写文件、启动进程或访问应用数据。
- **边看边录**：录制写入 HLS 分片，应用合成一个实时 HLS 列表，由本地媒体服务提供给内建播放器。可以从头观看，也可以回到直播边缘。
- **本地关注**：把主播链接保存到本地 SQLite，支持按开播状态、插件和关键词筛选，并按插件分组展示；缓存主播封面（24 小时刷新）；定时刷新间隔**按插件分组统一设置**（组内所有关注项共用，旧版逐项间隔在启动时按组内众数迁移），可按分组「刷新本组」或页面顶部「刷新全部」；卡片显示该主播的录制状态与耗时，可直接开始/停止录制；每个主播可单独开启「开播就录制」，开启时若正在直播会立即补录；手动停止本轮自动录制后，待下播自动恢复。在录制页解析链接后可直接关注，未开播时也能在解析失败提示中「仍然关注」。
- **Mouflon 分片解密（由插件自行负责）**：Stripchat 等站点用 Mouflon 保护 HLS 分片文件名时，插件自身获取密钥（如通过 `ctx.fetch` 拉取同步接口、用 `ctx.crypto.sha256` 派生密钥流）并在 `segmentDecrypt.pairs` 中提供 `keystream`；应用不内置密钥库或同步界面，只负责在本地重写解密后的媒体清单再交给 ffmpeg 录制。缺少密钥流时直接报错，不再把广告占位流当成直播录制。
- **托盘后台录制**：关闭窗口只隐藏到托盘，录制、预览和合成继续；可选开机自启、防止休眠、完成通知。多个任务并发，上限可配置。
- **断线重连、自动合并与崩溃恢复**：直播结束或中断后在等待时间内用固定插件快照重新解析并追加录制段，复播会继续写入同一文件，超时后自动无损合成；应用异常退出后，下次启动自动合成遗留分片，合成失败时仍可手动继续或保存已录部分。
- **无损保存**：停止时用 ffmpeg 直接拼接分片为 MP4（失败回退 MKV），ffprobe 校验通过后才删除分片，并自动生成缩略图进入资料库；若个别分片音轨参数异常，会依次回退为「视频直接复制 + 音频重编码」或「仅保留视频」，避免整段录制报废。
- **资料库剪辑台**：在资料库卡片上右键或点 `⋯`，可播放、裁剪（精确重编码 / 快速无损，不兼容时自动回退）、导出音频（M4A / MP3），或在剪辑台打开；剪辑台提供多轨时间线（V1… / A1…），支持拼接、分割、拖动裁剪、复制到新轨道、静音、音量与不透明度，并逐层实时预览；可导出 MP4 或仅音频，另存为新录制或替换原录制（替换前备份，失败回滚）。
- **ffmpeg 管理**：检测系统 ffmpeg，或从 GyanD/codexffmpeg 下载并校验 SHA-256；版本并存切换，升级不打断正在进行的录制。
- **应用更新**：启动时与进入设置页时自动检查新版本（5 分钟防抖），设置页可手动检查、查看更新说明并下载安装；可选“自动安装更新”，在所有录制与导出任务结束后自动安装并重启。
- **网络代理**（设置 → 网络与代理）：默认代理与按服务覆盖（录制 / 商店与插件 / 应用更新），可选系统代理、直连或自定义 HTTP(S) 代理；支持用户名/密码（密码存入系统凭据库，不写入设置文件）与绕过列表，本机回环地址始终直连；可填写任意 http(s) 目标地址（如直播地址）并通过当前代理点击「测试连接」检查连通性与延迟（留空使用默认目标，测试结果不保存）。应用内请求、应用更新与 ffmpeg 录制使用同一套代理规则。

## 开发

前置：Node.js 20+、Rust stable、Windows WebView2（Win11 自带）、ffmpeg（应用也可下载管理）。

```bash
npm install
npm run tauri dev
```

正式发布由 GitHub Actions 在推送 `v*` tag 时完成（`.github/workflows/release.yml`）：在 Windows / macOS（arm64 + x64）/ Linux 上原生构建，先创建草稿 Release，全部平台构建成功后用 tag 注释作为更新说明发布正式版。仓库需配置 `TAURI_SIGNING_PRIVATE_KEY` 与 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` secrets 用于 updater 签名。

本地构建（仅当前平台）：

```bash
npm run build
npm run tauri build
```

前端 E2E / 视觉验收（不启动 Tauri、不读写真实资料库与录制文件）：

```bash
npm run test:e2e
```

使用 Playwright 与系统 Edge/Chrome，在浏览器中模拟 Tauri IPC，并用 ffmpeg 在临时目录生成合成视频与缩略图；视觉验收截图输出到 `test-results/visual/`。

## 不使用真实站点进行端到端验收

仓库自带本地 mock 直播源与测试插件，不依赖任何第三方网站：

```bash
# 终端 1：启动 ffmpeg 生成的循环测试直播 HLS
node tools/mock-live/server.mjs

# 终端 2
npm run tauri dev
```

在应用的 **设置 → 插件 → 本地安装 → 链接开发目录** 中选择 `tests/fixtures/plugins/demo-live`，
然后在录制页输入 `http://127.0.0.1:9123/watch`：

1. 解析出 “Demo Live · 本地测试流”；
2. 点 **边看边录**，等待首个分片后播放；
3. 关闭主窗口，确认托盘中的录制继续；
4. 重新打开，停止录制，检查合成文件和资料库播放；
5. 修改测试插件的 `dist/index.js`，确认 设置 → 插件 页出现热重载且录制不中断；
6. 强制结束应用后重启，确认遗留录制会自动合成并进入资料库；仅当合成失败时，才需要在录制页的“待恢复的录制”中手动保存已录部分。

## 文档

- [`docs/plugin-api.md`](docs/plugin-api.md)：插件清单、QuickJS 运行时 API、权限和错误约定。
- [`docs/plugin-packaging.md`](docs/plugin-packaging.md)：插件目录、打包、Release 与商店收录规则。
- [`docs/store.md`](docs/store.md)：GitHub 商店、限流、Token 与更新语义。
- [`packages/plugin-sdk`](packages/plugin-sdk)：TypeScript 类型定义。
- [`templates/plugin-starter`](templates/plugin-starter)：可直接复制使用的插件模板、esbuild watch 与发布工作流。

## 结构

```
src/                 React 界面（录制台 / 关注 / 观看 / 资料库与剪辑台 / 设置）
  components/editor/ 时间线、素材箱、实时预览、检查器、导出弹窗
src-tauri/src/
  plugins/           清单校验、QuickJS 沙箱、快照热替换、安装与目录监听
  store/             GitHub topic 搜索、Release 检查
  recorder/          ffmpeg 拉流、预览列表合成、合成、重连与恢复
  editor/            剪辑工程校验、ffmpeg 导出/裁剪计划、任务队列与替换回滚
  library/           SQLite 资料库
  media.rs           本地 HLS 预览与 Range 文件服务
  ffmpeg/            ffmpeg 检测、下载、校验、版本管理
  tray / lifecycle   托盘、退出、自启、通知、防休眠
packages/plugin-sdk  TypeScript 插件 API
templates/           插件模板
tests/fixtures/      本地测试插件
tools/mock-live/     本地测试直播源
```

## 边界

- 首版只处理未加密的 HLS / HTTP-FLV / 渐进式 HTTP 直播流；**不做 DRM 内容解密、登录自动化、验证码或内嵌浏览器登录**，也不绕过付费/私密秀。
- Stripchat 公开直播的 Mouflon 分片文件名保护由对应插件负责获取密钥并提供 keystream；应用不内置密钥管理，插件未提供可用密钥流时会报错而不会录制广告占位流。
- 应用不附带任何真实站点插件。录制的可用性取决于第三方插件和直播源。
- 应用内预览依赖 WebView2 支持的编码；部分 HEVC/AV1 直播可能只能录制、无法预览，录制与合成不受影响。
- macOS/Linux 代码保持兼容但尚未提供安装包；ffmpeg 下载来源目前针对 Windows。

## 安全说明

插件是第三方代码。沙箱限制的是 JavaScript 运行时；插件返回的媒体 URL 最终由 ffmpeg 拉取。应用会限制协议、校验流地址的域名必须已授权，但上游播放列表中的分片地址由直播源控制。请只安装你信任来源的插件。ffmpeg 从官方构建仓库下载并校验 SHA-256，按用户操作安装，不随应用分发。
