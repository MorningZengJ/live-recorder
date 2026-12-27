// Local acceptance fixture for Live Recorder. This is intentionally plain JS so it can be
// loaded directly from the developer "link folder" mode without a build step.
export default {
  match(url) {
    return /^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?\//.test(url);
  },

  resolve(ctx, { url }) {
    const origin = new URL(url).origin;
    const res = ctx.fetch(`${origin}/api/info`);
    if (!res.ok) {
      ctx.fail("UPSTREAM", `Mock live API returned HTTP ${res.status}`);
    }
    const info = res.json();
    if (!info || !Array.isArray(info.qualities) || info.qualities.length === 0) {
      ctx.fail("PLUGIN_RESULT", "Mock live API did not return qualities");
    }
    ctx.log(`resolved ${info.title} with ${info.qualities.length} quality option(s)`);
    return {
      title: info.title || "Demo Live Stream",
      author: info.author || "Live Recorder Test",
      live: true,
      qualities: info.qualities,
      defaultQualityId: info.defaultQualityId || "720p",
    };
  },
};
