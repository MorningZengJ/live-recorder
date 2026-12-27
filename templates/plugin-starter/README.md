# Live Recorder 插件模板

一个可直接构建、打包并发布到 Live Recorder 商店的插件仓库模板。

## 快速开始

1. 修改 `live-recorder-plugin.json`：设置唯一的 `id`、名称、版本、匹配网址和网络域名。
2. 修改 `src/index.ts` 实现解析逻辑。`src/sdk.ts` 是自包含的 API v1 类型；也可以改用 `@live-recorder/plugin-sdk`。
3. 构建：

```bash
npm install
npm run typecheck
npm run build      # 输出 dist/index.js
```

4. 在应用中测试：设置 → 插件 → 本地安装 → **链接开发目录**，选择本目录。然后：

```bash
npm run watch      # 持续重建 dist/index.js，应用会自动热重载
```

5. 发布到 GitHub 商店：

```bash
# 先把 manifest 的 version 改成新版本并提交
git tag v0.1.0
git push origin v0.1.0
```

工作流会构建、打包出 `live-recorder-plugin.zip` 并创建 GitHub Release。
接着在仓库的 **About → Topics** 添加 `live-recorder-plugin`，插件就会出现在应用的商店搜索结果中。

## 规则

- 入口必须是**单文件 ESM**，所有 npm 依赖由 esbuild 打包进 `dist/index.js`。
- `permissions.network` 必须是完整域名、`localhost` 或 `*.example.com`；插件在沙箱内只能访问这些域名。
- `resolve(ctx, input)` 必须在 15 秒内完成；不能依赖定时器、事件回调或 `resolve` 返回后的异步工作。
- 不绕过 DRM、付费墙或登录限制。
- Release 资产名必须是 `live-recorder-plugin.zip`，且压缩包内包含根目录清单。

完整 API 说明见应用仓库的 `docs/plugin-api.md` 和 `docs/plugin-packaging.md`。
