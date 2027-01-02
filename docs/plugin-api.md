# 插件 API v1

Live Recorder 不包含任何站点解析逻辑。一个插件是一个受沙箱约束的 JavaScript 包，负责把用户输入的网页地址转换成可直接录制/播放的直播流信息。录制、预览、存储、重试和合成都由应用核心完成。

## 插件清单

插件包根目录必须包含 `live-recorder-plugin.json`：

```json
{
  "schemaVersion": 1,
  "id": "com.example.demo",
  "name": "Demo Live",
  "version": "1.2.0",
  "apiVersion": 1,
  "entry": "dist/index.js",
  "icon": "icon.png",
  "description": "解析 Example Live 的直播地址。",
  "author": "your-name",
  "homepage": "https://github.com/your-name/your-plugin",
  "match": ["https://example.com/*"],
  "permissions": {
    "network": ["example.com", "api.example.com", "*.cdn.example.com"]
  }
}
```

| 字段 | 必填 | 说明 |
| --- | --- | --- |
| `schemaVersion` | 是 | 当前为 `1`。 |
| `id` | 是 | 反向域名风格唯一 id：小写字母、数字、连字符和点，至少两段，如 `com.example.demo`。 |
| `name` | 是 | 显示名称，最多 60 字符。 |
| `version` | 是 | 合法 semver，用于商店更新比较。 |
| `apiVersion` | 是 | 当前为 `1`；不兼容版本会被拒绝安装。 |
| `entry` | 是 | 单文件 ESM JavaScript（`.js` / `.mjs`），最大 8 MB。不能是目录或包含 `..`。 |
| `icon` | 否 | 包内图片，最大 1 MB，支持 png/jpg/svg/webp。 |
| `match` | 是 | 网址 glob 模式列表；只有匹配的网址才会尝试该插件。 |
| `permissions.network` | 是 | 允许访问的主机名列表，安装时逐项向用户确认。 |

### 网络权限格式

- 精确域名：`api.example.com`
- 任意层级子域名：`*.cdn.example.com`（不包含 `cdn.example.com` 本身；需要的话同时列出）
- 本地测试：`localhost`、`127.0.0.1`、`::1`
- 不允许协议、端口、路径，也不允许直接写非回环 IP 或过宽通配符（如 `*.com`）。
- 更新插件时若新增域名，应用会暂停激活新版本、保留旧版本运行，等待用户确认。

## 运行时入口

入口必须导出单文件 ESM，默认导出 `definePlugin()` 的结果：

```js
export default {
  // match 可选：manifest.match 命中后再做一次确认。
  match(url) {
    return true;
  },

  // resolve 必须返回 StreamInfo，或在 15 秒内完成的 Promise。
  resolve(ctx, { url }) {
    const res = ctx.fetch("https://api.example.com/live?url=" + encodeURIComponent(url));
    if (!res.ok) ctx.fail("UPSTREAM", "解析接口返回 HTTP " + res.status);
    const data = res.json();
    return {
      title: data.title,
      author: data.author,
      live: data.live,
      qualities: [{
        id: "1080p",
        label: "1080P 原画",
        url: data.streamUrl,
        protocol: "hls",
        headers: { Referer: "https://example.com/", Origin: "https://example.com" }
      }],
      defaultQualityId: "1080p"
    };
  }
};
```

TypeScript 项目可使用 [`packages/plugin-sdk`](../packages/plugin-sdk) 或模板内的自包含类型：

```ts
import { definePlugin } from "@live-recorder/plugin-sdk";
export default definePlugin({ /* ... */ });
```

### `resolve(ctx, input)` 语义

