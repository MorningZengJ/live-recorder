import { definePlugin } from "./sdk";

export default definePlugin({
  match(url) {
    return url.includes("example.com/");
  },

  resolve(ctx, { url }) {
    // Only hosts declared in live-recorder-plugin.json permissions.network can be fetched.
    // ctx.fetch is synchronous; await also works, but nothing may run after resolve returns.
    const response = ctx.fetch("https://api.example.com/resolve", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ url }),
    });
    if (!response.ok) {
      ctx.fail("UPSTREAM", `解析服务返回 HTTP ${response.status}`);
    }
    const data = response.json<{
      title: string;
      author?: string;
      live: boolean;
      streams: { quality: string; url: string }[];
    }>();
    if (!data.live) {
      ctx.fail("NOT_LIVE", "主播当前未开播");
    }
    return {
      title: data.title,
      author: data.author,
      live: true,
      qualities: data.streams.map((s) => ({
        id: s.quality,
        label: s.quality.toUpperCase(),
        url: s.url,
        protocol: "hls",
        headers: { Referer: "https://example.com/" },
      })),
      defaultQualityId: data.streams[0]?.quality,
    };
  },
});
