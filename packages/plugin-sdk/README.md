# @live-recorder/plugin-sdk

TypeScript types for Live Recorder plugins (API v1).

```ts
import { definePlugin } from "@live-recorder/plugin-sdk";

export default definePlugin({
  async resolve(ctx, { url }) {
    const api = ctx.fetch("https://api.example.com/stream?id=" + encodeURIComponent(url));
    if (!api.ok) ctx.fail("UPSTREAM", `API returned HTTP ${api.status}`);
    const data = api.json<{ title: string; hls: string }>();
    return {
      title: data.title,
      qualities: [{ id: "source", label: "原画", url: data.hls, protocol: "hls" }],
    };
  },
});
```

The runtime is a QuickJS sandbox. `ctx.fetch` is synchronous and restricted to the `permissions.network`
hosts in `live-recorder-plugin.json`. `await ctx.fetch()` works, but no callbacks, timers or network work
can continue after `resolve` returns. Bundle all npm dependencies into one ESM file (the starter template
does this with esbuild).