- `input.url`：用户输入的原始网址。
- 返回 `StreamInfo`；`live: false` 会被视为 `NOT_LIVE`。
- 函数会运行在一个全新的 QuickJS 上下文中，超时 15 秒、内存限制 64 MB、最多 24 次 HTTP 请求、响应体最大 4 MB。
- 可以是 `async` 函数，但只能依赖立即完成的 Promise/microtask；不支持 `setTimeout`、事件订阅或在返回后继续执行任务。每次解析都是独立的。
- 每次解析实例独立，不能依赖模块级跨调用的缓存状态。需要缓存请放在插件外部，或接受重新请求。

## 核心提供的 `ctx`

### `ctx.fetch(url, init?)`

同步、带 Cookie 罐的 HTTP 请求（`await` 普通对象也合法）。只允许 `http/https`，目标域名必须在清单 `permissions.network` 中并被用户批准；每次重定向都会重新校验域名。仅支持 `GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS`。

```js
const res = ctx.fetch("https://api.example.com/data", {
  method: "POST",
  headers: { "Content-Type": "application/json", "Authorization": "Bearer ..." },
  body: JSON.stringify({ id: 1 })
});
res.status; res.ok; res.url;
res.headers.get("content-type");
res.text();
res.json();
```

- 自动维护本次解析内的 Cookie（例如先 GET 页面再调用 API）。
- 不允许设置 `Host`、`Content-Length`、`Connection`、`Transfer-Encoding`、`Upgrade`、`Proxy` 等请求头。
- 请求超时受解析总超时约束；超时/网络失败抛 `UPSTREAM`。
- Cookie 只在本次解析的 API 请求之间共享；首版不会把登录 Cookie 转发给 ffmpeg，因此插件应面向无需登录即可访问的流。

### `ctx.crypto`

`md5`、`sha1`、`sha256`、`hmacSha256(input, key)`、`hex`、`base64Encode`、`base64Decode`。全部输入输出为字符串，适合计算常见签名。

### 全局 `URL` / `URLSearchParams`

运行时提供经过缩小的 WHATWG URL shim（基于 Rust `url` crate）：

```js
const u = new URL(input.url);
u.origin; u.hostname; u.pathname; u.search;
u.searchParams.get("id");
new URL("/api/live", u.origin).href; // 支持 base 参数
```

它覆盖常见读取、`URLSearchParams.get/getAll/has/forEach/toString`，但不提供浏览器完整的相对导航和随属性变更自动重算 `href` 的行为；请把 `URL` 当作只读解析器使用。没有 DOM、`document`、`window` 或 `setTimeout`。

### `ctx.log(...args)`

写入本次解析的插件日志（最多 200 行，随错误详情展示）。不要记录 Token、Cookie 等敏感信息。

### `ctx.fail(code, message)`

抛出带稳定错误码的用户可读错误。推荐使用：

- `UNSUPPORTED`：该网址不是插件支持的直播页；应用会继续尝试下一个插件。
- `NOT_LIVE`：未开播。
- `NEEDS_LOGIN`：需要登录（首版不支持登录流程）。
- `GEO_BLOCKED`：地区限制。
- `UPSTREAM`：上游接口或站点异常。
- `PLUGIN_RESULT`：插件返回了不合法数据。

## 返回的 `StreamInfo`

```ts
{
  title: string;             // 必填，最多 160 字符
  author?: string;
  avatarUrl?: string;        // http(s)
  live?: boolean;            // 默认 true
  message?: string;          // live=false 时可选：未开播/付费秀等原因
  qualities: Array<{
    id: string;              // 稳定 id，如 "1080p"
    label: string;           // 用户看到的名字
    url: string;             // 直接媒体地址，仅 http(s)，域名必须在已授权列表中
    protocol?: "hls" | "flv" | "auto";
    headers?: {              // 只允许 User-Agent / Referer / Origin
      "User-Agent"?: string;
      "Referer"?: string;
      "Origin"?: string;
    };
    segmentDecrypt?: {       // 可选：HLS 分片文件名受 Mouflon 保护
      scheme: "mouflon-v2";
      pairs: Array<{ psch: string; pkey: string; keystream?: string }>; // 按 master 声明顺序
    };
    finite?: boolean;        // 可选：该质量是有限长度媒体（回听/点播文件），默认 false
  }>;
  defaultQualityId?: string;
}
```

