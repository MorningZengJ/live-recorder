#!/usr/bin/env node
/**
 * Mock live HLS source for end-to-end testing without any third-party website.
 *
 *   node tools/mock-live/server.mjs [--port 9123]
 *
 * Then load tests/fixtures/plugins/demo-live as a linked plugin in the app and enter:
 *   http://127.0.0.1:9123/watch
 */
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { spawn } from "node:child_process";

const repoRoot = path.resolve(import.meta.dirname, "../..");
const workRoot = path.join(repoRoot, ".tmp", "mock-live");
const hlsDir = path.join(workRoot, "hls");

const args = process.argv.slice(2);
const portArgIndex = args.indexOf("--port");
const port = portArgIndex >= 0 ? Number(args[portArgIndex + 1]) : 9123;
if (!Number.isInteger(port) || port <= 0 || port > 65535) {
  console.error("Invalid --port value");
  process.exit(1);
}

fs.rmSync(workRoot, { recursive: true, force: true });
fs.mkdirSync(hlsDir, { recursive: true });

const playlistPath = path.join(hlsDir, "live.m3u8");
const ffmpegArgs = [
  "-hide_banner",
  "-loglevel",
  "error",
  "-re",
  "-f",
  "lavfi",
  "-i",
  "testsrc2=size=1280x720:rate=30",
  "-f",
  "lavfi",
  "-i",
  "sine=frequency=440:sample_rate=48000",
  "-c:v",
  "libx264",
  "-preset",
  "veryfast",
  "-tune",
  "zerolatency",
  "-pix_fmt",
  "yuv420p",
  "-g",
  "60",
  "-keyint_min",
  "60",
  "-sc_threshold",
  "0",
  "-b:v",
  "2200k",
  "-c:a",
  "aac",
  "-b:a",
  "128k",
  "-f",
  "hls",
  "-hls_time",
  "2",
  "-hls_list_size",
  "6",
  "-hls_flags",
  "delete_segments+independent_segments",
  "-hls_segment_filename",
  path.join(hlsDir, "seg_%06d.ts"),
  playlistPath,
];

console.log("[mock-live] starting ffmpeg test stream…");
const ffmpeg = spawn("ffmpeg", ffmpegArgs, { stdio: ["ignore", "ignore", "pipe"], windowsHide: true });
let ffmpegError = "";
ffmpeg.stderr.on("data", (chunk) => {
  ffmpegError += chunk.toString();
  if (ffmpegError.length > 8000) ffmpegError = ffmpegError.slice(-8000);
});
ffmpeg.on("error", (error) => {
  console.error("[mock-live] failed to start ffmpeg:", error.message);
  process.exit(1);
});
ffmpeg.on("exit", (code, signal) => {
  if (!shuttingDown) {
    console.error(`[mock-live] ffmpeg exited unexpectedly (code=${code}, signal=${signal})`);
    if (ffmpegError.trim()) console.error(ffmpegError.trim());
  }
});

let shuttingDown = false;
function shutdown() {
  if (shuttingDown) return;
  shuttingDown = true;
  try {
    ffmpeg.kill("SIGTERM");
  } catch {
    // ignore
  }
  setTimeout(() => {
    try {
      ffmpeg.kill("SIGKILL");
    } catch {
      // ignore
    }
    process.exit(0);
  }, 400).unref();
}

process.on("SIGINT", shutdown);
process.on("SIGTERM", shutdown);
process.on("exit", () => {
  try {
    ffmpeg.kill();
  } catch {
    // ignore
  }
});

function contentType(file) {
  if (file.endsWith(".m3u8")) return "application/vnd.apple.mpegurl";
  if (file.endsWith(".ts")) return "video/mp2t";
  return "application/octet-stream";
}

const server = http.createServer((req, res) => {
  const origin = `http://127.0.0.1:${port}`;
  res.setHeader("Access-Control-Allow-Origin", "*");
  res.setHeader("Access-Control-Allow-Headers", "*");
  res.setHeader("Access-Control-Allow-Methods", "GET, OPTIONS");
  if (req.method === "OPTIONS") {
    res.writeHead(204).end();
    return;
  }
  const url = new URL(req.url ?? "/", origin);

  if (url.pathname === "/api/info") {
    const body = JSON.stringify({
      title: "Demo Live · 本地测试流",
      author: "Live Recorder",
      defaultQualityId: "720p",
      qualities: [
        {
          id: "720p",
          label: "720P",
          url: `${origin}/live.m3u8`,
          protocol: "hls",
        },
      ],
    });
    res.writeHead(200, {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    });
    res.end(body);
    return;
  }

  if (url.pathname === "/" || url.pathname === "/watch") {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(`<!doctype html><meta charset="utf-8"><title>Mock Live</title>
<body style="font-family:Segoe UI;background:#101217;color:#f2eee6;padding:40px">
<h1>Mock Live Source</h1>
<p>在 Live Recorder 中加载 <code>tests/fixtures/plugins/demo-live</code> 插件，然后输入：</p>
<pre style="background:#000;padding:14px;border-radius:8px">${origin}/watch</pre>
<p><a style="color:#ff7a6e" href="/live.m3u8">live.m3u8</a></p>`);
    return;
  }

  if (url.pathname === "/live.m3u8") {
    if (!fs.existsSync(playlistPath)) {
      res.writeHead(503, { "retry-after": "1" }).end("starting");
      return;
    }
    res.writeHead(200, {
      "content-type": contentType("live.m3u8"),
      "cache-control": "no-store",
    });
    fs.createReadStream(playlistPath).pipe(res);
    return;
  }

  if (/^\/seg_\d{6}\.ts$/.test(url.pathname)) {
    const file = path.join(hlsDir, path.basename(url.pathname));
    if (!fs.existsSync(file)) {
      res.writeHead(404).end("gone");
      return;
    }
    res.writeHead(200, {
      "content-type": contentType(file),
      "cache-control": "no-store",
      "content-length": String(fs.statSync(file).size),
    });
    fs.createReadStream(file).pipe(res);
    return;
  }

  res.writeHead(404).end("not found");
});

// Wait for ffmpeg to create a playlist before announcing readiness.
const readyDeadline = Date.now() + 25_000;
const waitReady = setInterval(() => {
  if (fs.existsSync(playlistPath)) {
    clearInterval(waitReady);
    server.listen(port, "127.0.0.1", () => {
      console.log(`[mock-live] ready: http://127.0.0.1:${port}/watch`);
      console.log(`[mock-live] HLS:   http://127.0.0.1:${port}/live.m3u8`);
      console.log("[mock-live] Ctrl+C to stop");
    });
  } else if (Date.now() > readyDeadline) {
    clearInterval(waitReady);
    console.error("[mock-live] ffmpeg did not create a playlist in time");
    if (ffmpegError.trim()) console.error(ffmpegError.trim());
    shutdown();
  }
}, 250);
