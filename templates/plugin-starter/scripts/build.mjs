import { build, context } from "esbuild";

const watch = process.argv.includes("--watch");
const options = {
  entryPoints: ["src/index.ts"],
  bundle: true,
  format: "esm",
  platform: "neutral",
  target: "es2020",
  outfile: "dist/index.js",
  logLevel: "info",
  sourcemap: false,
  minify: false,
};

if (watch) {
  const ctx = await context(options);
  await ctx.watch();
  console.log("[watch] watching src/ → dist/index.js (Ctrl+C to stop)");
} else {
  await build(options);
  console.log("[build] wrote dist/index.js");
}