- 应用只接受以上字段，不接受原始 ffmpeg 参数。ffmpeg 输入协议白名单固定为 HTTP(S)/TLS/CRYPTO（启用网络代理时额外允许 `httpproxy` 隧道协议），不允许 `file:`、`concat:` 等本地协议。
- 流地址无法通过 ffmpeg 拉取时，应用会自动重试并最终提示中断；插件应尽量返回可直接访问的 CDN 地址。
- `finite` 为 `true` 表示该质量是一次性有限长度媒体（如回听缓存、点播文件），可按普通直播流一起返回，由用户在音质下拉中选择。应用会先用 ffprobe 探测一次输入，再用单条 ffmpeg 命令把整个媒体直接下载为单个文件（不切 HLS 分片、不提供「边看边录」直播预览）：纯音频媒体直接保存为音频容器（AAC/MP3/ALAC/AC3/E-AC3 写入 `m4a`，其他音频编码写入 `mka`，不会封装成视频/TS），带视频的媒体则保存为单个 MPEG-TS 文件；读到文件末尾（成功退出）后直接无损合成进资料库（纯音频输出 `m4a`/`mka`，带视频输出 `mp4`/`mkv`），不会进入「等待复播」；中途失败时只有在尚未抓到任何数据时才重试，已下载部分会直接合成，避免从头重复下载造成音频重复；失败重试时要求重新解析出的同一 `id` 仍为 `finite`，不会回退到默认直播档。前端会把它单独分组为「回听」。
- `live: false` 的返回在录制解析中仍按 `NOT_LIVE` 处理，但「关注」功能会读取其中的 `title / author / avatarUrl` 来补全主播封面与状态（无需从 `qualities` 提供值），`message` 会作为原因提示（如“主播当前未开播”）。若插件直接 `ctx.fail("NOT_LIVE", ...)`，关注页只保留链接与已缓存的元数据。
- `avatarUrl` 会用于录制结果卡片；若其主机位于该插件已批准的网络权限内，应用还会把它下载缓存为「关注」页的主播封面（单张 ≤ 2 MB 的 jpg / png / webp / gif），因此需要封面缓存的插件应在 `permissions.network` 中声明头像域名。
- `segmentDecrypt` 用于 `url` 是不带保护参数的 HLS 变体清单、且媒体清单内分片 URI 由 Mouflon v2 加密的场景：插件返回保护参数（`pairs`）与不含 `psch`/`pkey` 的画质 URL，密钥由插件自行获取并在每个 pair 中通过 `keystream`（十六进制，至少 16 字节）提供（例如插件在 `resolve` 内通过 `ctx.fetch` 拉取密钥同步接口，并用 `ctx.crypto.sha256` 从 pdkey 派生密钥流）；应用只负责应用首个带可用 keystream 的 pair、附加查询参数、通过本地媒体服务提供重写后的清单，再把明文 http(s) 分片地址交给 ffmpeg。应用不内置任何 Mouflon 密钥存储或同步界面；缺少 keystream 时录制会以 `MOULFON_KEY_MISSING` 明确失败。该字段不会序列化给前端，应用也绝不会把 `#EXT-X-MOUFLON-ADVERT` 广告清单当成直播录制。
- 不返回 DRM 加密的流；应用不做 DRM 内容解密。Mouflon 仅用于上述分片 URL 令牌，不等同于媒体内容 DRM。

## 调试点

- 设置 → 插件 中显示每个插件的加载状态、错误详情、网络权限和 generation。
- 错误详情中附有 `ctx.log` 输出与 QuickJS 堆栈。
- 修改已链接开发目录中的入口或清单，应用会在约 350ms 防抖后尝试热重载；编译失败时旧版本继续服务。
