# 插件打包与发布

## 包结构

```
my-plugin/
  live-recorder-plugin.json   # 必需，位于包根目录
  dist/index.js               # 必需，单文件 ESM，所有依赖已打包
  icon.png                    # 可选
  README.md                   # 可选
  LICENSE                     # 可选
```

应用校验：

- 压缩包解压后 ≤ 40 MB、文件数 ≤ 200；
- 拒绝绝对路径、`..` 穿越、符号链接；
- 压缩包根目录或唯一顶层目录下必须是清单；
- 清单通过校验，入口可编译、可执行、导出 `default.resolve`，才会进入激活流程；
- 所有安装先进入暂存目录，权限确认后才原子换入正式目录。

单个插件包不支持子目录形式的多个 JS 入口或动态 import；必须打包成一个自包含 ESM 文件。

## 本地开发

在 设置 → 插件 中选择 **本地安装 → 链接开发目录**，应用会监听该目录并热重载：

```bash
npm install
npm run watch     # esbuild 持续输出 dist/index.js
```

1. 修改源码；
2. esbuild 重建入口文件；
3. 应用检测到变化，暂存校验后热切换；
4. 正在进行的解析持有旧快照；正在录制的任务固定使用开始时的快照，不受重载影响。

如果需要把文件夹“安装”为快照副本，选择 **安装本地文件夹**，之后应用不再跟随源目录变化。

## 打包

```bash
npm run build
npm run pack
# → live-recorder-plugin.zip
```

zip 中必须保持：

```
live-recorder-plugin.json
dist/index.js
…可选资源
```

不要包含 `node_modules`、源码或构建脚本；它们不会被执行，只会增大体积。

## GitHub 商店收录

1. 把 zip 作为 GitHub Release 资产上传，资产名必须精确为 `live-recorder-plugin.zip`。
2. 给仓库添加 topic `live-recorder-plugin`。
3. 在应用的 设置 → 插件 → 插件商店 中搜索仓库，或直接粘贴 `owner/repo` / `https://github.com/owner/repo` 安装。

公开仓库可通过 topic 搜索发现。私有仓库同样需要 topic 和 Release 才会出现在配置 Token 后的搜索结果中；如果私有仓库只缺 topic，仍可直接粘贴 `owner/repo` 或仓库网址。访问私有仓库需要在设置中配置对该仓库有读取权限的 GitHub Token（classic PAT 需 `repo` scope，fine-grained PAT 需该仓库的 `Contents: Read`）。

应用只读取最新 Release；不会克隆仓库、运行 npm、执行构建脚本。因此发布前必须在本地或 CI 构建好 zip。

版本更新比较基于 Release tag 与安装时记录的 tag。修改 manifest 的 `version` 并发布新 Release 后，商店的“检查更新”会提示；如果新版本新增网络域名，激活会被拦截，显示待确认权限，旧版本继续运行。

推荐使用 [`templates/plugin-starter/.github/workflows/release.yml`](../templates/plugin-starter/.github/workflows/release.yml) 自动构建、打包并在打 tag 时创建 Release。

## 本地手工分发

也可以直接把 zip 或解压后的目录发给用户，在 设置 → 插件 → 本地安装 中选择即可。这类插件不会自动检查商店更新。

## 兼容性

- 当前 `apiVersion = 1`；不兼容的 API 版本会被拒绝。
- 清单里的 `schemaVersion` 当前必须为 `1`。
- 插件不能打包原生二进制、WASM 或 Node 原生模块；运行时只提供纯 JS 环境和受控网络访问。
